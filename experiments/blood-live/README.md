# Native Blood workspace with live Codex workers

This Windows x64 prototype pairs a Blood 0.0.27 desktop with Prism's Rust scheduler. The native window selects threads, shows streamed messages and expandable tool output, and requests the next fixture action or cancellation. The host runs the same Git, routing, quota, planning, transcript and Codex app-server code as the Tauri app. The feature `blood-host` requires `live-fixtures`, which pins hosted turns to GPT-6 Luna with low reasoning effort.

The host starts the UI and exchanges bounded UTF-8 snapshots and single-byte actions over anonymous pipes. The only C code in this experiment handles nonblocking reads and small writes. The UI receives the latest 30 entries per worker, up to 768 characters of message and 512 of detail per row. Saved chats still use the shared core's full retention limits. When using automatic playback, selecting a worker manually stops the automatic view changes. The window never grants CLI tool approvals. A blocked or failed step halts automatic dispatch. Use Stop run or close the window to cancel remaining work.

This is a workload-specific prototype. It has fixed task prompts, no general repository picker or free-form composer, and no full Tauri settings or approval UI. It demonstrates the cost of changing the renderer while keeping the worker backend. The [earlier offline preview](../blood/README.md) is a separate program.

## Results on Windows x64

One live run per shell using Codex CLI 0.180.0, the same six throwaway projects, and identical user prompts. Each run included two coordinator plans, six workers across two batches and one directed follow-up. Counts of 1, 2 and 4 group samples by simultaneous running workers. The one-worker interval also includes periods when other workers finished earlier.

| Shell | Workers | Samples | App mean | Tree mean | Tree peak | Commit mean | CPU mean | GPU peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Tauri | 1 | 19 | 185.8 | 278.1 | 475.5 | 390.3 | 1.213% | 130.0 |
| Blood | 1 | 22 | 60.0 | 150.5 | 317.8 | 248.3 | 1.033% | 55.8 |
| Tauri | 2 | 31 | 188.6 | 405.2 | 760.3 | 548.4 | 2.343% | 117.8 |
| Blood | 2 | 36 | 59.7 | 284.5 | 522.4 | 401.5 | 2.161% | 55.8 |
| Tauri | 4 | 15 | 216.4 | 661.3 | 920.7 | 845.0 | 6.997% | 117.8 |
| Blood | 4 | 26 | 60.4 | 519.4 | 751.7 | 686.4 | 5.213% | 55.8 |
| Tauri | idle | 91 | 70.3 | 70.3 | 142.3 | 262.6 | 0.013% | 82.4 |
| Blood | idle | 96 | 60.5 | 60.5 | 60.5 | 129.0 | 0.007% | 55.8 |

All memory values are MiB. App includes the shared worker host plus the Blood window and console helper, or the Tauri process and WebView2 children. Tree includes the app and all sampled CLI descendants. Commit and GPU usage are separate counters. Sampling used the same [Windows sampler](../../tests/live/sample.ps1) and [report](../../tests/live/report.mjs) for both builds. Both passed the 100 MiB mean and 200 MiB peak idle gates in seconds 15–75 after the last job and CLI exited, without a restart. Both peaked at 45 sampled processes. Blood had three processes left at idle and Tauri had seven.

Each run passed checks for eight distinct branches, worktrees and sessions, six successful per-worker file markers, saved command and assistant messages, and a follow-up confined to ocean. All original checkouts kept their HEAD, staged, unstaged and untracked files. The Blood host sent 148 distinct snapshots and recorded 288 presentation acknowledgements and 159 selection changes before the completion snapshot.

The native shell saved 156 MiB of app memory during four-way execution. The CLI trees varied independently and averaged 458.9 MiB with Blood and 444.9 MiB with Tauri. Tauri used the WebView2 test driver for navigation. Blood rotated views in-process every 450 ms while active. Planning, response times, tool calls, and sample counts varied. These are single-machine results with short conversations. They cannot predict a full desktop port, establish a language speed advantage, or guarantee the same result on a different GPU.

## Reproduce

Use PowerShell 7 from the repository root with the [Blood prerequisites](../blood/README.md) and the [dedicated Rust test build](../../tests/live/README.md). Use fresh measurement directories and a standalone shell. Keep the original app data separate. The live commands spend real Codex allowance. Public CI needs no accounts.

```powershell
$env:BLOOD_CACHE_DIR = Join-Path $env:TEMP 'prism-blood-027'
Push-Location experiments/blood
blood pkg fetch
Pop-Location
cargo build --locked --release --manifest-path src-tauri/Cargo.toml --bin prism-fixture --features blood-host
./experiments/blood/build-compact.ps1 -Live -Output ./blood.local/live
Copy-Item src-tauri/target/release/prism-fixture.exe blood.local/live/
```

Run the Rust suite separately as described in the test instructions. After both Rust batches, `node tests/live/desktop.mjs verify --live --complete` checks the persisted work without connecting to the window. Close that test window once the idle measurement is complete.

```powershell
node tests/live/desktop.mjs start --blood --live --batch
./tests/live/sample.ps1 -Blood -Seconds 350
node tests/live/desktop.mjs verify --blood --live
$dir = Join-Path $env:LOCALAPPDATA dev.prism.bloodtest
$appId = (Get-Content "$dir/driver.json" -Raw | ConvertFrom-Json).pid
node tests/live/report.mjs "$dir/load-$appId.csv"
```

Omit `--batch` to advance manually from the native window. For automatic runs, keep the desktop visible and untouched until sampling finishes. Increase the sampler duration for slow runs. Progress and faults go to `fixture.log`. The launcher refuses existing profiles. Keep the test profile and the matching `%LOCALAPPDATA%\PrismBloodTest\repos` together for review.

## Reopen without spending allowance

Run `blood.local/live/prism-fixture.exe` with no arguments. The default path opens the saved run and has no action dispatcher. The adjacent `Prism-Live.exe` needs the host pipes. To run an offline fragmentation and rendering check, use `node tests/live/blood-window.mjs --blood`. It replays saved worker rows, checks frame acknowledgements and saves a local screenshot under `blood.local/live/live.png`. Omit `--blood` to use the Rust fixture transcripts.
