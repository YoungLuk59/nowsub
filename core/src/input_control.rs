use crate::audio::{AudioStream, InputModule};
use nowsub_state::log;
use serde_json::{json, Value};
use std::sync::mpsc::SyncSender;

pub struct Request {
    pub selection: Option<String>,
    pub reply: SyncSender<Value>,
}

#[derive(Default)]
pub struct Inputs {
    devices: Vec<(String, String)>,
    shared: Vec<(String, String)>,
    active_shared: Option<String>,
}

impl Inputs {
    pub fn apply<'a>(
        &mut self,
        request: Request,
        source: &'a InputModule,
        aud_io: Option<&'a InputModule>,
        input: &mut Option<AudioStream<'a>>,
    ) -> bool {
        if !source.selectable() {
            let _ = request
                .reply
                .try_send(json!({"type":"inputs", "selectable":false,"devices":[],"active":null}));
            return false;
        }
        let mut changed = false;
        let result = match request.selection.as_deref() {
            None => {
                let result = source.list().map(|devices| self.devices = devices);
                self.refresh_shared(aud_io);
                result
            }
            Some(key) if key.starts_with("aud-io:") => {
                let name = &key["aud-io:".len()..];
                let opened = aud_io
                    .ok_or_else(|| anyhow::anyhow!("Aud-IO 输入模块不可用"))
                    .and_then(|module| module.open(name));
                opened.map(|next| {
                    *input = Some(next);
                    self.active_shared = Some(name.into());
                    changed = true;
                })
            }
            Some(id) if id == "default" || self.devices.iter().any(|(key, _)| key == id) => {
                source.open(id).map(|next| {
                    *input = Some(next);
                    self.active_shared = None;
                    changed = true;
                })
            }
            Some(_) => Err(anyhow::anyhow!("设备列表已变化")),
        };
        if let Some(selection) = request.selection.as_deref() {
            let kind = if selection.starts_with("aud-io:") { "aud-io" }
                else if selection.starts_with("loopback:") { "loopback" } else { "device" };
            if result.is_ok() {
                log::info("input", format_args!("selection_opened kind={kind}"));
            } else {
                log::warn("input", format_args!("selection_failed kind={kind}"));
            }
        } else if result.is_err() {
            log::warn("input", "enumeration_failed");
        }
        let _ = request
            .reply
            .try_send(self.snapshot(input, result.err().map(|error| error.to_string())));
        changed
    }

    pub fn refresh_shared(&mut self, aud_io: Option<&InputModule>) -> bool {
        let Some(devices) = aud_io.and_then(|module| module.list().ok()) else {
            return false;
        };
        if self.shared == devices {
            return false;
        }
        self.shared = devices;
        true
    }

    pub fn snapshot(&self, input: &Option<AudioStream<'_>>, error: Option<String>) -> Value {
        let active = self
            .active_shared
            .as_ref()
            .map(|id| format!("aud-io:{id}"))
            .or_else(|| {
                input.as_ref().map(|stream| {
                    if stream.selector == "default"
                        || stream.selector.starts_with("loopback:")
                        || self.devices.iter().any(|(id, _)| *id == stream.selector)
                    {
                        stream.selector.clone()
                    } else {
                        stream.name.clone()
                    }
                })
            });
        let devices = std::iter::once(json!({"id":"default","name":null}))
            .chain(
                self.devices
                    .iter()
                    .map(|(id, name)| json!({"id":id,"name":name})),
            )
            .chain(self.shared.iter().map(|(id, label)| json!({"id":format!("aud-io:{id}"),"name":label})))
            .chain(self.active_shared.iter().filter(|id| !self.shared.iter().any(|(key, _)| key == *id))
                .map(|id| json!({"id":format!("aud-io:{id}"),"name":format!("Aud-IO · {id}（等待音源）")})))
            .collect::<Vec<_>>();
        json!({"type":"inputs","selectable":true,"devices":devices,"active":active,"error":error})
    }
}
