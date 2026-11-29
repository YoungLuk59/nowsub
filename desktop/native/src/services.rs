use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File},
    io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use crate::{download, models};

const CREATE_NO_WINDOW: u32 = 0x08000000;
pub type Reporter = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct Paths {
    pub runtime: PathBuf,
    pub state: PathBuf,
}

impl Paths {
    pub fn models(&self) -> PathBuf {
        self.state.join("models")
    }
}

pub struct Services {
    paths: Paths,
    port: u16,
    pcm: Option<String>,
    report: Reporter,
    closing: AtomicBool,
    core: Mutex<Option<Child>>,
    core_starting: AtomicBool,
    restart_pending: AtomicBool,
    engines: [Mutex<Option<Child>>; 3],
}

#[derive(Clone, Copy)]
struct Provider {
    direction: &'static str,
    key: &'static str,
    port: u16,
}

const PROVIDERS: [Provider; 3] = [
    Provider {
        direction: "zh-ja",
        key: "ZH_JA",
        port: 8090,
    },
    Provider {
        direction: "ja-zh",
        key: "JA_ZH",
        port: 8091,
    },
    Provider {
        direction: "yue-zh",
        key: "YUE_ZH",
        port: 8085,
    },
];

impl Provider {
    fn supplied(self) -> Option<PathBuf> {
        if self.direction == "yue-zh" {
            return None;
        }
        std::env::var(format!("NOWSUB_{}_HOME", self.key))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }
    fn models(self, paths: &Paths, home: Option<&Path>) -> PathBuf {
        home.map_or_else(
            || paths.models().join("translation").join(self.direction),
            |p| p.join("onnx-int8"),
        )
    }
}

