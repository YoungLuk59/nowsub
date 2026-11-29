use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

const EXTENSION: &str = ".skin.nowsub";
const MAX_PACKAGE: u64 = 24 * 1024 * 1024;
const MAX_COVER: u64 = 768 * 1024;

pub struct Library {
    root: PathBuf,
    settings: Value,
    items: BTreeMap<String, Value>,
}

impl Library {
    pub fn open(state: &Path) -> Self {
        let mut library = Self {
            root: state.to_owned(),
            settings: fs::read(state.join("skin-settings.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({"active":"default","values":{}})),
            items: BTreeMap::new(),
        };
        library.scan();
        library
    }

    fn scan(&mut self) {
        self.items.clear();
        self.items.insert(
            "default".into(),
            json!({
                "id":"default","name":"默认字幕","author":{"name":"NowSub"},
                "version":"1.0.0","link":"https://nowsub.magiconch.com/","settings":[]
            }),
        );
        let Ok(files) = fs::read_dir(self.root.join("skins")) else {
            return;
        };
        for file in files.flatten() {
            if !file.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let Ok(skin) = read(&file.path()) else {
                continue;
            };
            let id = skin["id"].as_str().unwrap().to_owned();
            if self
                .items
                .get(&id)
                .is_some_and(|old| version(&old["version"]) >= version(&skin["version"]))
            {
                continue;
            }
            self.items.insert(id, skin);
        }
    }

    pub fn import(&mut self, source: &Path) -> Result<()> {
        let manifest = read(source)?;
        let directory = self.root.join("skins");
        fs::create_dir_all(&directory)?;
        let name = manifest["name"]
            .as_str()
            .unwrap()
            .chars()
            .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
            .collect::<String>();
        let name = name.trim_matches(|ch: char| ch == '.' || ch.is_whitespace());
        let version = manifest["version"].as_str().unwrap();
        let stem = format!(
            "{}-v{version}",
            if name.is_empty() {
                manifest["id"].as_str().unwrap()
            } else {
                name
            }
        );
        for i in 1..10_000 {
            let file = if i == 1 {
                format!("{stem}{EXTENSION}")
            } else {
                format!("{stem} ({i}){EXTENSION}")
            };
            let target = directory.join(file);
            let output = match File::create_new(&target) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            let result = (|| {
                let mut src = File::open(source)?.take(MAX_PACKAGE + 1);
                let mut out = output;
                let size = io::copy(&mut src, &mut out)?;
                drop(out);
                ensure!(size <= MAX_PACKAGE, "字幕皮肤包超出大小限制");
                read(&target)?;
                Ok::<_, anyhow::Error>(())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&target);
            }
            result?;
            self.scan();
            return Ok(());
        }
        anyhow::bail!("无法为皮肤分配文件名")
    }

    fn active(&self) -> &str {
        self.settings["active"]
            .as_str()
            .filter(|key| self.items.contains_key(*key))
            .unwrap_or("default")
    }
    fn values(&self) -> Map<String, Value> {
        let id = self.active();
        let mut out = Map::new();
        if let Some(fields) = self.items[id]["settings"].as_array() {
            for field in fields {
                let key = field["key"].as_str().unwrap();
                let stored = &self.settings["values"][id][key];
                out.insert(
                    key.to_owned(),
                    if valid_value(field, stored) {
                        stored.clone()
                    } else {
                        field["default"].clone()
                    },
                );
            }
        }
        out
    }
    pub fn snapshot(&self) -> Value {
        json!({"active":self.active(),"items":self.items.values().collect::<Vec<&Value>>(),"values":self.values()})
    }
    pub fn choices(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        let active = self.active();
        self.items
            .iter()
            .map(move |(id, skin)| (id.as_str(), skin["name"].as_str().unwrap(), id == active))
    }
    pub fn link(&self, id: &str) -> Option<&str> {
        self.items.get(id)?["link"].as_str()
    }
    pub fn select(&mut self, id: &str) -> Result<()> {
        ensure!(self.items.contains_key(id), "找不到字幕皮肤");
        let mut next = self.settings.clone();
        next["active"] = json!(id);
        self.store(next)
    }
    pub fn update(&mut self, changes: &Value) -> Result<()> {
        let id = self.active().to_owned();
        let skin = &self.items[&id];
        let fields = skin["settings"].as_array().context("无效的皮肤设置")?;
        let changes = changes.as_object().context("无效的设置值")?;
        let mut next = self.settings.clone();
        let mut values = self.values();
        for (key, value) in changes {
            let field = fields
                .iter()
                .find(|field| field["key"] == *key)
                .context("未知的皮肤设置项")?;
            ensure!(valid_value(field, value), "无效的设置值：{key}");
            values.insert(key.clone(), value.clone());
        }
        if !next["values"].is_object() {
            next["values"] = json!({});
        }
        next["values"][id] = Value::Object(values);
        self.store(next)
    }
    fn store(&mut self, next: Value) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let staging = self
            .root
            .join(format!("skin-settings-{}.tmp", std::process::id()));
        fs::write(&staging, serde_json::to_vec_pretty(&next)?)?;
        fs::rename(staging, self.root.join("skin-settings.json"))?;
        self.settings = next;
        Ok(())
    }
    pub fn style(&self) -> Value {
        let mut style = json!({
            "font":null,"size":50,"hold":4,"outline":8,"shadow":55,"blur":5,"distance":3,
            "textColor":"#ffffff","outlineColor":"#000000","letterSpacing":1.1
        });
        let skin = &self.items[self.active()];
        if let Some(base) = skin["style"].as_object() {
            style.as_object_mut().unwrap().extend(base.clone());
        }
        let values = self.values();
        if let Some(fields) = skin["settings"].as_array() {
            for field in fields {
                if let (Some(target), Some(key)) =
                    (field["styleKey"].as_str(), field["key"].as_str())
                {
                    if let Some(value) = values.get(key).filter(|value| valid_style(target, value))
                    {
                        style[target] = value.clone();
                    }
                }
            }
        }
        style
    }
}

pub fn read(file: &Path) -> Result<Value> {
    ensure!(
        file.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.to_ascii_lowercase().ends_with(EXTENSION)),
        "请选择 .skin.nowsub 文件"
    );
    let input = File::open(file)?;
    ensure!(
        input.metadata()?.len() <= MAX_PACKAGE,
        "字幕皮肤包超出大小限制"
    );
    let mut zip = ZipArchive::new(input).context("字幕皮肤必须是 ZIP 包")?;
    ensure!(zip.len() <= 256, "字幕皮肤包文件数量过多");
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        ensure!(
            entry.enclosed_name().is_some() && !entry.is_symlink(),
            "字幕皮肤包包含无效路径"
        );
    }
    let manifest = contents(&mut zip, "manifest.json", 64 * 1024)?;
    let mut skin: Value = serde_json::from_slice(&manifest)?;
    ensure!(skin["schema"] == 1, "字幕皮肤清单版本不支持");
    let id = skin["id"].as_str().context("皮肤缺少 ID")?;
    ensure!(
        id != "default"
            && !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.')),
        "皮肤 ID 无效"
    );
    ensure!(nonempty(&skin["name"], 60), "皮肤名称无效");
    ensure!(nonempty(&skin["author"]["name"], 60), "皮肤作者无效");
    ensure!(safe_link(&skin["link"]), "皮肤链接必须为 HTTPS");
    if !skin["author"]["link"].is_null() {
        ensure!(safe_link(&skin["author"]["link"]), "作者链接必须为 HTTPS");
    }
    ensure!(
        version(&skin["version"]).is_some(),
        "皮肤版本必须是三段数字"
    );
    let cover = skin["preview"].as_str().context("皮肤缺少矩形封面文件")?;
    ensure!(cover.ends_with(".png"), "皮肤封面需为 PNG");
    let png = contents(&mut zip, cover, MAX_COVER)?;
    ensure!(
        png.len() > 33 && &png[..8] == b"\x89PNG\r\n\x1a\n" && &png[12..16] == b"IHDR",
        "皮肤封面 PNG 无效"
    );
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    ensure!(
        height > 0 && width > height && width <= 2048 && height <= 1536,
        "皮肤封面需为横向矩形"
    );
    if skin["settings"].is_null() {
        skin["settings"] = json!([]);
    }
    let fields = skin["settings"].as_array().context("无效的皮肤设置列表")?;
    ensure!(fields.len() <= 24, "皮肤设置项过多");
    let mut seen = std::collections::HashSet::new();
    for field in fields {
        let key = field["key"].as_str().context("皮肤设置项缺少键名")?;
        ensure!(
            !key.is_empty()
                && key.len() <= 32
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && seen.insert(key)
                && nonempty(&field["label"], 40),
            "皮肤设置项无效"
        );
        ensure!(
            valid_value(field, &field["default"]),
            "皮肤设置项的默认值无效：{key}"
        );
        if let Some(target) = field["styleKey"].as_str() {
            ensure!(
                valid_style(target, &field["default"]),
                "皮肤样式绑定无效：{key}"
            );
            if field["type"] == "range" {
                ensure!(
                    valid_style(target, &field["min"]) && valid_style(target, &field["max"]),
                    "绑定的范围超出字幕参数限制"
                );
            }
        }
    }
    if let Some(style) = skin["style"].as_object() {
        ensure!(
            style.iter().all(|(key, value)| valid_style(key, value)),
            "皮肤包含无效的字幕样式"
        );
    }
    skin["cover"] = json!(format!("data:image/png;base64,{}", STANDARD.encode(png)));
    Ok(skin)
}

