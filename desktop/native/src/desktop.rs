use anyhow::{anyhow, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env,
    ffi::{c_char, c_void, CStr, CString},
    fs,
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use url::Url;

use crate::{
    connection, download, models,
    services::{self, Paths, Services},
    skin,
};

const TRANSLATION_MODES: [&str; 3] = ["zh-ja", "ja-zh", "yue-zh"];
const LANGUAGES: &[&str] = &["auto", "zh", "ja", "yue", "en", "ko"];
const STYLE_KEYS: &[&str] = &[
    "font",
    "hue",
    "size",
    "hold",
    "outline",
    "shadow",
    "blur",
    "distance",
    "letterSpacing",
    "lineHeight",
    "textColor",
    "outlineColor",
];
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE: &str = "https://nowsub.magiconch.com/";

extern "C" {
    fn ns_run(
        app: *mut c_void,
        runtime: *const c_char,
        state: *const c_char,
        standalone: bool,
        owns: bool,
        show_settings: bool,
    ) -> i32;
    fn ns_post(mode: i32, json: *const c_char, event: bool);
    fn ns_ready(mode: i32);
    fn ns_toast(text: *const c_char) -> bool;
    fn ns_window(mode: i32, command: i32, text: *const c_char);
    fn ns_caption_options(
        visible: bool,
        frame: bool,
        taskbar: bool,
        locked: bool,
        through: bool,
        topmost: bool,
        opacity: u32,
    );
    fn ns_wake();
    fn ns_fonts() -> *const c_char;
    fn ns_error(message: *const c_char);
    fn ns_import_running(path: *const c_char) -> i32;
}

enum Notice {
    Frame(Value),
    Service(String),
    CoreStarted(u64, Result<()>),
    TranslationProgress(usize, u8),
    TranslationManaged(usize, bool, Result<()>),
    Download(usize, Arc<AtomicBool>, Result<()>),
}

struct App {
    paths: Paths,
    endpoint: Url,
    demo: bool,
    host_input: bool,
    local: bool,
    core_start: u64,
    connection: mpsc::Sender<Value>,
    stop: Arc<AtomicBool>,
    notices: mpsc::Sender<Notice>,
    pending: mpsc::Receiver<Notice>,
    service: Arc<Services>,
    translation_directions: Vec<&'static str>,
    translation_tasks: [Option<Arc<AtomicBool>>; 3],
    translation_installed: [bool; 3],
    translation_busy: [Option<bool>; 3],
    translation_progress: [u8; 3],
    language: String,
    window: Value,
    snapshot: HashMap<String, Value>,
    startup_status: Option<String>,
    skins: skin::Library,
}

fn send_notice(out: &mpsc::Sender<Notice>, event: Notice) {
    if out.send(event).is_ok() {
        unsafe { ns_wake() };
    }
}

impl App {
    fn publish(&mut self, mut message: Value) {
        if message["type"] == "style" {
            if let Some(url) = self.skins.desktop_font(&message["data"]) {
                message["data"]["fontFile"] = json!(url);
            }
        }
        if let Some(key) = message["type"].as_str() {
            self.snapshot.insert(key.to_owned(), message.clone());
        }
        post(-1, json!({"kind":"event","data":message}), true);
    }
    fn start_core(&mut self, restart: bool) {
        self.core_start += 1;
        self.publish(json!({"type":"modelLoading","data":true}));
        let start = self.core_start;
        let sender = self.notices.clone();
        self.service.start_core(restart, move |result| {
            send_notice(&sender, Notice::CoreStarted(start, result));
        });
    }
    fn status(&mut self, text: &str) {
        if let Ok(text_c) = CString::new(text) {
            if !unsafe { ns_toast(text_c.as_ptr()) } {
                self.startup_status = Some(text.to_owned());
            }
        }
    }
    fn apply_window(&self) {
        let setting = |key, default| self.window[key].as_bool().unwrap_or(default);
        unsafe {
            ns_caption_options(
                setting("visible", true),
                setting("frame", false),
                setting("taskbar", true),
                setting("locked", false),
                setting("clickThrough", false),
                setting("topmost", true),
                self.window["opacity"].as_u64().unwrap_or(100).clamp(1, 100) as u32,
            )
        };
    }
    fn command(&self, value: Value) {
        let _ = self.connection.send(value);
    }
    fn publish_skins(&mut self, apply: bool) {
        self.publish(json!({"type":"skins","data":self.skins.snapshot()}));
        if apply {
            self.publish_skin_style();
        }
    }
    fn publish_skin_style(&mut self) {
        let style = self.skins.style();
        self.command(json!({"type":"set_style","data":style}));
        self.publish(json!({"type":"style","data":style}));
    }
    fn remember_default_skin_style(&mut self) -> Result<()> {
        if let Some(current) = self.snapshot.get("style") {
            self.skins.remember_default_style(&current["data"])?;
        }
        Ok(())
    }
    fn caption_demo(&mut self) {
        let text = match self.language.as_str() {
            "en" => "NowSub · Live captions",
            "ja" => "ただいま、字幕を表示しています。",
            "ko" => "지금 실시간 자막을 표시하고 있습니다.",
            "yue" => "聲音到咗，字幕就嚟。",
            _ => "声音所至，字幕即现。",
        };
        self.publish(json!({"type":"caption","channel":"speech","data":{"text":text,"lang":self.language,"final":true,"demo":true}}));
    }
    fn translation_available(&self) -> bool {
        !self.demo && loopback(&self.endpoint)
    }
    fn publish_translation_modules(&mut self) {
        let modules = TRANSLATION_MODES.iter().enumerate().map(|(index, mode)| {
            json!({
                "id": mode, "installed": self.translation_installed[index],
                "enabled": self.translation_directions.contains(mode),
                "available": self.translation_available(),
                "external": self.service.external_translation(index),
                "operation": self.translation_busy[index].map(|install| if install { "install" } else { "uninstall" }),
                "progress": self.translation_progress[index],
            })
        }).collect::<Vec<_>>();
        self.publish(json!({"type":"translationModules","data":modules}));
    }
    fn manage_translation(&mut self, index: usize, install: bool) -> Result<()> {
        ensure!(
            self.translation_available(),
            "当前连接不支持管理本机翻译模块。"
        );
        ensure!(
            !self.service.external_translation(index),
            "外部翻译模块由其原目录管理。"
        );
        if self.translation_busy[index].is_some() || self.translation_installed[index] == install {
            return Ok(());
        }
        if !install {
            let mut remaining = self.translation_directions.clone();
            remaining.retain(|mode| *mode != TRANSLATION_MODES[index]);
            self.set_translation(remaining)?;
        }
        self.translation_busy[index] = Some(install);
        self.translation_progress[index] = 0;
        self.publish_translation_modules();
        let service = self.service.clone();
        let sender = self.notices.clone();
        thread::spawn(move || {
            let progress =
                |percent| send_notice(&sender, Notice::TranslationProgress(index, percent));
            let result = service.manage_translation(index, install, progress);
            send_notice(
                &sender,
                Notice::TranslationManaged(index, service.translation_installed(index), result),
            );
        });
        Ok(())
    }
    fn set_translation(&mut self, directions: Vec<&'static str>) -> Result<()> {
        if self.translation_directions == directions {
            return Ok(());
        }
        if !directions.is_empty() {
            ensure!(
                !self.demo && loopback(&self.endpoint),
                "当前连接不支持本机翻译。"
            );
            ensure!(
                directions.iter().all(|mode| {
                    TRANSLATION_MODES
                        .iter()
                        .position(|candidate| candidate == mode)
                        .is_some_and(|index| {
                            self.translation_installed[index]
                                && self.translation_busy[index].is_none()
                        })
                }),
                "请先安装所选翻译模块。"
            );
            services::ensure_module(&self.paths)?;
        }
        for (index, task) in self.translation_tasks.iter_mut().enumerate() {
            if !directions.contains(&TRANSLATION_MODES[index]) {
                if let Some(cancel) = task.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        }
        self.translation_directions = directions;
        let message = match self.translation_directions.as_slice() {
            [] => json!({"type":"set_translation","enabled":false}),
            [direction] => json!({"type":"set_translation","enabled":true,"direction":direction}),
            directions => json!({"type":"set_translation","enabled":true,"directions":directions}),
        };
        self.command(message);
        self.publish_translation_modules();
        for (index, mode) in TRANSLATION_MODES.iter().enumerate() {
            if self.translation_directions.contains(mode) {
                self.prepare(index);
            }
        }
        Ok(())
    }
    fn prepare(&mut self, index: usize) {
        if self.translation_tasks[index].is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.translation_tasks[index] = Some(cancel.clone());
        self.status("正在启动翻译…");
        let service = self.service.clone();
        let sender = self.notices.clone();
        thread::spawn(move || {
            let result = service.prepare(index, &cancel);
            send_notice(&sender, Notice::Download(index, cancel, result));
        });
    }
    fn receive(&mut self, event: Notice) {
        match event {
            Notice::Service(text) => self.status(&text),
            Notice::CoreStarted(start, result) => {
                if start == self.core_start {
                    self.publish(json!({"type":"modelLoading","data":false}));
                    if let Err(error) = result {
                        self.status(&error.to_string());
                    }
                }
            }
            Notice::TranslationProgress(index, percent) => {
                if self.translation_busy[index] == Some(true)
                    && self.translation_progress[index] != percent
                {
                    self.translation_progress[index] = percent;
                    self.publish_translation_modules();
                }
            }
            Notice::TranslationManaged(index, installed, result) => {
                self.translation_installed[index] = installed;
                self.translation_busy[index] = None;
                self.publish_translation_modules();
                if let Err(error) = result {
                    self.status(&error.to_string());
                }
            }
            Notice::Download(index, ticket, result) => {
                if !self.translation_tasks[index]
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &ticket))
                {
                    return;
                }
                match result {
                    Ok(()) => self.status("翻译已就绪"),
                    Err(error) => {
                        let mut remaining = self.translation_directions.clone();
                        remaining.retain(|mode| *mode != TRANSLATION_MODES[index]);
                        let _ = self.set_translation(remaining);
                        self.status(&error.to_string());
                    }
                }
            }
            Notice::Frame(message) => match message["type"].as_str() {
                Some("caption")
                    if message["channel"]
                        .as_str()
                        .is_none_or(|channel| channel == "speech") =>
                {
                    self.publish(message);
                }
                Some("translation") => {
                    if let Some(error) = message["error"].as_str() {
                        let _ = self.set_translation(Vec::new());
                        self.status(error);
                    }
                    self.publish(message);
                }
                Some("inputs") => {
                    if let Some(error) = message["error"].as_str() {
                        self.status(error);
                    }
                    self.publish(message);
                }
                Some("style" | "language") => self.publish(message),
                _ => {}
            },
        }
    }
    fn request(&mut self, mode: i32, method: &str, argument: &Value) -> Result<Value> {
        match method {
            "getState" => {
                unsafe { ns_ready(mode) };
                return Ok(Value::Array(
                    [
                        "desktop",
                        "window",
                        "editing",
                        "style",
                        "language",
                        "inputs",
                        "translation",
                        "translationModules",
                        "caption",
                        "modelLoading",
                        "skins",
                    ]
                    .iter()
                    .filter_map(|key| self.snapshot.get(*key).cloned())
                    .collect(),
                ));
            }
            "getFonts" => {
                let ptr = unsafe { ns_fonts() };
                let names = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                return Ok(json!(names.lines().collect::<Vec<_>>()));
            }
            "setStyle" => {
                let object = argument.as_object().context("无效的字幕样式。")?;
                ensure!(
                    object.keys().all(|key| STYLE_KEYS.contains(&key.as_str())),
                    "无效的字幕样式。"
                );
                self.remember_default_skin_style()?;
                self.skins.update_style(argument)?;
                self.publish_skin_style();
            }
            "setLanguage" => {
                let language = argument
                    .as_str()
                    .filter(|value| LANGUAGES.contains(value))
                    .context("无效的优先语言。")?;
                self.language = language.to_owned();
                if self.demo {
                    self.publish(json!({"type":"language","lang":language}));
                    self.caption_demo();
                } else {
                    self.command(json!({"type":"set_language","lang":language}));
                }
            }
            "getInputs" => {
                if !self.host_input {
                    self.command(json!({"type":"get_inputs"}));
                }
            }
            "setInput" => {
                ensure!(!self.host_input, "无法选择此输入。");
                let input = argument
                    .as_str()
                    .filter(|value| value.len() <= 512)
                    .context("无效的输入设备。")?;
                self.command(json!({"type":"set_input","id":input}));
            }
            "setTranslation" => {
                let enabled = argument.as_bool().context("无效的翻译状态。")?;
                let directions = TRANSLATION_MODES
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, mode)| {
                        (enabled
                            && self.translation_installed[index]
                            && self.translation_busy[index].is_none())
                        .then_some(mode)
                    })
                    .collect();
                self.set_translation(directions)?;
            }
            "installTranslation" | "uninstallTranslation" => {
                let index = TRANSLATION_MODES
                    .iter()
                    .position(|mode| argument == *mode)
                    .context("无效的翻译方向。")?;
                self.manage_translation(index, method == "installTranslation")?;
            }
            "selectTranslation" => {
                let mut directions = Vec::new();
                if argument != "off" {
                    let requested = argument
                        .as_array()
                        .cloned()
                        .unwrap_or_else(|| vec![argument.clone()]);
                    ensure!(
                        requested.iter().all(|item| item
                            .as_str()
                            .is_some_and(|mode| TRANSLATION_MODES.contains(&mode))),
                        "无效的翻译方向。"
                    );
                    directions.extend(
                        TRANSLATION_MODES
                            .into_iter()
                            .filter(|mode| requested.iter().any(|item| item == *mode)),
                    );
                }
                self.set_translation(directions)?;
            }
            "getSkinState" => return Ok(self.skins.snapshot()),
            "resetSkinStyle" => {
                let id = match argument {
                    Value::Null => None,
                    Value::String(id) => Some(id.as_str()),
                    _ => return Err(anyhow!("无效的皮肤")),
                };
                let active = self.skins.reset_style(id)?;
                self.publish_skins(active);
            }
            "importSkin" => action(mode, 5, ""),
            "selectSkin" => {
                self.remember_default_skin_style()?;
                self.skins
                    .select(argument.as_str().context("无效的皮肤")?)?;
                self.publish_skins(true);
                action(0, 6, "");
            }
            "uninstallSkin" => {
                let id = argument.as_str().context("无效的皮肤")?;
                let result = self.skins.uninstall(id);
                self.publish_skins(false);
                result?;
                self.status("已卸载字幕皮肤");
            }
            "setSkinValues" => {
                self.skins.update(argument)?;
                self.publish_skins(true);
            }
            "openSkinLink" => {
                let url = self
                    .skins
                    .link(argument.as_str().unwrap_or(""))
                    .context("皮肤链接不可用")?;
                action(mode, 3, url);
            }
            "setWindow" => {
                let changes = argument.as_object().context("无效的窗体设置。")?;
                let mut next = self.window.clone();
                for (key, value) in changes {
                    let valid = match key.as_str() {
                        "visible" | "frame" | "taskbar" | "locked" | "clickThrough" | "topmost" => {
                            value.is_boolean()
                        }
                        "opacity" => value.as_u64().is_some_and(|percent| (1..=100).contains(&percent)),
                        "background" => matches!(
                            value.as_str(),
                            Some("transparent" | "green" | "blue" | "black")
                        ),
                        _ => false,
                    };
                    ensure!(valid, "无效的窗体设置。");
                    next[key] = value.clone();
                }
                save_window(&self.paths.state, &next)?;
                self.window = next;
                self.apply_window();
                self.publish(json!({"type":"window","data":self.window}));
            }
            "copySource" => action(mode, 4, &address(&self.endpoint, false)),
            "openApiDocs" => action(mode, 3, &address(&self.endpoint, true)),
            "hideWindow" => action(mode, 0, ""),
            "showSettings" => action(mode, 1, ""),
            "moveWindow" => action(mode, 2, ""),
            _ => return Err(anyhow!("不支持的窗口命令。")),
        }
        Ok(Value::Null)
    }
}

