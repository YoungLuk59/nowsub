use crate::{cli::Args, modules};
use anyhow::{ensure, Result};
use libloading::Library;
use nowsub_module_api::{AudioChunk, Block, Bytes, Handle, InputApi};
use std::{mem::MaybeUninit, slice, sync::mpsc::RecvTimeoutError, time::Duration};

pub struct InputModule {
    _library: Library,
    api: *const InputApi,
}

pub struct AudioStream<'a> {
    module: &'a InputModule,
    raw: Handle,
    pub name: String,
}

impl InputModule {
    pub fn load(args: &Args) -> Result<Self> {
        let name = args
            .input
            .as_deref()
            .unwrap_or(if args.pcm_shared.is_some() {
                "pcm"
            } else {
                "device"
            });
        let (_library, api) = unsafe { modules::load(args, name, "in", b"nowsub_input_v1\0") }?;
        Ok(Self { _library, api })
    }

    pub fn selectable(&self) -> bool {
        unsafe { (*self.api).list.is_some() }
    }

    pub fn list(&self) -> Result<Vec<(String, String)>> {
        unsafe extern "C" fn add(context: Handle, id: Bytes, name: Bytes) {
            if [id, name]
                .iter()
                .any(|part| part.len > 4096 || part.data.is_null())
            {
                return;
            }
            if let (Ok(id), Ok(name)) = (id.text(), name.text()) {
                (*context.cast::<Vec<(String, String)>>()).push((id.into(), name.into()));
            }
        }
        let mut devices: Vec<(String, String)> = Vec::new();
        if let Some(list) = unsafe { (*self.api).list } {
            ensure!(
                unsafe { list(add, (&mut devices as *mut Vec<_>).cast()) } > 0,
                "无法枚举输入设备"
            );
        }
        Ok(devices)
    }

    pub fn open(&self, selector: &str) -> Result<AudioStream<'_>> {
        let raw = unsafe { ((*self.api).open)(Bytes::borrowed(selector.as_bytes())) };
        ensure!(!raw.is_null(), "无法打开指定音频输入");
        let mut name = Vec::new();
        unsafe {
            ((*self.api).name)(raw, modules::collect, (&mut name as *mut Vec<u8>).cast());
        }
        Ok(AudioStream {
            module: self,
            raw,
            name: String::from_utf8_lossy(&name).into_owned(),
        })
    }
}

impl AudioStream<'_> {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<AudioChunk, RecvTimeoutError> {
        let mut block = MaybeUninit::<Block>::uninit();
        match unsafe {
            ((*self.module.api).read)(self.raw, timeout.as_millis() as u32, block.as_mut_ptr())
        } {
            0 => Err(RecvTimeoutError::Timeout),
            1 => {
                let block = unsafe { block.assume_init() };
                if block.samples.is_null()
                    || block.frames == 0
                    || block.frames > 524288
                    || !(8000..=384000).contains(&block.sample_rate)
                {
                    return Err(RecvTimeoutError::Disconnected);
                }
                let samples =
                    unsafe { slice::from_raw_parts(block.samples, block.frames) }.to_vec();
                Ok(AudioChunk {
                    samples,
                    sample_rate: block.sample_rate,
                    discontinuity: block.discontinuity != 0,
                })
            }
            _ => Err(RecvTimeoutError::Disconnected),
        }
    }
}

impl Drop for AudioStream<'_> {
    fn drop(&mut self) {
        unsafe { ((*self.module.api).close)(self.raw) }
    }
}