impl Services {
    pub fn new(paths: Paths, port: u16, pcm: Option<String>, report: Reporter) -> Arc<Self> {
        Arc::new(Self {
            paths,
            port,
            pcm,
            report,
            closing: AtomicBool::new(false),
            core: Mutex::new(None),
            core_starting: AtomicBool::new(false),
            restart_pending: AtomicBool::new(false),
            engines: std::array::from_fn(|_| Mutex::new(None)),
        })
    }
    pub fn start_core(self: &Arc<Self>, restart: bool) {
        if restart {
            self.restart_pending.store(true, Ordering::Release);
        }
        if self.core_starting.swap(true, Ordering::AcqRel) {
            return;
        }
        let service = Arc::clone(self);
        thread::spawn(move || loop {
            let restart = service.restart_pending.swap(false, Ordering::AcqRel);
            let result = service.launch_core(restart);
            service.core_starting.store(false, Ordering::Release);
            if let Err(error) = result {
                if !service.closing.load(Ordering::Relaxed) {
                    (service.report)(error.to_string());
                }
            }
            if service.closing.load(Ordering::Relaxed)
                || !service.restart_pending.load(Ordering::Acquire)
                || service.core_starting.swap(true, Ordering::AcqRel)
            {
                break;
            }
        });
    }
    fn launch_core(&self, restart: bool) -> Result<()> {
        if restart {
            (self.report)("正在重启服务…".into());
            stop(&mut self.core.lock().unwrap());
        }
        let program = self.paths.runtime.join("nowsub-core.exe");
        ensure!(
            program.is_file(),
            "找不到 nowsub-core.exe，请从完整的 NowSub 运行目录启动。"
        );
        let root = self.paths.models();
        let models = models::recognition();
        if !download::present(&root, &models) {
            (self.report)("正在准备识别模型…".into());
            download::run(
                &root,
                &models,
                &|_| (self.report)("正在下载识别模型…".into()),
                &self.closing,
            )?;
        }
        let mut core = self.core.lock().unwrap();
        if self.closing.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut command = hidden(&program);
        command
            .args([
                "--live-language",
                "--num-threads",
                "1",
                "--port",
                &self.port.to_string(),
            ])
            .arg("--model")
            .arg(root.join("sense-voice/model.int8.onnx"))
            .arg("--tokens")
            .arg(root.join("sense-voice/tokens.txt"))
            .arg("--vad-model")
            .arg(root.join("silero_vad.onnx"))
            .env("NOWSUB_STATE_DIR", &self.paths.state);
        if let Some(pcm) = &self.pcm {
            command.args(["--pcm-shared", pcm]);
        }
        *core = Some(command.spawn().context("无法启动 NowSub 识别服务")?);
        Ok(())
    }
    pub fn warm_japanese(&self, cancel: &AtomicBool) -> Result<()> {
        for (index, provider) in PROVIDERS[..2].iter().enumerate() {
            let _gate = self.engines[index].lock().unwrap();
            self.prepare_models(*provider, cancel)?;
        }
        Ok(())
    }
    fn prepare_models(&self, provider: Provider, cancel: &AtomicBool) -> Result<PathBuf> {
        let supplied = provider.supplied();
        let directory = provider.models(&self.paths, supplied.as_deref());
        let assets =
            models::translation(provider.direction, &self.paths.runtime, &self.paths.state);
        download::run(
            &directory,
            &assets,
            &|msg| {
                if msg.contains('块') {
                    (self.report)("正在下载翻译模型…".into());
                }
            },
            cancel,
        )?;
        Ok(directory)
    }
    pub fn prepare(&self, index: usize, cancel: &AtomicBool) -> Result<()> {
        let mut current = self.engines[index].lock().unwrap();
        let provider = PROVIDERS[index];
        let port = std::env::var(format!("NOWSUB_{}_PORT", provider.key))
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port > 0)
            .unwrap_or(provider.port);
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(Duration::from_secs(1))
            .build();
        let health = || {
            agent
                .get(&format!("http://127.0.0.1:{port}/health"))
                .call()
                .is_ok()
        };
        if health() {
            return Ok(());
        }
        let dir = self.prepare_models(provider, cancel)?;
        let yue = provider.direction == "yue-zh";
        let executable = if yue {
            self.cantonese_engine(cancel)?
        } else {
            provider
                .supplied()
                .unwrap_or_else(|| {
                    self.paths
                        .runtime
                        .join("components/translation")
                        .join(provider.direction)
                })
                .join(format!("{}-onnx.exe", provider.direction))
        };
        ensure!(executable.is_file(), "缺少 {} 翻译程序", provider.direction);
        if health() {
            return Ok(());
        }
        if self.closing.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut command = hidden(&executable);
        if yue {
            command.arg("--model").arg(dir.join(models::HY_FILE)).args([
                "--alias",
                "local-small-chat",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--device",
                "none",
                "--n-gpu-layers",
                "0",
                "--threads",
                "2",
                "--threads-batch",
                "2",
                "--ctx-size",
                "2048",
                "--parallel",
                "1",
                "--jinja",
                "--no-webui",
            ]);
        } else {
            command.arg("--model-dir").arg(&dir).args([
                "--port",
                &port.to_string(),
                "--threads",
                "1",
            ]);
        }
        stop(&mut current);
        let mut child = command
            .spawn()
            .with_context(|| format!("启动 {} 翻译服务", provider.direction))?;
        for _ in 0..60 {
            if child.try_wait()?.is_some()
                || self.closing.load(Ordering::Relaxed)
                || cancel.load(Ordering::Relaxed)
            {
                break;
            }
            if health() {
                *current = Some(child);
                return Ok(());
            }
            thread::sleep(Duration::from_millis(250));
        }
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("{} 翻译服务未能启动", provider.direction)
    }
    fn cantonese_engine(&self, cancel: &AtomicBool) -> Result<PathBuf> {
        let parent = self.paths.state.join("components/translation/yue-zh");
        let home = parent.join(models::LLAMA_VERSION);
        let server = home.join("llama-server.exe");
        if server.is_file() {
            return Ok(server);
        }
        (self.report)("正在准备粤语翻译引擎…".into());
        download::run(
            &parent,
            &[models::cantonese_engine()],
            &*self.report,
            cancel,
        )?;
        let staging = parent.join(format!("{}.{}", models::LLAMA_VERSION, std::process::id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            let mut zip = zip::ZipArchive::new(File::open(parent.join(models::LLAMA_ARCHIVE))?)?;
            for i in 0..zip.len() {
                ensure!(!cancel.load(Ordering::Relaxed), "模型下载已取消");
                let mut file = zip.by_index(i)?;
                let Some(path) = file.enclosed_name() else {
                    continue;
                };
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let keep = name.starts_with("LICENSE")
                    || (name.starts_with("ggml-cpu-") && name.ends_with(".dll"))
                    || matches!(
                        name,
                        "llama-server.exe"
                            | "llama-server-impl.dll"
                            | "ggml.dll"
                            | "ggml-base.dll"
                            | "libomp.dll"
                            | "llama.dll"
                            | "llama-common.dll"
                            | "mtmd.dll"
                    );
                if keep && file.is_file() {
                    io::copy(&mut file, &mut File::create_new(staging.join(name))?)?;
                }
            }
            ensure!(
                staging.join("llama-server.exe").is_file(),
                "粤语翻译引擎文件缺失"
            );
            if let Err(error) = fs::rename(&staging, &home) {
                if !server.is_file() {
                    return Err(error.into());
                }
            }
            Ok(server)
        })();
        if staging.is_dir() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::Relaxed);
        stop(&mut self.core.lock().unwrap());
        for slot in &self.engines {
            if let Ok(mut child) = slot.try_lock() {
                stop(&mut child);
            }
        }
    }
}

pub fn ensure_module(paths: &Paths) -> Result<()> {
    let target = paths.state.join("modules/local.tr.nowsub");
    if target.is_file() {
        return Ok(());
    }
    let source = paths.runtime.join("components/translation/local.tr.nowsub");
    ensure!(source.is_file(), "缺少本地翻译组件");
    fs::create_dir_all(target.parent().unwrap())?;
    let stage = target.with_extension(format!("stage-{}", std::process::id()));
    let mut input = File::open(source)?;
    let mut output = File::create_new(&stage)?;
    let result = io::copy(&mut input, &mut output);
    drop(output);
    let result = result.and_then(|_| fs::rename(&stage, &target));
    if stage.is_file() {
        let _ = fs::remove_file(stage);
    }
    if !target.is_file() {
        result?;
    }
    Ok(())
}

fn hidden(program: &Path) -> Command {
    let mut result = Command::new(program);
    if let Some(home) = program.parent() {
        result.current_dir(home);
    }
    result.creation_flags(CREATE_NO_WINDOW);
    result
}

fn stop(child: &mut Option<Child>) {
    if let Some(mut child) = child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}