fn save_window(state: &Path, value: &Value) -> Result<()> {
    let staged = state.join(format!("caption-window-{}.tmp", std::process::id()));
    fs::write(&staged, serde_json::to_vec_pretty(value)?)?;
    fs::rename(staged, state.join("caption-window.json"))?;
    Ok(())
}

fn action(mode: i32, command: i32, text: &str) {
    if let Ok(text) = CString::new(text) {
        unsafe { ns_window(mode, command, text.as_ptr()) };
    }
}

fn post(mode: i32, message: Value, event: bool) {
    if let Ok(text) = CString::new(message.to_string()) {
        unsafe { ns_post(mode, text.as_ptr(), event) };
    }
}

fn public_endpoint(endpoint: &Url) -> Url {
    let mut endpoint = endpoint.clone();
    let _ = endpoint.set_username("");
    let _ = endpoint.set_password(None);
    endpoint.set_query(None);
    endpoint
}

fn address(endpoint: &Url, docs: bool) -> String {
    let mut public = Url::parse(SOURCE).unwrap();
    public.set_path(if docs { "/api.html" } else { "/s/" });
    if !docs && public_endpoint(endpoint).port() == Some(45261) {
        return public.to_string();
    }
    public
        .query_pairs_mut()
        .append_pair("api", public_endpoint(endpoint).as_str())
        .append_pair(
            "port",
            &endpoint.port_or_known_default().unwrap().to_string(),
        );
    public.to_string()
}

