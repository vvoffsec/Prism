# Opt-in desktop validation

## Blood and Rust desktop

Run from the repository root in PowerShell 7 after installing the [desktop prerequisites](../../README.md#run-locally) and running `npm ci`. The fixture uses separate executable and data directories. It requires a fresh profile and disposable repositories. The automation code is compiled only into the fixture. The host never clicks through tool approval requests.

```powershell
./desktop/build.ps1 -Fixture
node tests/live/desktop.mjs start --native --seed
```

This account-free walkthrough writes screenshots and a log under `%LOCALAPPDATA%\dev.prism.nativeseed`. Check for `Native navigation passed` in `fixture.log` and close the test window. For another pass, run the same fixture executable with `--seed` from the seed profile directory.

### Live Luna run

Use a standalone terminal where the official Codex CLI and its Windows sandbox work. This opt-in run spends real allowance on two plans, six workers and one follow-up. The harness enters prompts, reviews the number and independence of the proposed tasks, supplies fixed test instructions, checks for Luna routes and submits the test batch. Stop if a provider or approval is unavailable. Leave the window visible for at least 75 seconds after the last process exits.

```powershell
node tests/live/desktop.mjs start --native --batch --live
./tests/live/sample.ps1 -Native -Seconds 300
node tests/live/desktop.mjs verify --native --live
$profileDir = "$env:LOCALAPPDATA/dev.prism.nativebatch"
$rootId = (Get-Content "$profileDir/driver.json" -Raw | ConvertFrom-Json).pid
node tests/live/report.mjs "$profileDir/load-$rootId.csv"
```

Check `fixture.log` and the verifier before interpreting memory results. Verify reads the files without sending prompts. After closing the fixture, the following command exercises the saved worker conversation and tool rows offline.

```powershell
$fixture = (Resolve-Path src-tauri/target/fixture/prism.exe).Path
Push-Location "$env:LOCALAPPDATA/dev.prism.nativebatch"
try { & $fixture --replay } finally { Pop-Location }
```

Keep the fixture profiles and matching `PrismNativeSeed` and `PrismNativeBatch` repositories together while reviewing results. They are local test artifacts. Never commit real transcripts. See the [earlier Blood benchmark](../../experiments/blood-live/README.md) for the prototype.

## Tauri reference only

Run only on a trusted Windows development machine. This suite interacts with a **dedicated test build**, creates six throwaway Git repositories and uses the official installed Codex. Planning and running workers consume real account allowance. Public CI never runs this suite. The test window temporarily exposes its own WebView2 debugging interface on loopback. Keep personal repositories and sign-in flows out of this window. Close it after the test.

## Build

Use the account-free Rust and Playwright tests for routine checks. Reserve live runs for integration work. The dedicated build pins hosted plans and workers to GPT-6 Luna at low reasoning effort. If the model is unavailable, stop the test. The harness never falls back to a larger model.

Run from the repository root after `npm ci`. Use PowerShell 7 and a clean test profile. The default Prism app and its data directory are separate.

```powershell
'{"identifier":"dev.prism.phaseonetest","productName":"Prism Test"}' | Set-Content -Encoding utf8 measurement.local
Copy-Item measurement.local src-tauri/measurement.local
.\node_modules\.bin\tauri.cmd build --no-bundle --config measurement.local --features webview,live-fixtures
if ($LASTEXITCODE -ne 0) { throw 'Test build failed' }
Move-Item -LiteralPath src-tauri/target/release/prism.exe -Destination src-tauri/target/release/phaseone.exe
node tests/live/desktop.mjs start --live
```

Start the optional sampler in another PowerShell window with `./tests/live/sample.ps1 -Seconds 600`. It writes process-tree counters to a CSV under the test profile. Private working set sums count each process once. The CLI group includes children of the CLI. Dedicated and shared GPU allocations are reported separately from working set. Short-lived subprocesses between samples may be missed.

## Verify project routing without a hosted turn

Use a fresh dedicated build as above. Replace the start command with these commands. The opt-in flag selects the real test window. The seed supplies a proposed task. The rules test exercises preview, project restrictions, persistence, an unavailable lane and a manual selection. It never presses Plan or Approve. Run it once per fresh profile.

```powershell
node tests/live/desktop.mjs start --seed --live
node tests/live/desktop.mjs rules --live
./tests/live/sample.ps1 -Seconds 84
$dir = Join-Path $env:LOCALAPPDATA 'dev.prism.phaseonetest'
$appId = (Get-Content -Raw "$dir\driver.json" | ConvertFrom-Json).pid
node tests/live/report.mjs "$dir\load-$appId.csv" --ui-only
```

Keep the window visible and untouched throughout sampling. The UI-only result measures idle behavior after this editor interaction. Run the full test below from a separate fresh profile to measure post-worker memory.

## Exercise a batch

For a lower-cost single-worker check, add `--seed` to `start --live` in a fresh profile, skip planning, run `approve 1 ocean --live`, wait for Review, then use `steer` and `verify`. The seed supplies only the plan. Both worker turns still consume allowance.

For the full run, execute each step separately. Verify the proposed task count before approval. Review command and edit requests in the worker conversation. Handle account setup and folder trust in the official CLI. The test does not grant trust, accept commands or change CLI settings. Run from a standalone terminal with a functioning Windows sandbox.

```powershell
node tests/live/desktop.mjs plan 2 --live
# Wait for two independent tasks. Replace model-generated instructions with fixed fixture checks.
node tests/live/desktop.mjs approve 2 ocean forest --live
node tests/live/desktop.mjs switch --live
# Once both workers reach Review, address only the first worker.
node tests/live/desktop.mjs steer --live
# Wait for the follow-up to reach Review.
node tests/live/desktop.mjs verify --live
node tests/live/desktop.mjs plan 4 --live
# Wait for the next plan.
node tests/live/desktop.mjs approve 4 ember birch ridge delta --live
node tests/live/desktop.mjs switch --live
# Wait for all four markers.
node tests/live/desktop.mjs verify --live
```

Workers release their slot at the end of each turn. Use `stop --live` during a running turn to exercise cancellation. The verifier checks all non-archived workers, including stopped threads. Archive any incomplete attempts explicitly. To resume the test after closing its window, use `restart --live`. Retain test data only as needed under `%LOCALAPPDATA%\dev.prism.phaseonetest` and `%LOCALAPPDATA%\PrismPhase1Test\repos`. Review these directories before cleanup. Rebuild the normal application with `npm run build`.

## Post-load memory check

Start the sampler before planning. Keep one process open through both batches. Collect a one-worker interval during the directed follow-up. The one-, two- and four-worker intervals depend on how long the turns overlap. Leave Prism open, visible and untouched for at least 80 seconds after the last CLI exits. Run this in a separate shell.

```powershell
$dir = Join-Path $env:LOCALAPPDATA 'dev.prism.phaseonetest'
$appId = (Get-Content -Raw "$dir\driver.json" | ConvertFrom-Json).pid
node tests/live/report.mjs "$dir\load-$appId.csv"
```

The report requires one-, two- and four-worker samples. It measures the minute starting 15 seconds after the last running job or observed CLI/engine process. The unrounded mean private working set must be at most 100 MiB. A single sample at or above 200 MiB, fewer than 30 samples or a sampling gap above three seconds also fails. Run `node --test tests/live/report.test.mjs` for the same synthetic threshold tests as CI. Commit and GPU allocations are separate. Check chat results and worktrees independently of this memory test.
