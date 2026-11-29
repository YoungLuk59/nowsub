use crate::text::{self, Processed};
use crate::Config;
use sherpa_onnx_sys as sys;
use std::ffi::{CStr, CString};

pub struct Recognizer {
    ptr: *const sys::OfflineRecognizer,
}

impl Recognizer {
    pub fn create(args: &Config) -> anyhow::Result<Self> {
        Self::try_create(args).ok_or_else(|| anyhow::anyhow!("SenseVoice 初始化失败"))
    }

    fn try_create(args: &Config) -> Option<Self> {
        // 这些 CString 只需在创建期间存活（C-API 创建时会拷贝字符串）
        let model = CString::new(args.model.as_str()).ok()?;
        let tokens = CString::new(args.tokens.as_str()).ok()?;
        let language = CString::new(args.language.as_str()).ok()?;
        let provider = "cpu";
        let provider_c = CString::new(provider).ok()?;

        let mut config: sys::OfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config.sample_rate = 16000;
        config.feat_config.feature_dim = 80;
        config.model_config.sense_voice.model = model.as_ptr();
        config.model_config.sense_voice.language = language.as_ptr();
        config.model_config.sense_voice.use_itn = args.use_itn as i32;
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.num_threads = args.threads;
        config.model_config.provider = provider_c.as_ptr();
        config.model_config.debug = args.debug as i32;
        config.max_active_paths = 4;

        eprintln!(
            "[asr] loading SenseVoice ({}) provider={provider} ...",
            args.model
        );
        let ptr = unsafe { sys::SherpaOnnxCreateOfflineRecognizer(&config) };
        if ptr.is_null() {
            None
        } else {
            eprintln!("[asr] SenseVoice ready (provider={provider})");
            Some(Recognizer { ptr })
        }
    }

    /// 对一段单声道 f32 跑识别，返回后处理结果。空文本返回 None。
    /// forced_lang：单语固定模式下覆盖检测到的语种。
    pub fn transcribe(
        &self,
        sample_rate: i32,
        samples: &[f32],
        forced_lang: &Option<String>,
    ) -> Option<Processed> {
        let json = unsafe {
            let stream = sys::SherpaOnnxCreateOfflineStream(self.ptr);
            sys::SherpaOnnxAcceptWaveformOffline(
                stream,
                sample_rate,
                samples.as_ptr(),
                samples.len() as i32,
            );
            sys::SherpaOnnxDecodeOfflineStream(self.ptr, stream);
            let json_ptr = sys::SherpaOnnxGetOfflineStreamResultAsJson(stream);
            let json = if json_ptr.is_null() {
                None
            } else {
                let s = CStr::from_ptr(json_ptr).to_string_lossy().into_owned();
                sys::SherpaOnnxDestroyOfflineStreamResultJson(json_ptr);
                Some(s)
            };
            sys::SherpaOnnxDestroyOfflineStream(stream);
            json
        }?;

        if std::env::var("SV_DUMP").is_ok() {
            eprintln!("[dump] json={json}");
        }

        let v: serde_json::Value = serde_json::from_str(&json).ok()?;
        let raw_text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
        let lang = v.get("lang").and_then(|x| x.as_str()).unwrap_or("");
        let emotion = v.get("emotion").and_then(|x| x.as_str()).unwrap_or("");
        let event = v.get("event").and_then(|x| x.as_str()).unwrap_or("");

        let mut p = text::process(raw_text, lang, emotion, event);
        if p.text.is_empty() {
            return None;
        }
        if let Some(l) = forced_lang {
            p.lang = Some(l.clone());
        }
        Some(p)
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe { sys::SherpaOnnxDestroyOfflineRecognizer(self.ptr) }
    }
}
