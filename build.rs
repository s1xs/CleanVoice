//! Embed the app icon and the "CleanVoice" name in the exe (Explorer,
//! shortcuts, taskbar grouping, Task Manager).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("FileDescription", "CleanVoice")
            .set("ProductName", "CleanVoice");
        res.compile().expect("cannot embed the icon resource");
    }
}
