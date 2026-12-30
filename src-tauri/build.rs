#[cfg(not(feature = "webview"))]
fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_winres::WindowsResource::new()
        .set_icon("icons/icon.ico")
        .set("ProductName", "Prism")
        .set("FileDescription", "Prism")
        .compile_for(&["prism"])
        .expect("embed Prism launcher icon");
}
#[cfg(feature = "webview")]
fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "snapshot",
        "preview",
        "act",
        "conversation",
        "memory_hint",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("desktop manifest");
}
