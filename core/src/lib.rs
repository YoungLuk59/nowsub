//! 本机语音识别服务。

mod audio;
mod caption_style;
mod cli;
mod control;
mod input_control;
mod modules;
mod pipeline;
mod recognition;
mod vad;
mod ws;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use clap::Parser;
use cli::Args;

pub fn run(args: impl IntoIterator<Item = std::ffi::OsString>) -> anyhow::Result<()> {
    let args = Args::parse_from(args);

    if args.list_devices {
        for (id, name) in audio::InputModule::load(&args)?.list()? {
            println!("{id}\t{name}");
        }
        return Ok(());
    }

    if let Some(wav) = args.test_wav.clone() {
        return test_wav(&args, &wav);
    }

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || {
            stop.store(true, Ordering::SeqCst);
            eprintln!("\n收到退出信号，程序退出。");
        })?;
    }

    let language = args
        .live_language
        .then(|| Arc::new(ws::LanguageSelection::new(&args.sv_language())));
    let (command_tx, command_rx) = std::sync::mpsc::sync_channel(control::QUEUE_CAP);
    let ws = ws::serve(
        args.channel.clone(),
        stop.clone(),
        language.clone(),
        Some(command_tx),
        args.port,
    )?;
    pipeline::run(&args, ws, stop, language.as_deref(), Some(command_rx))?;
    Ok(())
}

/// 离线自检：读 wav 跑一次识别，打印结果后退出。不需要麦克风/WS。
fn test_wav(args: &Args, path: &str) -> anyhow::Result<()> {
    use anyhow::anyhow;
    let plugin = recognition::RecognizerModule::load(args)?;
    let rec = plugin.create(args)?;
    let wave = sherpa_onnx::Wave::read(path).ok_or_else(|| anyhow!("读取 wav 失败: {path}"))?;
    let sr = wave.sample_rate();
    let n = wave.samples().len();
    eprintln!("[test] wav={path}  sample_rate={sr}  samples={n}");
    match rec.transcribe(sr, wave.samples()) {
        Some(p) => {
            let lang = p.lang.as_deref().unwrap_or("?");
            println!("[{lang}] {}", p.text);
            if let Some(e) = &p.emotion {
                println!("  emotion: {e}");
            }
            if let Some(e) = &p.event {
                println!("  event:   {e}");
            }
        }
        None => println!("(空结果)"),
    }
    Ok(())
}
