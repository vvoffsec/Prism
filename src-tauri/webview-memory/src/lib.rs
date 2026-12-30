//! Small Windows UI binding kept separate from the safe Rust orchestrator.
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Controller, ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows_core::Interface;

/// Best-effort cache reclamation. Older WebView2 runtimes may lack this API.
pub fn set_idle(controller: &ICoreWebView2Controller, idle: bool) -> windows_core::Result<()> {
    let level = if idle {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    // SAFETY: Tauri supplies a live, reference-counted controller on the UI
    // thread. Both synchronous COM calls stay on it. QueryInterface checks
    // the runtime version and the setter takes only a defined enum value.
    unsafe {
        let view = controller.CoreWebView2()?.cast::<ICoreWebView2_19>()?;
        view.SetMemoryUsageTargetLevel(level)
    }
}
