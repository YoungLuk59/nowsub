use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionStyle {
    font: Option<String>,
    size: f64,
    hold: f64,
    outline: f64,
    shadow: f64,
    blur: f64,
    distance: f64,
    letter_spacing: f64,
    text_color: String,
    outline_color: String,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        Self {
            font: None,
            size: 50.0,
            hold: 4.0,
            outline: 8.0,
            shadow: 55.0,
            blur: 5.0,
            distance: 3.0,
            letter_spacing: 1.1,
            text_color: "#ffffff".into(),
            outline_color: "#000000".into(),
        }
    }
}

impl CaptionStyle {
    fn apply(&mut self, patch: &Value) -> bool {
        let before = self.clone();
        match &patch["font"] {
            Value::Null if patch.get("font").is_some() => self.font = None,
            Value::String(name) => {
                let name = name.trim();
                if name.len() <= 120 && !name.chars().any(char::is_control) {
                    self.font = (!name.is_empty()).then(|| name.into());
                }
            }
            _ => {}
        }
        for (key, field, min, max) in [
            ("size", &mut self.size, 12.0, 150.0),
            ("hold", &mut self.hold, 0.5, 30.0),
            ("outline", &mut self.outline, 0.0, 24.0),
            ("shadow", &mut self.shadow, 0.0, 100.0),
            ("blur", &mut self.blur, 0.0, 16.0),
            ("distance", &mut self.distance, 0.0, 32.0),
            ("letterSpacing", &mut self.letter_spacing, 0.8, 1.5),
        ] {
            if let Some(value) = patch[key].as_f64().filter(|value| value.is_finite()) {
                *field = value.clamp(min, max);
            }
        }
        for (key, field) in [
            ("textColor", &mut self.text_color),
            ("outlineColor", &mut self.outline_color),
        ] {
            if let Some(color) = patch[key]
                .as_str()
                .and_then(|color| color.strip_prefix('#'))
            {
                if color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    *field = format!("#{}", color.to_ascii_lowercase());
                }
            }
        }
        *self != before
    }

    pub fn hold(&self) -> Duration {
        Duration::from_secs_f64(self.hold)
    }
}

pub struct StyleState {
    value: CaptionStyle,
    path: Option<PathBuf>,
    pending_save: Option<(Instant, Instant)>,
}

impl Default for StyleState {
    fn default() -> Self {
        Self::at_path(None)
    }
}

impl StyleState {
    pub fn load() -> Self {
        let path = std::env::var_os("NOWSUB_STATE_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map(|path| path.join("caption-style.json"));
        Self::at_path(path)
    }

    fn at_path(path: Option<PathBuf>) -> Self {
        let mut value = CaptionStyle::default();
        if let Some(bytes) = path
            .as_deref()
            .and_then(|path| fs::read(path).ok())
            .filter(|bytes| bytes.len() <= 4096)
        {
            if let Ok(patch) = serde_json::from_slice(&bytes) {
                value.apply(&patch);
            }
        }
        Self {
            value,
            path,
            pending_save: None,
        }
    }

    pub fn apply(&mut self, patch: &Value) -> bool {
        if !self.value.apply(patch) {
            return false;
        }
        if self.path.is_some() {
            let now = Instant::now();
            let first = self.pending_save.map_or(now, |(first, _)| first);
            self.pending_save = Some((first, now));
        }
        true
    }

    pub fn hold(&self) -> Duration {
        self.value.hold()
    }

    pub fn snapshot(&self) -> String {
        serde_json::json!({"type": "style", "data": self.value}).to_string()
    }

    pub fn save_pending(&mut self, flush: bool) {
        if let (Some((first, updated)), Some(path)) = (self.pending_save, &self.path) {
            if flush
                || updated.elapsed() >= Duration::from_millis(120)
                || first.elapsed() >= Duration::from_secs(1)
            {
                self.pending_save = None;
                if let Err(error) = save(path, &self.value) {
                    eprintln!("[ws] 无法保存字幕样式：{error}");
                }
            }
        }
    }
}

fn save(path: &Path, style: &CaptionStyle) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        serde_json::to_writer(&mut file, style)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn style_changes_preserve_unspecified_fields_and_survive_restart() {
        let directory = std::env::temp_dir().join(format!("nowsub-style-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("caption-style.json");
        let mut style = StyleState::at_path(Some(path.clone()));
        assert_eq!(style.value.letter_spacing, 1.1);
        assert!(style.apply(&json!({"size": 999, "font": "Arial", "textColor": "#AA7702"})));
        style.save_pending(true);
        assert!(style.apply(&json!({"hold": 0.75, "font": null, "outlineColor": "inherit"})));
        style.save_pending(true);

        assert_eq!(
            StyleState::at_path(Some(path.clone())).value.letter_spacing,
            1.1
        );
        assert!(style.apply(&json!({"letterSpacing": 1.18})));
        style.save_pending(true);
        let loaded = StyleState::at_path(Some(path));
        assert_eq!(loaded.value.size, 150.0);
        assert_eq!(loaded.value.hold, 0.75);
        assert_eq!(loaded.value.font, None);
        assert_eq!(loaded.value.text_color, "#aa7702");
        assert_eq!(loaded.value.outline_color, "#000000");
        assert_eq!(loaded.value.letter_spacing, 1.18);
        fs::remove_file(directory.join("caption-style.json")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
