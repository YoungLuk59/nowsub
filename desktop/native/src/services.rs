use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use crate::{download, models};

const CREATE_NO_WINDOW: u32 = 0x08000000;
pub type Reporter = Arc<dyn Fn(&'static str) + Send + Sync>;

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
    core_startup: Mutex<CoreStartup>,
    engines: [Mutex<Option<Child>>; PROVIDERS.len()],
}

type CoreResult = Box<dyn FnOnce(Result<()>) + Send>;

#[derive(Default)]
struct CoreStartup {
    pending: Option<(bool, CoreResult)>,
    running: bool,
}

#[derive(Clone, Copy)]
struct Provider {
    direction: &'static str,
    key: &'static str,
    port: u16,
}

const PROVIDERS: [Provider; 5] = [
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
    Provider {
        direction: "zh-en",
        key: "ZH_EN",
        port: 8092,
    },
    Provider {
        direction: "en-zh",
        key: "EN_ZH",
        port: 8093,
    },
];

impl Provider {
    fn bergamot(self) -> bool {
        matches!(self.direction, "zh-en" | "en-zh")
    }

    fn supplied(self) -> Option<PathBuf> {
        if self.direction == "yue-zh" || self.bergamot() {
            return None;
        }
        std::env::var(format!("NOWSUB_{}_HOME", self.key))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }
    fn component(self, paths: &Paths) -> PathBuf {
        paths
            .state
            .join("components/translation")
            .join(self.direction)
    }
    fn executable(self, paths: &Paths) -> PathBuf {
        if self.direction == "yue-zh" {
            return self
                .component(paths)
                .join(models::LLAMA_VERSION)
                .join("llama-server.exe");
        }
        if self.bergamot() {
            return self.bundled_executable(paths);
        }
        let name = format!("{}-onnx.exe", self.direction);
        if let Some(home) = self.supplied() {
            return home.join(name);
        }
        let installed = self.component(paths).join(&name);
        if installed.is_file() {
            return installed;
        }
        self.bundled_executable(paths)
    }
    fn bundled_executable(self, paths: &Paths) -> PathBuf {
        let root = paths.runtime.join("components/translation");
        if self.bergamot() {
            root.join("bergamot/nowsub-translate-bergamot.exe")
        } else {
            root.join(self.direction)
                .join(format!("{}-onnx.exe", self.direction))
        }
    }
    fn engine_present(self, paths: &Paths) -> bool {
        let executable = self.executable(paths);
        executable.is_file()
            && (!self.bergamot() || executable.with_file_name("bergamot.dll").is_file())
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
            core_startup: Mutex::default(),
            engines: std::array::from_fn(|_| Mutex::new(None)),
        })
    }
    pub fn start_core(
        self: &Arc<Self>,
        restart: bool,
        complete: impl FnOnce(Result<()>) + Send + 'static,
    ) {
        let mut startup = self.core_startup.lock().unwrap();
        startup.pending = Some((restart, Box::new(complete)));
        if startup.running {
            return;
        }
        startup.running = true;
        let service = Arc::clone(self);
        thread::spawn(move || loop {
            let (restart, complete) = {
                let mut startup = service.core_startup.lock().unwrap();
                let Some(request) = startup.pending.take() else {
                    startup.running = false;
                    return;
                };
                if service.closing.load(Ordering::Relaxed) {
                    startup.running = false;
                    return;
                }
                request
            };
            match service.launch_core(restart) {
                Ok(Some(output)) => {
                    thread::spawn(move || complete(read_core_ready(output)));
                }
                Ok(None) => {}
                Err(error) => complete(Err(error)),
            }
        });
    }
    fn launch_core(&self, restart: bool) -> Result<Option<ChildStdout>> {
        if restart {
            (self.report)("serviceRestarting");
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
            (self.report)("recognitionPreparing");
            download::run(
                &root,
                &models,
                &|_| (self.report)("recognitionDownloading"),
                &self.closing,
            )?;
        }
        let mut core = self.core.lock().unwrap();
        if self.closing.load(Ordering::Relaxed) {
            return Ok(None);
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
            .env("NOWSUB_STATE_DIR", &self.paths.state)
            .env("NOWSUB_NOTIFY_READY", "1")
            .stdout(Stdio::piped());
        if let Some(pcm) = &self.pcm {
            command.args(["--pcm-shared", pcm]);
        }
        let mut child = command.spawn().context("无法启动 NowSub 识别服务")?;
        let output = child.stdout.take().expect("识别服务已配置输出管道");
        *core = Some(child);
        Ok(Some(output))
    }
    pub fn warm_japanese(&self, cancel: &AtomicBool) -> Result<()> {
        for (index, provider) in PROVIDERS[..2].iter().enumerate() {
            let _gate = self.engines[index].lock().unwrap();
            self.prepare_models(*provider, cancel)?;
        }
        Ok(())
    }
    pub fn check_translation(&self, directions: &[String]) -> Result<()> {
        let cancel = AtomicBool::new(false);
        for direction in directions {
            let index = PROVIDERS
                .iter()
                .position(|provider| provider.direction == direction)
                .with_context(|| format!("无效的翻译方向：{direction}"))?;
            if !self.external_translation(index) {
                self.manage_translation(index, true, |_| {})?;
            }
            self.prepare(index, &cancel)?;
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
                    (self.report)("translationDownloading");
                }
            },
            cancel,
        )?;
        Ok(directory)
    }
    pub fn external_translation(&self, index: usize) -> bool {
        PROVIDERS[index].supplied().is_some()
    }
    pub fn translation_installed(&self, index: usize) -> bool {
        let provider = PROVIDERS[index];
        let dir = provider.models(&self.paths, provider.supplied().as_deref());
        let assets =
            models::translation(provider.direction, &self.paths.runtime, &self.paths.state);
        provider.engine_present(&self.paths) && download::present(&dir, &assets)
    }
    pub fn manage_translation(
        &self,
        index: usize,
        install: bool,
        progress: impl Fn(u8) + Sync,
    ) -> Result<()> {
        let provider = PROVIDERS[index];
        ensure!(
            !self.external_translation(index),
            "外部翻译模块由其原目录管理"
        );
        let mut child = self.engines[index].lock().unwrap();
        let dir = provider.models(&self.paths, None);
        if !install {
            stop(&mut child);
            for path in [dir, provider.component(&self.paths)] {
                if let Err(error) = fs::remove_dir_all(&path) {
                    if error.kind() != io::ErrorKind::NotFound {
                        return Err(error)
                            .with_context(|| format!("无法卸载 {} 翻译模块", provider.direction));
                    }
                }
            }
            return Ok(());
        }

        let assets =
            models::translation(provider.direction, &self.paths.runtime, &self.paths.state);
        let needs_engine =
            provider.direction == "yue-zh" && !provider.executable(&self.paths).is_file();
        if provider.bergamot() {
            ensure!(
                provider.engine_present(&self.paths),
                "缺少中英翻译程序，请从完整的 NowSub 运行目录启动。"
            );
        }
        let total = assets.iter().map(|asset| asset.size).sum::<u64>()
            + if needs_engine {
                models::cantonese_engine().size
            } else {
                0
            };
        let files = Mutex::new(std::collections::HashMap::new());
        let update = |file, bytes| {
            let mut files = files.lock().unwrap();
            files.insert(file, bytes);
            let percent = files.values().sum::<u64>() * 100 / total;
            // 完成校验和引擎解包之前，进度条保留最后一格。
            progress(percent.min(99) as u8);
        };
        progress(0);
        download::run_with_progress(&dir, &assets, &|_| {}, &self.closing, &update)?;
        if needs_engine {
            self.cantonese_engine(&self.closing, &update)?;
        } else if provider.direction != "yue-zh" && !provider.bergamot() {
            let dir = provider.component(&self.paths);
            let source = provider.bundled_executable(&self.paths);
            let target = dir.join(source.file_name().unwrap());
            if !target.is_file() {
                fs::create_dir_all(&dir)?;
                let staging = target.with_extension("installing");
                fs::copy(&source, &staging).context("无法复制翻译引擎")?;
                fs::rename(&staging, &target).context("无法安装翻译引擎")?;
            }
        }
        ensure!(
            provider.engine_present(&self.paths),
            "缺少 {} 翻译程序",
            provider.direction
        );
        Ok(())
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
            let result = agent.get(&format!("http://127.0.0.1:{port}/health")).call();
            result.is_ok_and(|response| {
                !provider.bergamot()
                    || response.header("X-NowSub-Translation") == Some(provider.direction)
            })
        };
        if health() {
            return Ok(());
        }
        ensure!(
            self.translation_installed(index),
            "请先安装 {} 翻译模块",
            provider.direction
        );
        let dir = provider.models(&self.paths, provider.supplied().as_deref());
        let yue = provider.direction == "yue-zh";
        let executable = provider.executable(&self.paths);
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
        } else if provider.bergamot() {
            command
                .current_dir(&dir)
                .arg(provider.direction)
                .arg(port.to_string());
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
    fn cantonese_engine(
        &self,
        cancel: &AtomicBool,
        progress: download::Progress<'_>,
    ) -> Result<PathBuf> {
        let parent = self.paths.state.join("components/translation/yue-zh");
        let home = parent.join(models::LLAMA_VERSION);
        let server = home.join("llama-server.exe");
        if server.is_file() {
            return Ok(server);
        }
        download::run_with_progress(
            &parent,
            &[models::cantonese_engine()],
            &|_| {},
            cancel,
            progress,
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

fn read_core_ready(output: impl io::Read) -> Result<()> {
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    while output
        .read_until(b'\n', &mut line)
        .context("无法读取识别服务的启动状态")?
        != 0
    {
        if line == b"NOWSUB_READY\n" {
            return Ok(());
        }
        line.clear();
    }
    anyhow::bail!("识别服务在模型加载完成前退出")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_removes_only_the_requested_direction() -> Result<()> {
        let root = std::env::temp_dir().join(format!("nowsub-uninstall-{}", std::process::id()));
        fs::create_dir(&root)?;
        let paths = Paths {
            runtime: root.join("runtime"),
            state: root.join("state"),
        };
        let other = PROVIDERS[0];
        let remove = PROVIDERS[2];
        let owned = [
            remove.models(&paths, None),
            remove.component(&paths),
            other.models(&paths, None),
            other.component(&paths),
        ];
        for folder in &owned {
            fs::create_dir_all(folder)?;
            fs::write(folder.join("installed"), b"test")?;
        }
        let service = Services::new(paths, 45261, None, Arc::new(|_| {}));
        service.manage_translation(2, false, |_| unreachable!())?;
        assert!(!owned[0].exists() && !owned[1].exists());
        assert!(owned[2].join("installed").is_file() && owned[3].join("installed").is_file());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