fn loopback(endpoint: &Url) -> bool {
    matches!(
        endpoint.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]")
    )
}

fn paths() -> Result<Paths> {
    let exe = env::current_exe()?;
    let runtime = exe.parent().context("无法定位程序目录")?.to_owned();
    let installed = exe
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .eq_ignore_ascii_case("nowsub.exe");
    let state = if installed {
        PathBuf::from(env::var_os("LOCALAPPDATA").context("找不到 Windows 用户状态目录")?)
            .join("NowSub")
    } else {
        runtime.join("nowsub-data")
    };
    Ok(Paths { runtime, state })
}

fn option<'a>(args: &'a [String], name: &str) -> Result<Option<&'a str>> {
    args.iter()
        .position(|arg| arg == name)
        .map(|i| {
            args.get(i + 1)
                .map(String::as_str)
                .filter(|value| !value.starts_with("--"))
                .with_context(|| format!("{name} 缺少参数。"))
        })
        .transpose()
}

fn app_main(args: &[String], paths: Paths) -> Result<i32> {
    fs::create_dir_all(&paths.state)?;
    let requested_skin = option(args, "--import-skin")?.or_else(|| {
        args.first().map(String::as_str).filter(|arg| {
            !arg.starts_with("--") && arg.to_ascii_lowercase().ends_with(".skin.nowsub")
        })
    });
    let imported_skin = if let Some(requested_skin) = requested_skin {
        let file = fs::canonicalize(requested_skin).context("找不到要导入的皮肤文件")?;
        let path = CString::new(file.to_str().context("不支持的皮肤文件路径")?)?;
        match unsafe { ns_import_running(path.as_ptr()) } {
            1 => return Ok(0),
            0 => Some(file),
            _ => return Err(anyhow!("正在运行的 NowSub 未能接收皮肤，请重试。")),
        }
    } else {
        None
    };
    if args.first().is_some_and(|arg| arg == "--check-skin") {
        let input = Path::new(args.get(1).context("缺少 .skin.nowsub 文件")?);
        let log = args.get(2).context("缺少校验报告路径")?;
        return match skin::read(input) {
            Ok(mut manifest) => {
                manifest.as_object_mut().unwrap().remove("cover");
                fs::write(log, serde_json::to_vec_pretty(&manifest)?)?;
                Ok(0)
            }
            Err(error) => {
                fs::write(log, format!("{error:#}"))?;
                Ok(1)
            }
        };
    }
    if args.iter().any(|arg| arg == "--download-models") {
        use std::io::Write;
        let models = option(args, "--models-dir")?
            .map(PathBuf::from)
            .unwrap_or_else(|| paths.models());
        fs::create_dir_all(&models)?;
        let log = option(args, "--download-log")?
            .map(PathBuf::from)
            .unwrap_or_else(|| models.join("model-download.log"));
        let file =
            std::sync::Mutex::new(fs::OpenOptions::new().append(true).create(true).open(log)?);
        let report = |message: String| {
            let _ = writeln!(file.lock().unwrap(), "{message}");
        };
        let result = download::run(
            &models,
            &models::recognition(),
            &report,
            &AtomicBool::new(false),
        );
        if let Err(e) = result {
            report(e.to_string());
            return Ok(1);
        }
        report("本地模型已就绪。".into());
        return Ok(0);
    }
    if matches!(
        args.first().map(String::as_str),
        Some("--self-test" | "--self-test-translation")
    ) {
        let log = PathBuf::from(args.get(1).context("缺少自检日志路径")?);
        let result = if args[0] == "--self-test-translation" {
            services::ensure_module(&paths)
                .and_then(|_| {
                    Services::new(paths, 45261, None, Arc::new(|_| {}))
                        .warm_japanese(&AtomicBool::new(false))
                })
                .map(|_| "中日双向模型下载与校验通过。")
        } else {
            let endpoint = Url::parse("ws://127.0.0.1:45261/v1/captions?secret=local")?;
            ensure!(
                asset("/index.html").is_some() && asset("/../index.html").is_none(),
                "网页资源校验失败"
            );
            ensure!(
                address(&endpoint, false) == "https://nowsub.magiconch.com/s/",
                "默认网页源地址校验失败"
            );
            let custom = Url::parse("ws://127.0.0.1:45678/v1/captions")?;
            ensure!(address(&custom, false) == "https://nowsub.magiconch.com/s/?api=ws%3A%2F%2F127.0.0.1%3A45678%2Fv1%2Fcaptions&port=45678", "自定义网页源地址校验失败");
            Ok("原生桌面资源和官网网页源地址验证通过。")
        };
        return match result {
            Ok(text) => {
                fs::write(log, text)?;
                Ok(0)
            }
            Err(error) => {
                fs::write(log, format!("{error:#}"))?;
                Ok(1)
            }
        };
    }
    let ws = option(args, "--ws")?;
    let port = option(args, "--api-port")?
        .map(|value| value.parse::<u16>())
        .transpose()?
        .unwrap_or(45261);
    ensure!(port != 0, "--api-port 需要有效的端口。");
    let default_endpoint = format!("ws://127.0.0.1:{port}/v1/captions");
    let endpoint =
        Url::parse(ws.unwrap_or(&default_endpoint)).context("请填写有效的 WebSocket 地址。")?;
    ensure!(
        matches!(endpoint.scheme(), "ws" | "wss")
            && endpoint.host().is_some()
            && endpoint.port_or_known_default().is_some()
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.fragment().is_none(),
        "请填写有效的 WebSocket 地址。"
    );
    let demo = args.iter().any(|arg| arg == "--demo");
    let host_input = args.iter().any(|arg| arg == "--host-input");
    let local = !demo && ws.is_none();
    let pcm = option(args, "--pcm-shared")?.map(str::to_owned);
    let standalone = !demo && !host_input;
    let (commands, recv) = mpsc::channel();
    let (sender, pending) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let service = Services::new(paths.clone(), port, pcm, {
        let sender = sender.clone();
        Arc::new(move |text| send_notice(&sender, Notice::Service(text)))
    });
    let mut window = fs::read(paths.state.join("caption-window.json")).ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).filter(Value::is_object)
        .unwrap_or_else(|| json!({"frame":false,"taskbar":true,"locked":false,"clickThrough":false,"background":"transparent"}));
    window["visible"] = json!(window["visible"].as_bool().unwrap_or(true));
    window["topmost"] = json!(window["topmost"].as_bool().unwrap_or(true));
    window["opacity"] = json!(window["opacity"].as_u64().unwrap_or(100).clamp(1, 100));
    let mut skins = skin::Library::open(&paths.state);
    if let Some(source) = &imported_skin {
        skins.import(source)?;
    }
    let translation_installed = std::array::from_fn(|index| service.translation_installed(index));
    let mut app = App {
        paths,
        endpoint,
        demo,
        host_input,
        local,
        core_start: 0,
        connection: commands,
        notices: sender,
        pending,
        stop,
        service,
        translation_directions: Vec::new(),
        translation_tasks: std::array::from_fn(|_| None),
        translation_installed,
        translation_busy: [None; 3],
        translation_progress: [0; 3],
        language: "auto".into(),
        window,
        snapshot: Default::default(),
        startup_status: None,
        skins,
    };
    app.publish(
        json!({"type":"desktop","hostInput":host_input,"demo":demo,"version":VERSION,
        "api":public_endpoint(&app.endpoint).as_str(),"source":address(&app.endpoint,false),
        "thirdParty":include_str!("../../../THIRD-PARTY.md")}),
    );
    app.publish(json!({"type":"window","data":app.window}));
    if imported_skin.is_some() {
        app.status("已导入字幕皮肤");
    }
    let apply_skin = app.skins.restore_style();
    app.publish_skins(apply_skin);
    app.publish(json!({"type":"language","lang":"auto"}));
    app.publish_translation_modules();
    if demo {
        app.caption_demo();
        app.publish(json!({"type":"translation","enabled":false}));
    } else {
        let sender = app.notices.clone();
        connection::start(
            app.endpoint.clone(),
            recv,
            app.stop.clone(),
            move |message| send_notice(&sender, Notice::Frame(message)),
        );
        if local {
            app.start_core(false);
        }
    }
    let runtime = CString::new(app.paths.runtime.to_string_lossy().as_bytes())?;
    let state = CString::new(app.paths.state.to_string_lossy().as_bytes())?;
    let code = unsafe {
        ns_run(
            &mut app as *mut App as *mut c_void,
            runtime.as_ptr(),
            state.as_ptr(),
            standalone,
            local,
            args.iter().any(|arg| arg == "--show-settings"),
        )
    };
    app.stop.store(true, Ordering::Relaxed);
    for cancel in app.translation_tasks.iter().flatten() {
        cancel.store(true, Ordering::Relaxed);
    }
    app.service.shutdown();
    Ok(code)
}

