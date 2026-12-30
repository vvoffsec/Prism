# Prism in Blood

Open [the comparison](compare.html) locally to see both applications and switch views. The [Blood briefing](briefing.png), [workspace](workspace.png) and [usage panel](usage.png) are PNGs exported by Blood's own renderer. The [Rust briefing](rust.png) is a screenshot of the dedicated release fixture. The two renderers use different window sizes and scaling.

## What you can try

Open Atlas, select Connection indicator, then choose View usage. Pause and enable automatic resume. Simulate reset and then confirm the allowance. The task changes to Running only after the second action. Reset demo restores the original fixture. All projects returns to the briefing. All six sample projects are selectable.

This is a native Windows UI experiment. Its state lives in the Blood process. It uses the same six project names and summaries as the Rust comparison fixture. Tasks, clocks, allowances and sessions are simulated. It never opens a real repository or starts an agent. Rust still owns the working CLI adapters, routing, persistence, queue and approvals.

## Windows x64 comparison

| Metric | Rust + Tauri | Blood + ui.app |
| --- | ---: | ---: |
| Main executable | 12.95 MiB | 1.40 MiB |
| Mean idle private working set | 55.2 MiB | 131.9 MiB |
| Peak idle private working set | 120.1 MiB | 131.9 MiB |
| Mean private commit | 203.3 MiB | 213.8 MiB |
| Samples | 97 | 94 |

One visible six-project briefing per run. No worker or model inference was active. Sampling used the same Windows private working set counters during seconds 15–75 of an idle observation. Rust includes the WebView2 tree. Blood includes its Windows console helper. The Rust app requests the low WebView2 memory target after ten seconds without interaction. The default Blood window uses Direct3D 12 and DirectWrite. Shared memory, GPU allocations, installed runtimes and optional Kev files are outside the reported executable sizes. The working set omits GPU allocations and shared pages. The Rust fixture uses a test-only WebView debugging connection. These results describe the builds and machine tested. They do not isolate language overhead or predict memory under a full Blood port.

**Recommendation.** Keep the Rust scheduler and shell. The Blood preview is compact on disk and offers a useful way to try a persistent side panel. It exceeded the 100 MiB working-set target before adding a real transcript, Git or process management. Retest after the [experimental Windows desktop backend](https://github.com/anomalyco/blood/blob/dev/docs/windows-bootstrap.md) matures.

## Reproduce

Use [Blood 0.0.27](https://github.com/anomalyco/blood/releases/tag/v0.0.27), Clang and lld-link 21.1.8, Visual Studio C++ tools and the Windows SDK. Use a compiler cache outside the checkout. The dependency lock pins the native UI library. In this folder run the following commands in PowerShell 7.

```powershell
blood pkg fetch
blood check
blood test
blood build prism.main --release -o Prism-Blood.exe
./measure.ps1 -Preview ./Prism-Blood.exe
blood build prism.preview.main --release -o render.exe
./render.exe
```

The renderer writes the three Blood PNGs into its working directory. For the Rust comparison use the [dedicated desktop test instructions](../../tests/live/README.md) with `start --briefing --live`, leave the window idle, run the sampler for 82 seconds and use the report's `--ui-only` option. Do not submit any work in a comparison fixture.
