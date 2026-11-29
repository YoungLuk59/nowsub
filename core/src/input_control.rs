use crate::audio::{AudioStream, InputModule};
use nowsub_state::log;
use serde_json::{json, Value};
use std::{path::Path, sync::mpsc::SyncSender};

const PREFERENCE: &str = "voice-input";

pub struct Request {
    pub selection: Option<String>,
    pub reply: SyncSender<Value>,
}

#[derive(Default)]
pub struct Inputs {
    devices: Vec<(String, String)>,
    shared: Vec<(String, String)>,
    active_shared: Option<String>,
    revision: u64,
}

impl Inputs {
    pub fn restore<'a>(
        &mut self,
        state: &Path,
        source: &'a InputModule,
        aud_io: Option<&'a InputModule>,
    ) -> Option<AudioStream<'a>> {
        let saved = nowsub_state::get(state, PREFERENCE)?;
        let id = saved.as_str()?;
        self.devices = source.list().unwrap_or_default();
        self.refresh_shared(aud_io);
        let selector = if id == "default" || id.starts_with("aud-io:") {
            Some(id)
        } else {
            find_device(id, &self.devices)
        }?
        .to_owned();
        let restored = self.open(&selector, source, aud_io);
        if restored.is_err() {
            log::warn("input", "saved_selection_unavailable");
        }
        restored.ok()
    }

    fn open<'a>(
        &mut self,
        id: &str,
        source: &'a InputModule,
        aud_io: Option<&'a InputModule>,
    ) -> anyhow::Result<AudioStream<'a>> {
        if let Some(id) = id.strip_prefix("aud-io:") {
            let stream = aud_io
                .ok_or_else(|| anyhow::anyhow!("Aud-IO 输入模块不可用"))?
                .open(id)?;
            self.active_shared = Some(id.into());
            return Ok(stream);
        }
        let stream = source.open(id)?;
        self.active_shared = None;
        Ok(stream)
    }

    pub fn apply<'a>(
        &mut self,
        request: Request,
        source: &'a InputModule,
        aud_io: Option<&'a InputModule>,
        input: &mut Option<AudioStream<'a>>,
        state: Option<&Path>,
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
            Some(id)
                if id == "default"
                    || id.starts_with("aud-io:")
                    || self.devices.iter().any(|(key, _)| key == id) =>
            {
                (|| {
                    let current = input.as_ref().is_some_and(|stream| {
                        if let Some(shared) = &self.active_shared {
                            id.strip_prefix("aud-io:") == Some(shared.as_str())
                        } else {
                            stream.selector == id
                        }
                    });
                    if !current {
                        *input = Some(self.open(id, source, aud_io)?);
                        changed = true;
                    }
                    if let Some(state) = state {
                        nowsub_state::set(state, PREFERENCE, json!(id))?;
                    }
                    Ok(())
                })()
            }
            Some(_) => Err(anyhow::anyhow!("设备列表已变化")),
        };
        if let Some(selection) = request.selection.as_deref() {
            let kind = if selection.starts_with("aud-io:") {
                "aud-io"
            } else if selection.starts_with("loopback:") {
                "loopback"
            } else {
                "device"
            };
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

    pub fn snapshot(&mut self, input: &Option<AudioStream<'_>>, error: Option<String>) -> Value {
        self.revision += 1;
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
        json!({"type":"inputs","selectable":true,"devices":devices,"active":active,"error":error,"revision":self.revision})
    }
}

fn find_device<'a>(saved: &str, devices: &'a [(String, String)]) -> Option<&'a str> {
    if let Some((id, _)) = devices.iter().find(|(id, _)| id == saved) {
        return Some(id);
    }
    let loopback = saved.starts_with("loopback:");
    let (_, name) = saved
        .strip_prefix("loopback:")
        .unwrap_or(saved)
        .split_once(':')?;
    let mut matches = devices
        .iter()
        .filter(|(id, label)| id.starts_with("loopback:") == loopback && label == name);
    let (id, _) = matches.next()?;
    matches.next().is_none().then_some(id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_reordered_devices_only_when_the_name_and_kind_match() {
        let mut devices = vec![
            ("0:Speakers".into(), "Speakers".into()),
            ("loopback:2:Speakers".into(), "Speakers".into()),
            ("1:Microphone".into(), "Microphone".into()),
        ];
        assert_eq!(
            find_device("loopback:0:Speakers", &devices),
            Some("loopback:2:Speakers")
        );
        assert_eq!(find_device("2:Microphone", &devices), Some("1:Microphone"));
        assert_eq!(find_device("loopback:2:Microphone", &devices), None);
        devices.push(("3:Microphone".into(), "Microphone".into()));
        assert_eq!(find_device("2:Microphone", &devices), None);
    }
}