pub fn run() -> i32 {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match paths().and_then(|paths| app_main(&args, paths)) {
        Ok(code) => code,
        Err(error) => {
            if let Ok(message) = CString::new(error.to_string()) {
                unsafe { ns_error(message.as_ptr()) };
            }
            1
        }
    }
}

fn asset(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "/desktop-bridge" => include_bytes!("bridge.js"),
        "/index.html" => include_bytes!("../../../web/s/index.html"),
        "/api.html" => include_bytes!("../../../web/api.html"),
        "/api.mjs" => include_bytes!("../../../web/api.mjs"),
        "/player.mjs" => include_bytes!("../../../web/player.mjs"),
        "/protocol.mjs" => include_bytes!("../../../web/protocol.mjs"),
        "/renderer.mjs" => include_bytes!("../../../web/renderer.mjs"),
        "/loading-shader.mjs" => include_bytes!("../../../web/loading-shader.mjs"),
        "/caption-controls.mjs" => include_bytes!("../../../web/caption-controls.mjs"),
        "/balanced-lines.mjs" => include_bytes!("../../../web/balanced-lines.mjs"),
        "/settings.mjs" => include_bytes!("../../../web/settings.mjs"),
        "/skins.mjs" => include_bytes!("../../../web/skins.mjs"),
        "/style.css" => include_bytes!("../../../web/style.css"),
        "/nowsub-icon.png" => include_bytes!("../../assets/nowsub-16.png"),
        _ => return None,
    })
}

