use crate::audio::{AudioStream, InputModule};
use serde_json::{json, Value};
use std::sync::mpsc::SyncSender;

pub const QUEUE_CAP: usize = 8;

pub struct Request {
    pub selection: Option<String>,
    pub reply: SyncSender<Value>,
}

#[derive(Default)]
pub struct Inputs {
    devices: Vec<(String, String)>,
}

impl Inputs {
    pub fn apply<'a>(
        &mut self,
        request: Request,
        source: &'a InputModule,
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
            None => source.list().map(|devices| self.devices = devices),
            Some(id) if id == "default" || self.devices.iter().any(|(key, _)| key == id) => {
                source.open(id).map(|next| {
                    *input = Some(next);
                    changed = true;
                })
            }
            Some(_) => Err(anyhow::anyhow!("设备列表已变化")),
        };
        let active = input.as_ref().map(|stream| stream.name.as_str());
        let devices = std::iter::once(json!({"id":"default","name":null}))
            .chain(
                self.devices
                    .iter()
                    .map(|(id, name)| json!({"id":id,"name":name})),
            )
            .collect::<Vec<_>>();
        let _ = request.reply.try_send(
            json!({"type":"inputs","selectable":true,"devices":devices,"active":active,
            "error":result.err().map(|error| error.to_string())}),
        );
        changed
    }
}
