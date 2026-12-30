# Prism in Blood

This page describes the original UI-only comparison. The [live workspace and load test](../blood-live/README.md) use real Codex sessions, isolated Git worktrees and a shared Rust worker host.

Open [the comparison](compare.html) locally to see both applications and switch views. The [Blood briefing](briefing.png), [workspace](workspace.png) and [usage panel](usage.png) are PNGs exported by Blood's own renderer. The [Rust briefing](rust.png) is a screenshot of the dedicated release fixture. The two renderers use different window sizes and scaling.

## What you can try

Open Atlas, select Connection indicator, then choose View usage. Pause and enable automatic resume. Simulate reset and then confirm the allowance. The task changes to Running only after the second action. Reset demo restores the original fixture. All projects returns to the briefing. All six sample projects are selectable.

This is a native Windows UI experiment. Its state lives in the Blood process. It uses the same six project names and summaries as the Rust comparison fixture. Tasks, clocks, allowances and sessions are simulated. It never opens a real repository or starts an agent. Rust still owns the working CLI adapters, routing, persistence, queue and approvals.

## Windows x64 memory comparison

The compact preview passed Prism's 100 MiB mean idle budget with normal Windows text settings. The two Blood builds use the same UI, release settings and local workspace. Only the glyph atlas dimension changes. Each row covers a separate visible six-project briefing with no workers or inference. The Rust row comes from the earlier release fixture with WebView2 debugging enabled.

| Build and run order | Mean private working set | Peak | Mean private commit | Mean GPU usage | Samples |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust + Tauri 2, earlier fixture | 55.2 | 120.1 | 203.3 | 61.4 | 97 |
| Blood 2048, first pair | 103.4 | 103.8 | 167.8 | 88.3 | 89 |
| Blood 1024, first pair | 58.2 | 65.5 | 122.8 | 58.7 | 90 |
| Blood 1024, reverse order | 58.3 | 65.4 | 123.1 | 58.2 | 85 |
| Blood 2048, reverse order | 102.1 | 102.2 | 167.4 | 85.9 | 92 |

All memory values are MiB. Sampling covers seconds 15–75 after window detection for Blood and after the first sample for Rust. [Private working set](https://learn.microsoft.com/en-us/windows/win32/memory/working-set) counts resident private pages across Prism and its helpers. Private commit also counts private allocations outside RAM. GPU counters include shared and dedicated memory and may overlap these figures. Do not add the columns. Neither build was minimized or manually trimmed. The Blood releases from the local workspace are both 1.49 MiB on disk.

The original 1.40 MiB Blood executable measured 131.9 MiB resident and 213.8 MiB committed in the first comparison. The same executable later averaged 101.9 and 167.1 MiB. The reason for the shift is unresolved. Use the matched pairs to estimate savings. The first pair overlapped other build and offscreen rendering work. The reverse pair ran separately and saved 43.9 MiB resident and 44.2 MiB committed.

### Where the memory went

Blood's Windows text renderer caches rasterized letters in square textures called glyph atlases. With ClearType enabled, the [DirectWrite code](https://github.com/anomalyco/blood/blob/635fdfc3b31d20361847ba01d5da6d3fd8193937/pkg/ui/win/text_win.c) holds one grayscale byte and four color bytes per pixel. The [Direct3D 12 renderer](https://github.com/anomalyco/blood/blob/635fdfc3b31d20361847ba01d5da6d3fd8193937/pkg/ui/win/d3d12_win.c) also creates upload buffers and textures.

| Capacity with ClearType | 2048 × 2048 | 1024 × 1024 |
| --- | ---: | ---: |
| CPU glyph data | 20 MiB | 5 MiB |
| Upload buffers | 20 MiB | 5 MiB |
| GPU textures | 20 MiB | 5 MiB |
| Total nominal storage | 60 MiB | 15 MiB |

These are resource sizes. Residency and accounting depend on the driver. The first pair saved 45.3 MiB resident and 45.0 MiB committed on Intel Arc graphics. Disabling ClearType alone gave 53.8 MiB resident in a diagnostic run. The compact build preserves ClearType and the existing rendering pipeline.

Rust requests [WebView2's low memory target](../../src-tauri/webview-memory/src/lib.rs) after ten idle seconds. Its private working set averaged 111.8 MiB during seconds 15–30 and 26.9 MiB during seconds 60–75. Private commit stayed near 203 MiB. That makes the idle mean sensitive to timing. The data cannot isolate the effect of the memory hint or the cost of either language.

### What still needs testing

Each compact PNG matched its control byte for byte in 240 comparisons. The test cycles through six projects, both workers, usage, pause, recheck, resume and reset three times on one persistent window per scale and font mode. It checks the final pass at 1× and 2× with grayscale and ClearType. This covers the sample text. A smaller atlas can fill sooner during long transcripts with new characters, fonts or large display scales. Test those workloads and replay the same four-worker transcripts in both apps before choosing a language. The working Rust app remains unchanged.

## Reproduce on Windows x64

Use [Blood 0.0.27](https://github.com/anomalyco/blood/releases/tag/v0.0.27), Clang and lld-link 21.1.8, Visual Studio C++ tools and the Windows SDK. From this directory in PowerShell 7, use an absolute cache directory outside the checkout and leave `BLOOD_UI_CLEARTYPE` unset during idle measurements.

```powershell
$env:BLOOD_CACHE_DIR = Join-Path $env:TEMP 'prism-blood-027'
blood pkg fetch
blood test --offline
./build-compact.ps1 -Output ../../blood.local/optimized -Verify
./build-compact.ps1 -Output ../../blood.local/reference -Atlas 2048 -Verify
./verify.ps1 -Control ../../blood.local/reference -Compact ../../blood.local/optimized
./measure.ps1 -Preview ../../blood.local/reference/Prism-Blood.exe -CloseAfter
./measure.ps1 -Preview ../../blood.local/optimized/Prism-Blood.exe -CheckBudget -CloseAfter
```

The compact build is opt-in. Plain `blood build prism.main --release -o Prism-Blood.exe` still uses upstream defaults. The script copies locked packages into a disposable workspace, checks the pinned Windows header and changes one definition there. The shared package cache stays intact. Review the patch when upgrading Blood. The output folders retain the workspaces, verification images and measurements. Run `render.exe` in a separate directory to export the three standard screenshots.

The budget check fails above 100 MiB mean, at 200 MiB peak, on incomplete sampling or if the preview stops responding. Omit `-CloseAfter` to leave the window open. For Rust, use the [dedicated desktop test instructions](../../tests/live/README.md) with `start --briefing --live`, leave the window idle, run the sampler for 82 seconds and use the report's `--ui-only` option. Do not submit any work in a comparison fixture.
