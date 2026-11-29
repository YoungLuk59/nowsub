use crate::input_control;
use serde_json::{json, Value};
use std::sync::mpsc::SyncSender;

pub const QUEUE_CAP: usize = 8;

pub enum Command {
    Input(input_control::Request),
    Translation(TranslationRequest),
}

pub struct TranslationRequest {
    pub enabled: Option<bool>,
    pub reply: SyncSender<Value>,
}

impl TranslationRequest {
    pub fn apply<T>(self, stage: &mut Option<T>, load: impl FnOnce() -> anyhow::Result<T>) {
        let result = match self.enabled {
            Some(false) => {
                *stage = None;
                Ok(())
            }
            Some(true) if stage.is_none() => load().map(|next| *stage = Some(next)),
            _ => Ok(()),
        };
        let mut response = json!({"type":"translation","enabled":stage.is_some()});
        if let Err(error) = result {
            response["error"] = json!(error.to_string());
        }
        let _ = self.reply.try_send(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn unavailable_translator_remains_off_and_enable_is_idempotent() {
        let mut stage = None;
        let mut request = |enabled, failure| {
            let (reply, response) = mpsc::sync_channel(1);
            TranslationRequest { enabled, reply }.apply(&mut stage, || {
                if failure {
                    anyhow::bail!("模型未就绪");
                }
                Ok(())
            });
            response.recv().unwrap()
        };
        assert_eq!(
            request(Some(true), true),
            json!({"type":"translation","enabled":false,"error":"模型未就绪"})
        );
        assert_eq!(request(Some(true), false)["enabled"], true);
        assert_eq!(request(Some(true), true)["enabled"], true);
        assert_eq!(request(None, true)["enabled"], true);
        assert_eq!(request(Some(false), true)["enabled"], false);
    }
}
