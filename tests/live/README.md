# Opt-in desktop validation

Run only on a trusted Windows development machine. This suite interacts with a **dedicated test build**, creates six throwaway Git repositories and uses the official installed Codex. Planning and running workers consume real account allowance. Public CI never runs this suite. The test window temporarily exposes its own WebView2 debugging interface on loopback. Keep personal repositories and sign-in flows out of this window. Close it after the test.

## Build

Run from the repository root after `npm ci`. Use PowerShell 7 and a clean test profile. The default Prism app and its data directory are separate.

```powershell
'{"identifier":"dev.prism.phaseonetest","productName":"Prism Test"}' | Set-Content -Encoding utf8 measurement.local
Copy-Item measurement.local src-tauri/measurement.local
npm run tauri -- build --no-bundle --config measurement.local
if ($LASTEXITCODE -ne 0) { throw 'Test build failed' }
Move-Item -LiteralPath src-tauri/target/release/prism.exe -Destination src-tauri/target/release/phaseone.exe
node tests/live/desktop.mjs start --live
```

Start the optional sampler in another PowerShell window with `./tests/live/sample.ps1 -Seconds 600`. It writes process-tree counters to a CSV under the test profile. Private working set sums count each process once. The CLI group includes children of the CLI. Dedicated and shared GPU allocations are reported separately from working set. Short-lived subprocesses between samples may be missed.

## Exercise a batch

Run each step separately. Verify the proposed task count before approval. Inspect the terminal for any permission or folder questions and handle them in Codex. The test does not grant trust, accept commands or change CLI settings. Run from a standalone terminal with a functioning Windows sandbox.

```powershell
node tests/live/desktop.mjs plan 2 --live
# Wait for two independent tasks. Replace model-generated instructions with fixed fixture checks.
node tests/live/desktop.mjs approve 2 ocean forest --live
node tests/live/desktop.mjs switch --live
# After both checks, address only the first worker.
node tests/live/desktop.mjs steer --live
# After the steering edit, verify and exit.
node tests/live/desktop.mjs verify --live
node tests/live/desktop.mjs exit --live
node tests/live/desktop.mjs plan 4 --live
# Wait for the next plan.
node tests/live/desktop.mjs approve 4 ember birch ridge delta --live
node tests/live/desktop.mjs switch --live
# Wait for all four markers.
node tests/live/desktop.mjs verify --live
node tests/live/desktop.mjs exit --live
```

Use `stop --live` in place of `exit --live` to exercise cancellation. The verifier checks all non-archived workers, including stopped threads. Archive any incomplete attempts explicitly. To resume the test after closing its window, use `restart --live`. Retain test data only as needed under `%LOCALAPPDATA%\dev.prism.phaseonetest` and `%LOCALAPPDATA%\PrismPhase1Test\repos`. Review these directories before cleanup. Rebuild the normal application with `npm run tauri -- build --no-bundle`.