#[no_mangle]
unsafe extern "C" fn ns_asset(app: *mut c_void, path: *const c_char, size: *mut usize) -> *const u8 {
    if let Ok(path) = CStr::from_ptr(path).to_str() {
        let bytes = if path.starts_with("/skin-font/") {
            (&mut *app.cast::<App>()).skins.font_bytes(path)
        } else {
            asset(path)
        };
        if let Some(bytes) = bytes {
            *size = bytes.len();
            return bytes.as_ptr();
        }
    }
    *size = 0;
    ptr::null()
}

#[no_mangle]
unsafe extern "C" fn ns_message(app: *mut c_void, mode: i32, text: *const c_char) {
    let app = &mut *app.cast::<App>();
    let Ok(message) = serde_json::from_slice::<Value>(CStr::from_ptr(text).to_bytes()) else {
        return;
    };
    let Some(id) = message["id"]
        .as_i64()
        .filter(|id| (1..=i64::from(i32::MAX)).contains(id))
    else {
        return;
    };
    let Some(method) = message["method"].as_str() else {
        return;
    };
    let result = match app.request(mode, method, &message["arg"]) {
        Ok(data) => json!({"kind":"reply","id":id,"data":data}),
        Err(error) => {
            let message = error.to_string();
            app.status(&message);
            json!({"kind":"reply","id":id,"error":message})
        }
    };
    post(mode, result, false);
}

