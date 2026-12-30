fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "snapshot",
        "act",
        "connect",
        "terminal",
        "memory_hint",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("desktop manifest");
}
