use crate::locale::UiLocale;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

const LAYOUT: [(&str, f64); 3] = [("size", 50.0), ("letterSpacing", 1.1), ("lineHeight", 1.18)];

fn shared_layout(key: &str) -> bool {
    LAYOUT.iter().any(|(item, _)| *item == key)
}

const EXTENSION: &str = ".skin.nowsub";
const MAX_PACKAGE: u64 = 24 * 1024 * 1024;
const MAX_COVER: u64 = 768 * 1024;
const MAX_BACKGROUND: u64 = 45 * 1024;
const MAX_FONT: u64 = 8 * 1024 * 1024;

struct SkinPackage {
    manifest: Value,
    background: Option<String>,
    font_digest: Option<String>,
}

struct FontResource {
    package: PathBuf,
    route: String,
}

pub struct Library {
    root: PathBuf,
    settings: Value,
    items: BTreeMap<String, Value>,
    backgrounds: BTreeMap<String, String>,
    fonts: BTreeMap<String, FontResource>,
    served_font: Vec<u8>,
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
            backgrounds: BTreeMap::new(),
            fonts: BTreeMap::new(),
            served_font: Vec::new(),
        };
        library.scan();
        if !library.settings["layout"].is_object() {
            // 从当前皮肤迁移旧的手工设置，之后切换皮肤共用这一套排版。
            let active = library.active();
            let layout = LAYOUT
                .into_iter()
                .filter_map(|(key, _)| {
                    [
                        &library.settings["styles"][active][key],
                        &library.settings["styles"]["default"][key],
                        &library.items[active]["style"][key],
                    ]
                    .into_iter()
                    .find(|value| valid_style(key, value))
                    .map(|value| (key.to_owned(), value.clone()))
                })
                .collect::<Map<_, _>>();
            library.settings["layout"] = Value::Object(layout);
        }
        library
    }

    fn scan(&mut self) {
        self.items.clear();
        self.backgrounds.clear();
        self.fonts.clear();
        self.served_font.clear();
        self.items.insert(
            "default".into(),
            json!({
                "id":"default","name":"默认字幕","names":{"ja":"既定字幕","en":"Default captions","yue":"預設字幕","ko":"기본 자막"},"author":{"name":"NowSub"},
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
            let path = file.path();
            let Ok(SkinPackage {
                manifest: skin,
                background,
                font_digest,
            }) = read_package(&path)
            else {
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
            self.backgrounds.remove(&id);
            if let Some(background) = background {
                self.backgrounds.insert(id.clone(), background);
            }
            self.fonts.remove(&id);
            if let Some(digest) = font_digest {
                self.fonts.insert(
                    id.clone(),
                    FontResource {
                        package: path,
                        route: format!("/skin-font/{digest}.woff2"),
                    },
                );
            }
            self.items.insert(id, skin);
        }
    }

    pub fn import(&mut self, source: &Path) -> Result<String> {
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
                let copied = read(&target)?;
                ensure!(
                    copied["id"] == manifest["id"] && copied["version"] == manifest["version"],
                    "皮肤文件在导入期间发生了变化"
                );
                Ok::<_, anyhow::Error>(())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&target);
            }
            result?;
            self.scan();
            return Ok(manifest["id"].as_str().unwrap().to_owned());
        }
        anyhow::bail!("无法为皮肤分配文件名")
    }

    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        ensure!(
            id != "default" && id != self.active(),
            "默认和当前皮肤无法卸载"
        );
        ensure!(self.items.contains_key(id), "找不到字幕皮肤");
        let result = (|| {
            for entry in fs::read_dir(self.root.join("skins"))? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && read(&entry.path()).is_ok_and(|skin| skin["id"] == id)
                {
                    fs::remove_file(entry.path()).context("无法移除皮肤库中的文件")?;
                }
            }
            Ok(())
        })();
        self.scan();
        result
    }

    pub fn desktop_font(&self, style: &Value) -> Option<String> {
        let id = self.active();
        let resource = self.fonts.get(id)?;
        let skin = &self.items[id];
        if style["font"] != skin["style"]["font"] || style["fontFile"] != skin["fontFile"] {
            return None;
        }
        Some(format!("https://app.nowsub.invalid{}", resource.route))
    }

    pub fn font_bytes(&mut self, route: &str) -> Option<&[u8]> {
        let id = self.active();
        let resource = self.fonts.get(id).filter(|font| font.route == route)?;
        let entry = self.items[id]["fontResource"].as_str()?;
        let mut zip = ZipArchive::new(File::open(&resource.package).ok()?).ok()?;
        let bytes = contents(&mut zip, entry, MAX_FONT).ok()?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if route != format!("/skin-font/{digest}.woff2") {
            return None;
        }
        self.served_font = bytes;
        Some(&self.served_font)
    }

    pub fn restore_style(&self) -> bool {
        self.settings["layout"]
            .as_object()
            .is_some_and(|layout| !layout.is_empty())
            || self.settings["active"]
                .as_str()
                .is_some_and(|id| id != "default")
            || self.settings["styles"]["default"].is_object()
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
    pub fn snapshot(&self, locale: &UiLocale) -> Value {
        let items = self
            .items
            .values()
            .cloned()
            .map(|mut skin| {
                skin["displayName"] = json!(locale.skin_name(&skin));
                if let Some(fields) = skin["settings"].as_array_mut() {
                    fields.retain(|field| !field["styleKey"].as_str().is_some_and(shared_layout));
                }
                skin
            })
            .collect::<Vec<_>>();
        json!({"active":self.active(),"items":items,"values":self.values()})
    }
    pub fn choices<'a>(
        &'a self,
        locale: &'a UiLocale,
    ) -> impl Iterator<Item = (&'a str, &'a str, bool)> {
        let active = self.active();
        self.items
            .iter()
            .map(move |(id, skin)| (id.as_str(), locale.skin_name(skin), id == active))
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
                .find(|field| {
                    field["key"] == *key && !field["styleKey"].as_str().is_some_and(shared_layout)
                })
                .context("未知的皮肤设置项")?;
            ensure!(valid_value(field, value), "无效的设置值：{key}");
            values.insert(key.clone(), value.clone());
            if let (Some(target), Some(overrides)) = (
                field["styleKey"].as_str(),
                next["styles"][&id].as_object_mut(),
            ) {
                overrides.remove(target);
            }
        }
        if !next["values"].is_object() {
            next["values"] = json!({});
        }
        next["values"][id] = Value::Object(values);
        self.store(next)
    }

    pub fn remember_default_style(&mut self, style: &Value) -> Result<()> {
        if self.active() != "default" || self.settings["styles"]["default"].is_object() {
            return Ok(());
        }
        let Some(values) = style.as_object() else {
            return Ok(());
        };
        let values: Map<String, Value> = values
            .iter()
            .filter(|(key, value)| {
                valid_style(key, value)
                    && (!shared_layout(key) || self.settings["layout"].get(key).is_none())
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.update_style(&Value::Object(values))
    }

    pub fn reset_style(&mut self, id: Option<&str>) -> Result<bool> {
        let id = id.unwrap_or_else(|| self.active());
        ensure!(self.items.contains_key(id), "找不到字幕皮肤");
        let active = id == self.active();
        let mut next = self.settings.clone();
        for section in ["styles", "values"] {
            if let Some(items) = next[section].as_object_mut() {
                items.remove(id);
            }
        }
        self.store(next)?;
        Ok(active)
    }

    pub fn update_style(&mut self, patch: &Value) -> Result<()> {
        let changes = patch.as_object().context("无效的字幕样式")?;
        ensure!(
            changes.iter().all(|(key, value)| valid_style(key, value)),
            "无效的字幕样式值"
        );
        let id = self.active();
        let mut next = self.settings.clone();
        if !next["styles"].is_object() {
            next["styles"] = json!({});
        }
        let mut overrides = next["styles"][id].as_object().cloned().unwrap_or_default();
        for (key, value) in changes {
            if shared_layout(key) {
                next["layout"][key] = value.clone();
            } else {
                overrides.insert(key.clone(), value.clone());
            }
        }
        if !overrides.is_empty() {
            next["styles"][id] = Value::Object(overrides);
        }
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
            "font":null,"hue":116,"size":50,"hold":4,"outline":8,"shadow":55,"blur":5,"distance":3,
            "textColor":"#ffffff","outlineColor":"#000000","letterSpacing":1.1
        });
        let skin = &self.items[self.active()];
        if let Some(base) = skin["style"].as_object() {
            style.as_object_mut().unwrap().extend(base.clone());
        }
        style["backgroundImage"] = json!(self.backgrounds.get(self.active()));
        style["backgroundFill"] = json!(skin["backgroundFill"].as_bool().unwrap_or(false));
        style["terminal"] = json!(skin["terminal"].as_bool().unwrap_or(false));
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
        if let Some(overrides) = self.settings["styles"][self.active()].as_object() {
            for (key, value) in overrides
                .iter()
                .filter(|(key, value)| valid_style(key, value))
            {
                style[key] = value.clone();
            }
        }
        for (key, default) in LAYOUT {
            let value = &self.settings["layout"][key];
            style[key] = if valid_style(key, value) {
                value.clone()
            } else {
                json!(default)
            };
        }
        style["fontFile"] = if style["font"] == skin["style"]["font"] {
            skin["fontFile"].clone()
        } else {
            Value::Null
        };
        style
    }
}