#[no_mangle]
unsafe extern "C" fn ns_drain(app: *mut c_void) {
    let app = &mut *app.cast::<App>();
    app.apply_window();
    if let Some(text) = app.startup_status.take() {
        app.status(&text);
    }
    while let Ok(event) = app.pending.try_recv() {
        app.receive(event);
    }
}

#[no_mangle]
unsafe extern "C" fn ns_editing(app: *mut c_void, settings: bool, hover: bool) {
    let app = &mut *app.cast::<App>();
    app.publish(json!({"type":"editing","data":{"settings":settings,"hover":hover}}));
}

#[no_mangle]
unsafe extern "C" fn ns_menu_items(
    app: *mut c_void,
    context: *mut c_void,
    append: extern "C" fn(*mut c_void, i32, *const c_char, *const c_char, bool, bool),
) {
    let app = &*app.cast::<App>();
    let add = |group, label: &str, method, value, selected, enabled| {
        let Ok(label) = CString::new(label) else {
            return;
        };
        let command = CString::new(json!({"method":method,"arg":value}).to_string()).unwrap();
        append(
            context,
            group,
            label.as_ptr(),
            command.as_ptr(),
            selected,
            enabled,
        );
    };
    for (key, label, default) in [
        ("visible", "显示字幕浮窗", true),
        ("topmost", "保持最前", true),
        ("frame", "显示标准窗体", false),
        ("taskbar", "显示任务栏", true),
        ("locked", "锁定位置和尺寸", false),
        ("clickThrough", "穿透点击", false),
    ] {
        let on = app.window[key].as_bool().unwrap_or(default);
        add(1, label, "setWindow", json!({(key):!on}), on, true);
    }
    for (key, label) in [
        ("transparent", "透明"),
        ("green", "绿幕"),
        ("blue", "蓝幕"),
        ("black", "黑底"),
    ] {
        let on = app.window["background"].as_str().unwrap_or("transparent") == key;
        add(2, label, "setWindow", json!({"background":key}), on, true);
    }
    let language = app
        .snapshot
        .get("language")
        .and_then(|value| value["lang"].as_str())
        .unwrap_or(&app.language);
    for (key, label) in LANGUAGES
        .iter()
        .zip(["自动", "中文", "日语", "粤语", "英语", "韩语"])
    {
        add(3, label, "setLanguage", json!(key), *key == language, true);
    }
    for (id, label, selected) in app.skins.choices() {
        add(4, label, "selectSkin", json!(id), selected, true);
    }
    add(4, "导入皮肤…", "importSkin", Value::Null, false, true);
    let translation_available = app.translation_available();
    add(
        5,
        "仅字幕",
        "selectTranslation",
        json!([]),
        app.translation_directions.is_empty(),
        true,
    );
    for (direction, label) in [
        ("yue-zh", "粤语 → 中文"),
        ("zh-ja", "中文 → 日语"),
        ("ja-zh", "日语 → 中文"),
    ] {
        let index = TRANSLATION_MODES
            .iter()
            .position(|mode| *mode == direction)
            .unwrap();
        let mut next = app.translation_directions.clone();
        let selected = next.contains(&direction);
        if selected {
            next.retain(|mode| *mode != direction);
        } else {
            next.push(direction);
        }
        add(
            5,
            label,
            "selectTranslation",
            json!(next),
            selected,
            translation_available
                && app.translation_installed[index]
                && app.translation_busy[index].is_none(),
        );
    }
    add(0, "复制网页源地址", "copySource", Value::Null, false, true);
    add(0, "查看 API 文档", "openApiDocs", Value::Null, false, true);
}

