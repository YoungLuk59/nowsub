use std::{env, path::PathBuf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let sdk = env::var_os("NOWSUB_WEBVIEW2_SDK")
        .map(PathBuf::from)
        .or_else(|| {
            let root = env::var_os("NUGET_PACKAGES")
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("USERPROFILE")
                        .map(|home| PathBuf::from(home).join(".nuget/packages"))
                })?;
            Some(root.join("microsoft.web.webview2/1.0.3719.77"))
        })
        .expect("Set NOWSUB_WEBVIEW2_SDK to the unpacked Microsoft.Web.WebView2 SDK");
    let sdk = sdk.join("build/native");
    assert!(
        sdk.join("include/WebView2.h").is_file(),
        "Cannot locate the WebView2 SDK: {}",
        sdk.display()
    );
    println!("cargo:rerun-if-env-changed=NOWSUB_WEBVIEW2_SDK");
    println!("cargo:rerun-if-changed=src/window.cpp");
    println!("cargo:rerun-if-changed=src/screen_toast.cpp");
    println!("cargo:rerun-if-changed=src/screen_toast.h");
    println!("cargo:rerun-if-changed=../Preview.manifest");
    println!("cargo:rerun-if-changed=../assets/nowsub.ico");
    cc::Build::new()
        .cpp(true)
        .file("src/window.cpp")
        .file("src/screen_toast.cpp")
        .include(sdk.join("include"))
        .flag("/std:c++17")
        .flag("/utf-8")
        .compile("nowsub_window");
    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("x64").display()
    );
    println!("cargo:rustc-link-lib=static=WebView2LoaderStatic");
    for library in [
        "advapi32", "comdlg32", "dcomp", "dwmapi", "gdi32", "ole32", "shell32", "shlwapi",
        "user32", "version",
    ] {
        println!("cargo:rustc-link-lib={library}");
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    winresource::WindowsResource::new()
        .set_icon("../assets/nowsub.ico")
        .set_manifest_file("../Preview.manifest")
        .set("ProductName", "NowSub")
        .set("FileDescription", "NowSub Windows live captions")
        .set("ProductVersion", &version)
        .compile()
        .expect("compile NowSub version, icon and DPI resources");
}
