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

const LANGUAGES: &[&str] = &["auto", "zh", "ja", "yue", "en", "ko"];
const STYLE_KEYS: &[&str] = &[
    "font",
    "size",
    "hold",
    "outline",
    "shadow",
    "blur",
    "distance",
    "letterSpacing",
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
    ) -> i32;
    fn ns_post(mode: i32, json: *const c_char, event: bool);
    fn ns_ready(mode: i32);
    fn ns_window(mode: i32, command: i32, text: *const c_char);
    fn ns_caption_options(frame: bool, taskbar: bool, locked: bool, through: bool, topmost: bool);
    fn ns_wake();
    fn ns_fonts() -> *const c_char;
    fn ns_error(message: *const c_char);
    fn ns_import_running(path: *const c_char) -> i32;
}

enum Notice {
    Frame(Value),
    Service(String),
    Download(usize, Arc<AtomicBool>, Result<()>),
}

struct App {
    paths: Paths,
    endpoint: Url,
    demo: bool,
    host_input: bool,
    local: bool,
    connection: mpsc::Sender<Value>,
    stop: Arc<AtomicBool>,
    notices: mpsc::Sender<Notice>,
    pending: mpsc::Receiver<Notice>,
    service: Arc<Services>,
    translation: Option<Arc<AtomicBool>>,
    translation_direction: &'static str,
    engines: [bool; 3],
    language: String,
    recognized: Option<String>,
    window: Value,
    demo_style: serde_json::Map<String, Value>,
    snapshot: HashMap<String, Value>,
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
    fn status(&mut self, text: &str) {
        self.publish(json!({"type":"feedback","data":text}));
    }
    fn apply_window(&self) {
        let setting = |key, default| self.window[key].as_bool().unwrap_or(default);
        unsafe {
            ns_caption_options(
                setting("frame", false),
                setting("taskbar", true),
                setting("locked", false),
                setting("clickThrough", false),
                setting("topmost", true),
            )
        };
    }
    fn command(&self, value: Value) {
        let _ = self.connection.send(value);
    }
    fn publish_skins(&mut self, apply: bool) {
        self.publish(json!({"type":"skins","data":self.skins.snapshot()}));
        if apply {
            let style = self.skins.style();
            if self.demo {
                self.demo_style = style.as_object().cloned().unwrap_or_default();
            }
            self.command(json!({"type":"set_style","data":style}));
            self.publish(json!({"type":"style","data":style}));
        }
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
    fn set_translation(&mut self, value: bool, direction: &'static str) -> Result<()> {
        if !value {
            if let Some(previous) = self.translation.take() {
                previous.store(true, Ordering::Relaxed);
            }
            self.command(json!({"type":"set_translation","enabled":false}));
        } else if self.translation.is_none() || self.translation_direction != direction {
            ensure!(
                !self.demo && loopback(&self.endpoint),
                "当前连接不支持本机翻译。"
            );
            services::ensure_module(&self.paths)?;
            if let Some(previous) = self.translation.replace(Arc::new(AtomicBool::new(false))) {
                previous.store(true, Ordering::Relaxed);
            }
            self.translation_direction = direction;
            self.engines = [false; 3];
            self.command(json!({"type":"set_translation","enabled":true,"direction":direction}));
            self.prepare(match direction {
                "zh-ja" => 0,
                "ja-zh" => 1,
                "yue-zh" => 2,
                _ => 3,
            });
            if let Some(index) = route(self.recognized.as_deref(), self.translation_direction) {
                self.prepare(index);
            }
        }
        Ok(())
    }
    fn prepare(&mut self, index: usize) {
        let Some(cancel) = self.translation.clone() else {
            return;
        };
        if index < 3 {
            if self.engines[index] {
                return;
            }
            self.engines[index] = true;
        }
        self.status("正在准备翻译模型…");
        let service = self.service.clone();
        let sender = self.notices.clone();
        thread::spawn(move || {
            let result = if index == 3 {
                service.warm_japanese(&cancel)
            } else {
                service.prepare(index, &cancel)
            };
            send_notice(&sender, Notice::Download(index, cancel, result));
        });
    }
    fn receive(&mut self, event: Notice) {
        match event {
            Notice::Service(text) => self.status(&text),
            Notice::Download(index, ticket, result) => {
                if !self
                    .translation
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &ticket))
                {
                    return;
                }
                match result {
                    Ok(()) => self.status(if index == 3 {
                        "中日翻译模型已就绪"
                    } else {
                        "翻译已就绪"
                    }),
                    Err(e) => {
                        if index < 3 {
                            self.engines[index] = false;
                        }
                        self.status(&e.to_string());
                    }
                }
            }
            Notice::Frame(message) => match message["type"].as_str() {
                Some("caption")
                    if message["channel"]
                        .as_str()
                        .is_none_or(|channel| channel == "speech") =>
                {
                    self.recognized = message["data"]["lang"].as_str().map(str::to_owned);
                    if let Some(index) =
                        route(self.recognized.as_deref(), self.translation_direction)
                    {
                        self.prepare(index);
                    }
                    self.publish(message);
                }
                Some("translation") => {
                    if let Some(error) = message["error"].as_str() {
                        let _ = self.set_translation(false, "auto");
                        self.status(error);
                    }
                    self.publish(message);
                }
                Some("style" | "language" | "inputs") => self.publish(message),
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
                        "status",
                        "window",
                        "style",
                        "language",
                        "inputs",
                        "translation",
                        "caption",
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
                if self.demo {
                    self.demo_style.extend(object.clone());
                    if object.contains_key("font") {
                        self.demo_style.insert("fontFile".into(), Value::Null);
                    }
                    self.publish(json!({"type":"style","data":self.demo_style}));
                } else {
                    self.command(json!({"type":"set_style","data":argument}));
                }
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
                self.set_translation(argument.as_bool().context("无效的翻译状态。")?, "auto")?
            }
            "selectTranslation" => match argument.as_str() {
                Some("off") => self.set_translation(false, "auto")?,
                Some("yue-zh") => self.set_translation(true, "yue-zh")?,
                Some("zh-ja") => self.set_translation(true, "zh-ja")?,
                Some("ja-zh") => self.set_translation(true, "ja-zh")?,
                _ => return Err(anyhow!("无效的翻译方向。")),
            },
            "getSkinState" => return Ok(self.skins.snapshot()),
            "importSkin" => action(mode, 5, ""),
            "selectSkin" => {
                self.skins
                    .select(argument.as_str().context("无效的皮肤")?)?;
                self.publish_skins(true);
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
                        "frame" | "taskbar" | "locked" | "clickThrough" | "topmost" => {
                            value.is_boolean()
                        }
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

fn route(language: Option<&str>, direction: &str) -> Option<usize> {
    match (direction, language?.split('-').next()?) {
        ("auto" | "zh-ja", "zh") => Some(0),
        ("auto" | "ja-zh", "ja") => Some(1),
        ("auto" | "yue-zh", "yue") => Some(2),
        _ => None,
    }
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
    window["topmost"] = json!(window["topmost"].as_bool().unwrap_or(true));
    let mut skins = skin::Library::open(&paths.state);
    if let Some(source) = &imported_skin {
        skins.import(source)?;
    }
    let mut app = App {
        paths,
        endpoint,
        demo,
        host_input,
        local,
        connection: commands,
        notices: sender,
        pending,
        stop,
        service,
        translation: None,
        translation_direction: "auto",
        engines: [false; 3],
        language: "auto".into(),
        recognized: None,
        window,
        demo_style: Default::default(),
        snapshot: Default::default(),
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
            app.service.start_core(false);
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
        )
    };
    app.stop.store(true, Ordering::Relaxed);
    if let Some(cancel) = app.translation.take() {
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
        Err(error) => json!({"kind":"reply","id":id,"error":error.to_string()}),
    };
    post(mode, result, false);
}

#[no_mangle]
unsafe extern "C" fn ns_drain(app: *mut c_void) {
    let app = &mut *app.cast::<App>();
    app.apply_window();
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
    let selected_direction = if app.translation.is_some() {
        app.translation_direction
    } else {
        "off"
    };
    let translation_available = !app.demo && loopback(&app.endpoint);
    for (direction, label) in [
        ("off", "仅字幕"),
        ("yue-zh", "粤语 → 中文"),
        ("zh-ja", "中文 → 日语"),
        ("ja-zh", "日语 → 中文"),
    ] {
        add(
            5,
            label,
            "selectTranslation",
            json!(direction),
            direction == selected_direction,
            direction == "off" || translation_available,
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
                action(1, 1, "");
            }
        }
    }
}

#[no_mangle]
unsafe extern "C" fn ns_restart(app: *mut c_void) {
    let app = &mut *app.cast::<App>();
    if app.local {
        app.status("正在重启服务…");
        app.service.start_core(true);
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
