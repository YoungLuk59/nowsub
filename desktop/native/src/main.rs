#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(not(target_os = "windows"))]
fn main() {}

#[cfg(target_os = "windows")]
mod connection;
#[cfg(target_os = "windows")]
mod desktop;
#[cfg(target_os = "windows")]
mod download;
#[cfg(target_os = "windows")]
mod locale;
#[cfg(target_os = "windows")]
mod models;
#[cfg(target_os = "windows")]
mod services;
#[cfg(target_os = "windows")]
mod skin;

#[cfg(target_os = "windows")]
fn main() {
    let mut args = std::env::args_os();
    let program = args.next();
    if args.next().is_some_and(|arg| arg == "--service") {
        if let Err(error) = nowsub_core::run(program.into_iter().chain(args)) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    std::process::exit(desktop::run());
}
