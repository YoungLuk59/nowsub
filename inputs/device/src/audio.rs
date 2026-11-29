//! 麦克风采集：按设备名子串选输入设备，下混单声道 f32，经通道送出。
//! 重采样到 16k 在 pipeline 里用 sherpa 的 LinearResampler 做。对应原 audio.py。
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use std::sync::mpsc::{channel, Receiver, Sender};

use nowsub_module_api::AudioChunk;

pub struct AudioStream {
    // 必须持有底层 stream/reader；drop 即停止采集线程。
    pub guard: cpal::Stream,
    pub rx: Receiver<AudioChunk>,
    pub name: String,
}

/// 索引和设备名一起校验，枚举变化时拒绝失效选择。
pub fn devices() -> Result<Vec<(String, String)>> {
    let host = cpal::default_host();
    Ok(host
        .input_devices()?
        .enumerate()
        .filter_map(|(index, device)| {
            let name = device.name().ok()?;
            Some((format!("{index}:{name}"), name))
        })
        .collect())
}

pub fn open_exact(id: &str) -> Result<AudioStream> {
    if id == "default" {
        return open("");
    }
    let (index, name) = id.split_once(':').ok_or_else(|| anyhow!("无效设备"))?;
    let host = cpal::default_host();
    let device = host
        .input_devices()?
        .nth(index.parse()?)
        .ok_or_else(|| anyhow!("设备已移除"))?;
    if device.name()? != name {
        return Err(anyhow!("设备列表已变化"));
    }
    open_device(&device)
}

/// 按名字子串找设备；找不到则回退默认输入设备（保证「任意 Windows 都能跑」）。
fn pick_device(host: &cpal::Host, substr: &str) -> Result<cpal::Device> {
    let needle = substr.to_lowercase();
    if !needle.is_empty() {
        for device in host.input_devices()? {
            if let Ok(name) = device.name() {
                if name.to_lowercase().contains(&needle) {
                    return Ok(device);
                }
            }
        }
        eprintln!("[audio] 未找到含 \"{substr}\" 的输入设备，回退系统默认输入设备");
    }
    host.default_input_device()
        .ok_or_else(|| anyhow!("没有任何可用输入设备"))
}

/// 打开麦克风，返回流 + 接收通道 + 采样率。
pub fn open(device_substr: &str) -> Result<AudioStream> {
    let host = cpal::default_host();
    let device = pick_device(&host, device_substr)?;
    open_device(&device)
}

pub fn open_device(device: &cpal::Device) -> Result<AudioStream> {
    let device_name = device.name().unwrap_or_else(|_| "<unknown>".into());

    let supported = device.default_input_config()?;
    let config = supported.config();
    let sample_format = supported.sample_format();
    let channels = config.channels as usize;
    let mic_sample_rate = config.sample_rate.0 as i32;

    eprintln!(
        "[audio] using \"{device_name}\" @ {mic_sample_rate}Hz ({sample_format:?}, {channels}ch) → 16000Hz mono"
    );

    let (tx, rx) = channel::<AudioChunk>();
    let err_fn = |err| eprintln!("[audio] stream error: {err:?}");

    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _| send_mono(&tx, data, channels, mic_sample_rate, |s| s),
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                send_mono(&tx, data, channels, mic_sample_rate, |s| {
                    s as f32 / i16::MAX as f32
                })
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _| {
                send_mono(&tx, data, channels, mic_sample_rate, |s| {
                    (s as f32 - 32768.0) / 32768.0
                })
            },
            err_fn,
            None,
        )?,
        other => return Err(anyhow!("不支持的采样格式: {other:?}")),
    };
    stream.play()?;

    Ok(AudioStream {
        guard: stream,
        rx,
        name: device_name,
    })
}

/// 下混单声道并送出
fn send_mono<T: Copy>(
    tx: &Sender<AudioChunk>,
    data: &[T],
    channels: usize,
    sample_rate: i32,
    conv: impl Fn(T) -> f32,
) {
    if data.is_empty() || channels == 0 {
        return;
    }
    let mono: Vec<f32> = data
        .chunks(channels)
        .map(|frame| {
            let sum: f32 = frame.iter().map(|&s| conv(s)).sum();
            sum / channels as f32
        })
        .collect();
    let _ = tx.send(AudioChunk {
        samples: mono,
        sample_rate,
        discontinuity: false,
    });
}