#[no_mangle]
unsafe extern "C" fn ns_menu_command(app: *mut c_void, command: *const c_char) {
    let app = &mut *app.cast::<App>();
    if let Ok(item) = serde_json::from_slice::<Value>(CStr::from_ptr(command).to_bytes()) {
        if let Some(method) = item["method"].as_str() {
            if let Err(error) = app.request(1, method, &item["arg"]) {
                app.status(&error.to_string());
            }
        }
    }
}

#[no_mangle]
unsafe extern "C" fn ns_restart(app: *mut c_void) {
    let app = &mut *app.cast::<App>();
    if app.local {
        app.status("正在重启服务…");
        app.start_core(true);
    }
}

#[no_mangle]
unsafe extern "C" fn ns_import(app: *mut c_void, path: *const c_char, apply: bool) -> bool {
    let app = &mut *app.cast::<App>();
    let path = CStr::from_ptr(path).to_string_lossy();
    let style_before = app.skins.style();
    match app.skins.import(Path::new(path.as_ref())) {
        Ok(id) => {
            let selection = if apply {
                app.request(0, "selectSkin", &json!(id)).map(|_| ())
            } else {
                Ok(())
            };
            if !apply || selection.is_err() {
                app.publish_skins(style_before != app.skins.style());
            }
            match selection {
                Err(error) => app.status(&format!("已导入皮肤，应用失败：{error}")),
                Ok(()) if apply => app.status("已导入并应用字幕皮肤"),
                Ok(()) => app.status("已导入字幕皮肤"),
            }
            true
        }
        Err(error) => {
            app.status(&error.to_string());
            false
        }
    }
}