fn valid_style(key: &str, value: &Value) -> bool {
    match key {
        "font" => value.is_null() || nonempty(value, 100),
        "textColor" | "outlineColor" => color(value),
        "size" => within(value, 12., 150.),
        "hold" => within(value, 0.5, 30.),
        "outline" => within(value, 0., 24.),
        "shadow" => within(value, 0., 100.),
        "blur" => within(value, 0., 16.),
        "distance" => within(value, 0., 32.),
        "letterSpacing" => within(value, 0.8, 1.5),
        _ => false,
    }
}

fn valid_value(field: &Value, value: &Value) -> bool {
    match field["type"].as_str() {
        Some("range") => {
            let (Some(min), Some(max), Some(step), Some(v)) = (
                field["min"].as_f64(),
                field["max"].as_f64(),
                field["step"].as_f64(),
                value.as_f64(),
            ) else {
                return false;
            };
            if step <= 0. || min >= max || !(min..=max).contains(&v) {
                return false;
            }
            let steps = (v - min) / step;
            steps.is_finite() && (steps - steps.round()).abs() <= 0.000_001
        }
        Some("toggle") => value.is_boolean(),
        Some("color") => color(value),
        Some("text") => value.as_str().is_some_and(|s| s.chars().count() <= 100),
        Some("select") => field["options"].as_array().is_some_and(|options| {
            options.len() <= 20
                && options
                    .iter()
                    .all(|item| nonempty(&item["label"], 40) && nonempty(&item["value"], 80))
                && options.iter().any(|item| item["value"] == *value)
        }),
        _ => false,
    }
}

fn contents(zip: &mut ZipArchive<File>, name: &str, max: u64) -> Result<Vec<u8>> {
    let file = zip.by_name(name)?;
    ensure!(file.is_file() && file.size() <= max, "皮肤资源过大或无效");
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "皮肤资源过大");
    Ok(bytes)
}

fn safe_link(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .is_some_and(|u| {
            u.scheme() == "https"
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
}
fn nonempty(value: &Value, limit: usize) -> bool {
    value.as_str().is_some_and(|s| {
        !s.trim().is_empty() && s.chars().count() <= limit && !s.chars().any(char::is_control)
    })
}
fn within(value: &Value, min: f64, max: f64) -> bool {
    value.as_f64().is_some_and(|n| (min..=max).contains(&n))
}
fn color(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|c| c.is_ascii_hexdigit())
    })
}
fn version(value: &Value) -> Option<[u32; 3]> {
    let mut parts = value.as_str()?.split('.');
    let numbers = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(numbers)
}