pub fn read(file: &Path) -> Result<Value> {
    read_package(file).map(|package| package.manifest)
}

fn read_package(file: &Path) -> Result<SkinPackage> {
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
    if let Some(names) = skin.get("names") {
        let names = names.as_object().context("皮肤本地化名称无效")?;
        let mut tags = std::collections::HashSet::new();
        ensure!(
            names.iter().all(|(tag, name)| {
                let mut subtags = tag.split('-');
                let language = subtags.next().unwrap();
                (2..=8).contains(&language.len())
                    && language.bytes().all(|byte| byte.is_ascii_alphabetic())
                    && subtags.all(|part| {
                        (1..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    })
                    && tags.insert(tag.to_ascii_lowercase())
                    && nonempty(name, 60)
            }),
            "皮肤本地化名称无效"
        );
    }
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
    let cover = skin_image(&mut zip, cover, MAX_COVER, 1536).context("皮肤封面无效")?;
    if let Some(terminal) = skin.get("terminal") {
        ensure!(
            terminal.is_boolean()
                && (terminal.as_bool() == Some(false) || skin["background"].is_null()),
            "命令提示行皮肤使用内置背景"
        );
    }
    if let Some(fill) = skin.get("backgroundFill") {
        ensure!(
            fill.is_boolean() && skin["background"].is_string(),
            "字幕背景铺满选项需要有效的包内背景"
        );
    }
    let background = if !skin["background"].is_null() {
        let path = skin["background"].as_str().context("字幕背景文件名无效")?;
        Some(skin_image(&mut zip, path, MAX_BACKGROUND, 512).context("字幕背景无效")?)
    } else {
        None
    };
    let font_digest = if !skin["fontResource"].is_null() {
        let path = skin["fontResource"]
            .as_str()
            .context("皮肤字体文件名无效")?;
        ensure!(
            path.ends_with(".woff2") && nonempty(&skin["style"]["font"], 100),
            "包内字体需为 WOFF2，并指定字体名称"
        );
        let font = contents(&mut zip, path, MAX_FONT)?;
        ensure!(
            font.len() >= 48
                && &font[..4] == b"wOF2"
                && u32::from_be_bytes(font[8..12].try_into().unwrap()) as usize == font.len()
                && u16::from_be_bytes(font[12..14].try_into().unwrap()) > 0,
            "皮肤字体 WOFF2 无效"
        );
        Some(format!("{:x}", Sha256::digest(font)))
    } else {
        None
    };
    if !skin["fontFile"].is_null() {
        ensure!(
            nonempty(&skin["fontFile"], 1024)
                && skin["fontFile"].as_str().unwrap().len() <= 1024
                && safe_link(&skin["fontFile"])
                && nonempty(&skin["style"]["font"], 100),
            "皮肤字体需指定字体名称和 HTTPS 文件链接"
        );
    }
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
    skin["cover"] = json!(cover);
    Ok(SkinPackage {
        manifest: skin,
        background,
        font_digest,
    })
}

fn skin_image(
    zip: &mut ZipArchive<File>,
    name: &str,
    limit: u64,
    max_height: u32,
) -> Result<String> {
    let image = contents(zip, name, limit)?;
    let check_dimensions = |width, height| {
        ensure!(
            height > 0 && width > height && width <= 2048 && height <= max_height,
            "皮肤资源需为横向矩形，且不超过 2048 × {max_height}"
        );
        Ok(())
    };
    let mime = if name.ends_with(".png") {
        let (width, height) = png_dimensions(&image).context("PNG 文件无效")?;
        check_dimensions(width, height)?;
        let mut reader = png::Decoder::new(Cursor::new(&image)).read_info()?;
        let mut pixels = vec![0; reader.output_buffer_size().context("PNG 图像过大")?];
        reader.next_frame(&mut pixels)?;
        reader.finish()?;
        "image/png"
    } else if name.ends_with(".webp") {
        let mut decoder = image_webp::WebPDecoder::new(Cursor::new(&image))?;
        decoder.set_memory_limit(32 * 1024 * 1024);
        ensure!(!decoder.is_animated(), "皮肤图片需为静态 WebP");
        let (width, height) = decoder.dimensions();
        check_dimensions(width, height)?;
        let mut pixels = vec![0; decoder.output_buffer_size().context("WebP 图像过大")?];
        decoder.read_image(&mut pixels)?;
        "image/webp"
    } else {
        anyhow::bail!("皮肤图片格式需为 PNG 或 WebP")
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(image)))
}

fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() <= 33 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    Some((
        u32::from_be_bytes(png[16..20].try_into().ok()?),
        u32::from_be_bytes(png[20..24].try_into().ok()?),
    ))
}

fn valid_style(key: &str, value: &Value) -> bool {
    match key {
        "font" => value.is_null() || nonempty(value, 100),
        "hue" => value.as_u64().is_some_and(|hue| hue <= 255),
        "textColor" | "outlineColor" => color(value),
        "size" => within(value, 12., 150.),
        "hold" => within(value, 0.5, 30.),
        "outline" => within(value, 0., 24.),
        "shadow" => within(value, 0., 100.),
        "blur" => within(value, 0., 16.),
        "distance" => within(value, 0., 32.),
        "letterSpacing" => within(value, 0.8, 1.5),
        "lineHeight" => within(value, 0.8, 2.0),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};

    #[test]
    fn imported_skin_serves_its_bundled_font_and_clears_on_switch() -> Result<()> {
        let root = std::env::temp_dir().join(format!("nowsub-skin-{}", std::process::id()));
        fs::create_dir(&root)?;
        let source = root.join("sample.skin.nowsub");
        let assets = [
            (
                "manifest.json",
                include_bytes!("../../../skins/strawberry-milk/manifest.json").as_slice(),
            ),
            (
                "cover.webp",
                include_bytes!("../../../skins/strawberry-milk/cover.webp").as_slice(),
            ),
            (
                "dialogue.webp",
                include_bytes!("../../../skins/strawberry-milk/dialogue.webp").as_slice(),
            ),
            (
                "KNMaiyuan-Regular.woff2",
                include_bytes!("../../../skins/strawberry-milk/KNMaiyuan-Regular.woff2").as_slice(),
            ),
        ];
        let mut archive = ZipWriter::new(File::create(&source)?);
        for (name, bytes) in assets {
            archive.start_file(name, SimpleFileOptions::default())?;
            archive.write_all(bytes)?;
        }
        archive.start_file("legacy.png", SimpleFileOptions::default())?;
        archive.write_all(include_bytes!(
            "../../../skins/strawberry-milk/dialogue.png"
        ))?;
        archive.finish()?;
        let mut validation = ZipArchive::new(File::open(&source)?)?;
        assert!(
            skin_image(&mut validation, "legacy.png", MAX_BACKGROUND, 512)?
                .starts_with("data:image/png;base64,")
        );
        drop(validation);
        let state = root.join("state");
        let mut library = Library::open(&state);
        library.import(&source)?;
        library.import(&source)?;
        assert!(source.is_file());
        let mut imports = fs::read_dir(state.join("skins"))?.collect::<io::Result<Vec<_>>>()?;
        assert_eq!(imports.len(), 2);
        let id = "nowsub.strawberry-milk";
        library.remember_default_style(&json!({"size":47,"shadow":40}))?;
        library.select(id)?;
        let en = UiLocale::resolve("en");
        let snapshot = library.snapshot(&en);
        let skin = snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skin| skin["id"] == id)
            .unwrap();
        assert_eq!(skin["name"], "草莓奶油");
        assert_eq!(skin["displayName"], "Strawberry Cream");
        assert!(library.choices(&en).any(|choice| choice == (id, "Strawberry Cream", true)));

        library.update_style(&json!({"size":63,"letterSpacing":1.13,"lineHeight":1.36}))?;
        let style = library.style();
        assert_eq!(style["size"], 63);
        assert!(style["backgroundImage"]
            .as_str()
            .unwrap()
            .starts_with("data:image/webp;base64,"));
        assert!(style["fontFile"]
            .as_str()
            .unwrap()
            .starts_with("https://cdn.jsdelivr.net/"));
        let font_url = library.desktop_font(&style).unwrap();
        let route = font_url.strip_prefix("https://app.nowsub.invalid").unwrap();
        assert_eq!(library.font_bytes(route), Some(assets[3].1));
        library.select("default")?;
        let common = library.style();
        assert_eq!(common["size"], 63);
        assert_eq!(common["letterSpacing"], 1.13);
        assert_eq!(common["lineHeight"], 1.36);
        assert_eq!(library.style()["backgroundImage"], Value::Null);
        assert_eq!(library.style()["fontFile"], Value::Null);
        assert!(library.desktop_font(&style).is_none());
        assert!(library.font_bytes(route).is_none());
        library.select(id)?;
        assert_eq!(Library::open(&state).style()["size"], 63);
        library.update_style(&json!({"font":"Arial","outline":12,"hue":32}))?;
        assert_eq!(library.style()["hue"], 32);
        library.select("default")?;
        assert!(!library.reset_style(Some(id))?);
        assert_eq!(library.style()["shadow"], 40);
        library.select(id)?;
        assert!(library.reset_style(None)?);
        let reset = library.style();
        assert_eq!(reset["font"], "KN Maiyuan");
        assert_eq!(reset["outline"], 0);
        assert_eq!(reset["hue"], 246);
        assert_eq!(reset["size"], 63);
        assert_eq!(reset["letterSpacing"], 1.13);
        assert_eq!(reset["lineHeight"], 1.36);
        for file in imports.drain(..) {
            fs::remove_file(file.path())?;
        }
        fs::remove_dir(state.join("skins"))?;
        fs::remove_file(state.join("skin-settings.json"))?;
        fs::remove_dir(state)?;
        fs::remove_file(source)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
