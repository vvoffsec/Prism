# Opt-in desktop validation

## Phase 4O offline project checks and combination

Use PowerShell 7 on Windows x64 with Node 22, the repository's Node dependencies, Git for Windows, cached Rust dependencies and the pinned Blood toolchain and packages. Check the Blood cache before building offline. The fixture build can fetch missing packages and does not accept `-Offline`. Leave at least 2 GiB free on the profile volume. Allow time for repeated Git checks. Run only the named cases.

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --locked --manifest-path src-tauri/Cargo.toml
node --test tests/live/report.test.mjs
cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --features economy-tests
./tests/live/sample.test.ps1
npm run build
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case panel_ui
./tests/live/acceptance.ps1 -Case panel_idle
./tests/live/acceptance.ps1 -Case integration_ui
./tests/live/acceptance.ps1 -Case integration_idle
```

For a focused check without a window, run `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --bin prism orchard_clean_completion_blocks_until_manual_retry`. It exercises the clean worker completion trigger and verification queue directly. No model, provider or desktop process is required.

### Phase 4N offline combination

Both integration cases accept only `-Case`. The harness selects one exact ignored release test with a zero-send budget and requires a fresh driver receipt. Each run creates a separate directory under `%LOCALAPPDATA%\PrismHybridQA\<run>`. Review replies and worker edits are synthetic. The fixture checks final versus staged content, a two-fix partial result, a four-fix failure, keyboard operation, both themes and a large paged patch. It uses real worktrees and a Node suite. The only pushes target a disposable bare repository. A simulated GitHub CLI reports a moved target and an existing draft after interrupted writes. No real GitHub authentication, model inference or live allowance is needed.

Use the PowerShell launcher for both integration cases. It disables Git hooks in the child environment, and the fixture checks the effective transport setting before any push. Other cases and your Git configuration are unchanged.

### Project checks and idle measurement

The legacy failure stays in place. Each integration case adds a separate **Orchard** Git project with a previously accepted task, a committed worker and private staged and unstaged edits. The driver approves Node checks and protects `label.txt`. A synthetic worker completion starts a real private Node test while a command preview is open. The test deliberately fails until the harness writes `ready.txt` in the disposable profile, outside the tracked source. This simulates a transient failure without changing the revision or the test. The harness verifies that the old preview expires, edits and keeps an unsent diagnostic draft, then holds a manual rerun at zero slots. Restart must pause that request. The driver cancels it, runs a fresh manual retry and approves the protected change. It checks history, eligibility, job records, branches, index entries and file bytes. It leaves the worker ready for explicit acceptance.

Inspect the run's `verification-*.png` files for readable commands, status and review controls, including both failure themes at 1000 × 660 logical points. The driver uses Tab and Enter for **Recent runs**, Escape to close drawers and scripted button messages for the other verification actions. Screenshots and simulated keyboard events do not test physical key mapping or screen readers.

The idle case writes `integration-idle.txt` with UTC epoch milliseconds after final Git, suite, verification cleanup and simulated transport checks. The host and Blood window stay open. The Windows sampler includes the UI's console in memory. Extra children, a missing UI, a verification batch or pending integration work count as activity. Any provider or engine sample, activity at or after the marker, gaps over three seconds or a short trace fail the report. After 15 seconds settling, the next 60 seconds need at least 30 samples, a mean below 100 MiB and every sample below 200 MiB. Review the matching `processes-<pid>.csv` for active peaks. To replay the report from the repository root with the printed run ID in `$run`, use

```powershell
$dir="$env:LOCALAPPDATA/PrismHybridQA/$run"
$driver=Get-Content "$dir/driver.json" -Raw | ConvertFrom-Json
node tests/live/report.mjs "$dir/load-$($driver.pid).csv" --integration (Get-Content "$dir/integration-idle.txt" -Raw).Trim()
```

After the full 85-second hold, the driver writes `integration-end.txt` and keeps the window open. The sampler saves any in-flight sample and takes one more snapshot after seeing the signal. It writes that last CSV timestamp to `integration-sampled.txt` before the driver closes the window. All rows count toward the activity check from the idle marker onward.

If the end file is missing, check the driver output for an interrupted hold. If the acknowledgment is missing, check the sampler output and both CSVs. Early driver exit, sampler timeout or no acknowledgment within 15 seconds fails the fixture even if replaying a partial CSV passes.

## Phase 4M interrupted review

Use the qualified engine, weights and evidence paths described below. The first command sends one review to the local model only and blocks synthesis. It checks the same strict ballot and correction lines used in the full test. The second command spends hosted allowance. It permits one reviewer at a time, then one GPT-6 Luna synthesis. It does not commit the patch or run fixes.

```powershell
./tests/live/acceptance.ps1 -Case panel_live -Live -LocalBallot -Engine $engine -Weights $weights -Evidence $evidence
./tests/live/acceptance.ps1 -Case panel_live -Live -Recovery -Engine $engine -Weights $weights -Evidence $evidence
./tests/live/acceptance.ps1 -Case panel_saved -SavedPanel $runId
```

After each real reviewer finishes, the driver drops the Blood window and scheduler and restores the previous database revision in the disposable profile. This simulates losing the final state write after the CLI transcript has been saved. It recreates the host in the same Rust test process, checks original sessions, unchanged transcript bytes and reviewer decisions, then reopens once more before synthesis. A test-only gate rejects duplicate or over-budget sends. A malformed ballot must remain unresolved.

For the third command, use the 32-character run ID printed by the second. This checks the completed fixture at **Awaiting commit** with a zero-send budget and samples idle memory after reopening. It cannot finish a missing model call. For interrupted sends without receipts, changed approvals, shutdown races and planner checkpoints, run the offline Rust tests matching `review::panel::recovery`.

### Diagnosing Windows memory

Each sample in `load-<pid>.csv` has a matching timestamp in `processes-<pid>.csv` in the disposable QA directory. The latter records process names, IDs, parent IDs, start times, memory counters and accounting group. Match both PID and start time. Sum `workingSetPrivateBytes` for the app group to reproduce the app measurement. The root and UI also report lifetime peak resident bytes when available. This counter includes shared pages. Never sum lifetime peaks as if they happened at the same time.

The recovery report checks the app group against 200 MiB across the entire run, including restarts. It rejects sampling gaps over three seconds. The idle minute still checks all groups together against the 100 MiB mean and 200 MiB spike limits. Run `./tests/live/sample.test.ps1` for simulated Windows PID reuse and `node --test tests/live/report.test.mjs` for the gates.

## Phase 4L multi-model review

Run the Windows fixtures without `-Live`.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case panel_ui
./tests/live/acceptance.ps1 -Case panel_idle
```

Both exercise the real desktop, a temporary worktree and a real commit. They inject three replies in reverse order and a planner response with worker capacity set to zero. The first clicks **Check commit** and verifies an unresolved file stays held through cancellation until explicit confirmation. The second exercises unanimous automatic dispatch and samples idle private working set against 100 MiB. No CLI review calls or actual repair workers run.

### Live review and parallel repairs

Use an instrumented Blood window, the three signed-in CLIs and a Qwen3 4B Q4_K_M profile that passed Prism’s local capability test. Set `$engine` and `$weights` to that profile’s absolute paths. Run from a standalone PowerShell 7 terminal. The test hashes both files, reads the matching qualification record from the supplied state file and works in a fresh disposable profile.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
$evidence = Join-Path $env:LOCALAPPDATA 'dev.prism.workspace/state.json'
./tests/live/acceptance.ps1 -Case panel_live -Live -Engine $engine -Weights $weights -Evidence $evidence
```

The driver seeds two misspelled fruit labels, confirms the review packet and checks four separate read-only answers. A successful round spends one review turn each on GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low and local Qwen3 4B. It uses Luna for synthesis and two repairs. It checks the planner’s two scopes before committing the fixture patch, then waits for automatic dispatch. Each worker must correct only its own label in a separate checkout. Nothing is merged into the fixture’s original checkout.

The Rust driver checks overlapping repair jobs. The sampler also requires two running repair sessions and two Codex processes in the desktop process tree in a single sample. The same 100 MiB idle mean and 200 MiB spike gates apply after workers exit. Each invocation starts a new round and can consume more provider allowance.

#### Checking Windows provisioning before spending allowance

On Windows the live panel driver omits `CODEX_WINDOWS_REGISTERED_CORE` from its test process. In a shell launched inside Codex Desktop, the standalone CLI reported that the provisioning service was unavailable whenever it inherited that registration. This change is limited to the panel fixture and leaves the parent shell, installed CLIs, permissions and approval settings intact.

From a standalone PowerShell session in a disposable Git checkout, use the installed CLI's [Windows sandbox diagnostic](https://developers.openai.com/codex/windows/) to check command startup without a model call. This command leaves the selected Windows sandbox implementation unchanged.

```powershell
codex sandbox --include-managed-config --permission-profile :workspace -- cmd.exe /d /c echo PRISM_OK
$LASTEXITCODE
```

Expect `PRISM_OK` and exit code zero. Startup alone does not prove that file writes will work. A Codex request to retry a file edit outside the sandbox is a separate decision from Prism's approval of the proposed repair. The live driver stops on such a request. Check the failed command and checkout before retrying.

On Windows, each writable Codex app server gets a temporary folder under the Prism profile for `TEMP`, `TMP` and `TMPDIR`. This is separate from `PRISM_SCRATCH`. Before opening or resuming a writable thread, Prism runs a fixed `cmd.exe /d /c exit 0` through the same server's sandboxed `command/exec`. Only this setup step runs one worker at a time within a Prism process. Reviewers skip it. A failed setup stops the turn before sending the task. Prism does not retry edits or approve requests automatically.

### Multi-file stress cases

Append `-Stress` to the live review command above to seed a five-file CommonJS project. The reviewers get the same criteria covering carton arithmetic, overnight shifts and a high-severity hold on queue ordering. Add `-Opposed` to replace that hold with a low-severity disagreement. The controlled variant assigns opposite recommendations on queue ordering and requires both decisions from distinct real replies. It tests prescribed disagreement and uses common remedy names for the other two changes. It does not measure natural provider preferences. Each invocation uses a new profile and spends live allowance.

The fixture compares saved decisions with each original response. Only the queue policy should require approval in the synthesis packet. The planner must retain that proposal unchanged for approval while the two agreed repairs run in parallel in separate worktrees. The disputed file must stay untouched. The sampler and idle thresholds are the same as for the label case. The offline Rust tests in `review::panel::tests` also exercise competing proposals for the same files, including indirect overlaps.

The opposed case accepts a planner that proposes FIFO or LIFO despite disagreement. The test requires Prism to flag the dispute, hide the interpretation by default and retain the proposal unapproved. The standard live driver stops on a CLI approval request. It does not grant edit permissions or resume an interrupted panel. See [Phase 4L results](../../VALIDATION.md#phase-4l-reviewer-decisions) for the staged Windows run.

For an independent behavioral check, inspect the generated code first. Identify the three worktrees in the printed run's `state.json`. Use the paths under `wt` corresponding to the author and to the jobs with `carton.cjs` and `clock.cjs` in `fix_paths`. Only run this command on a trusted, inspected fixture. It loads the generated modules.

```powershell
$check = (Resolve-Path tests/live/panel-check.cjs).Path
node --permission "--allow-fs-read=$check" "--allow-fs-read=$author" "--allow-fs-read=$packing" "--allow-fs-read=$times" $check $author $packing $times
```

The checker reproduces both original defects, tests the repaired modules over 16,416 packing inputs and 8,641 signed minutes with nine window shapes, and verifies each sibling still reproduces the unrelated defect.

## Phase 4J recovered file retention

Use the same setup as Phase 4I. Run `./tests/live/acceptance.ps1 -Case file_expiry_ui` offline or `./tests/live/acceptance.ps1 -Case file_expiry -Live` for four GPT-6 Luna workers. Both cases first exercise Phase 4I, including restoration of all eight files. They move the four build outputs into recovery again, verify early protection, and backdate only disposable test records. Each workspace type covers an automatic deletion and a cancelled then confirmed manual deletion. The memory gate waits for four deleted copies and four restored temporary tests. The driver verifies unrelated content, staged and unstaged edits, restored tests and scratch files.

## Phase 4I automatic file recovery

Use an instrumented Blood window. The offline run launches four local workers and supplies synthetic file-add events. The live case needs the same installed build tools as Phase 4H and uses four GPT-6 Luna turns. Both use a new disposable profile and two worktrees plus two ordinary folders.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case auto_files_ui
./tests/live/acceptance.ps1 -Case auto_files -Live
```

The driver cancels setup, enables exact edits, turns the setting off and then enrolls the three projects for edits and builds. It snapshots all eight files before acceptance, exercises verified acceptance with private scratch automation both on and off, and requires automatic moves without per-file clicks. It checks the saved recovery records and restores each file byte-for-byte. Repeating the acceptance hook must leave restored files in place. Review approvals and scratch probes come from the fixture. The live memory gate starts after recovery finishes.

## Phase 4H build reports

Use Windows with Node, the repository's `npm ci` dependencies, .NET SDK 8 or newer, CMake and Ninja. Add the CMake and Ninja directories from Visual Studio to the current shell's PATH if needed. The tests use installed tools and an empty NuGet source list. The CMake fixture uses a Ninja custom target to package a small data file.

```powershell
$env:Path = "$PWD/node_modules/@esbuild/win32-x64;$PWD/node_modules/.bin;$env:Path"
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline source_tests
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline parallel_toolchains -- --ignored --nocapture
./desktop/build.ps1 -Fixture -UIOnly
# Optional. Uses four GPT-6 Luna turns.
./tests/live/acceptance.ps1 -Case toolchains -Live
```

The offline integration test runs four concurrent builds twice, swapping worktrees and ordinary folders. The desktop case runs esbuild and tsc in Git worktrees, plus dotnet and CMake in separate ordinary folders. It requires a matching report per build and an exact Codex edit per temporary test. Prepared tasks, private scratch probes and simulated Git review approvals isolate recovery from planning and review. Idle sampling starts after all eight files have been returned.

## Phase 4G compiler and vendor evidence

Run the local Rust tests filtered by `source_tests` for four parallel real builds, Cargo reports and synthetic vendor events. The optional desktop case requires rustc on PATH and signed-in Codex, Claude Code and Antigravity CLIs with remaining usage. It runs two GPT-6 Luna builds, one Claude Haiku task and one Gemini Helium Low task. Luna uses a Git worktree and an ordinary folder. Claude uses a second worktree and Gemini a second folder. The driver checks reported paths separately from byte matches, then exercises the same recovery and memory gates as 4F. Git review decisions and scratch probes are fixtures.

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --locked source_tests
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case sources -Live
```

The live case expects Luna to use apply_patch followed by a separate compiler call. A combined shell command is intentionally insufficient. Check the saved task chat before retrying a failed assertion because another live run consumes usage.

## Phase 4F ownership

The four-worker project recovery test now has two additional modes. Both create identical relative names across two Git worktrees and two ordinary folders. The offline case requires all eight declarations to remain unconfirmed. The live case checks that the declarations exist before edits complete, then requires a structured Codex add and matching file contents for every output. It verifies cancellation, move, return and sibling integrity before measuring the idle window. Scratch probes and Git review decisions come from the fixture.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case ownership_ui
# Optional, uses four GPT-6 Luna turns
./tests/live/acceptance.ps1 -Case ownership -Live
```

## Phase 4E project file recovery

The native fixture creates two isolated Git worktrees and two ordinary folders. Each worker writes a deliverable, a disposable text object probe and a temporary test using identical paths across projects. The test repository ignores only the disposable paths through its local fixture exclusions. The driver provides private scratch probes and simulated Git review records. It cancels moves, confirms each file separately, checks persisted recovery, then verifies all eight restored files and sibling results. Only then does idle measurement start.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case project_files_ui
# Optional, uses four short GPT-6 Luna turns
./tests/live/acceptance.ps1 -Case project_files -Live
```

## Phase 4D retention

Use a disposable profile on Windows with the same setup as 4C. The additional steps re-quarantine the restored probes, exercise the settings shortcut and verify that deletion is unavailable before the deadline. Only the fixture timestamps advance by seven days. Each workspace type covers a cancelled deletion, a confirmed permanent deletion and an automatic deletion. An unrelated folder inside quarantine must survive. The live memory gate starts after all four probes are reclaimed.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case retention_ui
# Optional, uses four short GPT-6 Luna turns
./tests/live/acceptance.ps1 -Case retention -Live
```

## Phase 4C reversible cleanup

Run from PowerShell 7 on Windows. Both cases use a new profile with two worktrees and two ordinary folders. The offline workers are local PowerShell processes. The live workers are four GPT-6 Luna edits on the installed Codex CLI. The live fixture supplies private probes so it never asks Codex to write outside the workspace. Both cases simulate the independent review records. Use the separate verification case below to test a live reviewer.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case cleanup_ui
# Optional, uses four short Codex turns
./tests/live/acceptance.ps1 -Case cleanup -Live
```

The desktop checks automatic and confirmed moves, journal persistence, byte-for-byte restore and unchanged sibling files. The live sampler requires four overlapping workers. The 15-second settling period starts only after all four restores and worker exit. The next minute must average at most 100 MiB with no sample at or over 200 MiB. Dedicated QA profiles, worktrees, samples and screenshots remain under `%LOCALAPPDATA%\PrismHybridQA`.

## Phase 4B verified completion

Use PowerShell 7 with Git and Node 22 installed. The offline case drives the native window in a disposable profile. It runs a failing Node test, corrects the fixture, proves acceptance is still blocked after a passing test, simulates an independent response without starting a provider and records approval. The live case uses one GPT-6 Luna edit and one read-only Haiku review. It consumes allowance and enforces the same 100 MiB idle mean and 200 MiB spike limits.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case completion_ui
# Optional, consumes provider allowance
./tests/live/acceptance.ps1 -Case verification -Live
```

The harness supplies and commits the test. Only this fixture records approval from a PASS verdict. Production requires an explicit user decision. Both cases leave their QA profile and worktrees under `%LOCALAPPDATA%\PrismHybridQA`.

## Phase 4A cleanup preview

Use PowerShell 7 from the repository root. The offline case runs four local check processes across two worktrees and two separate plain folders. It also tests the Blood report controls. The live case runs four short GPT-6 Luna assignments through the installed Codex CLI and enforces the post-load idle gate. It uses subscription allowance and requires explicit opt-in.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
./tests/live/acceptance.ps1 -Case artifact_ui
# Optional live run
./tests/live/acceptance.ps1 -Case observation -Live
```

The tests keep their dedicated QA profile, adjacent folder fixtures, screenshots and any load samples under `%LOCALAPPDATA%\PrismHybridQA`. They leave the normal profile alone.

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

## Cross-provider checks in the native window

These opt-in tests use the Blood fixture window and a release-optimized Rust test host. The driver sends a rendered event to Blood and checks its reply before calling the desktop actions. Each run creates a disposable Git checkout with staged, private and untracked files under `%LOCALAPPDATA%\PrismHybridQA\<run-id>`. No production profile is opened. The tests leave their logs and worktrees available locally. The live test requires a standalone terminal, installed CLIs with working logins, and personal permission to use each provider.

```powershell
./desktop/build.ps1 -Fixture -UIOnly
npm run kev
./tests/live/acceptance.ps1 -Case routing -Engine $cpu -Weights $small -Kev $kev
./tests/live/acceptance.ps1 -Case profiles -Engine $cpu -Weights $small -SecondWeights $large
./tests/live/acceptance.ps1 -Case local -Engine $vulkan -Weights $large
./tests/live/acceptance.ps1 -Case capability_check -Engine $vulkan -Weights $large
./tests/live/acceptance.ps1 -Case memory
./tests/live/acceptance.ps1 -Case phase3
./tests/live/acceptance.ps1 -Case local_review -Engine $vulkan -Weights $large
./tests/live/acceptance.ps1 -Case blind_review -Live
./tests/live/acceptance.ps1 -Case hosted -Live
```

Set `$cpu` and `$vulkan` to trusted absolute paths to the desired llama-server.exe builds. The first file in the profiles case runs the turn. Set `$small` and `$large` to two different GGUF files and `$kev` to the verified Kev directory. Run one case at a time for standalone latency measurements. Leave the window open until the script exits. The local cases still need the official Codex CLI installed. No hosted Codex model is used for these local cases.

- **memory** uses a prepared plan without calling any CLI model. It exercises multibyte draft overflow, persistence, preview, attaching and detaching, then applies the UI-only idle gate.
- **phase3** uses a real disposable Git worktree and a suspended scheduler. It drives Tab, Ctrl+K, Escape, focus restoration, Ctrl+Shift+P, search and Enter. It checks stale inline notes, packet selection, queueing, a simulated verdict, feedback and the unchanged source checkout.
- **local_review** sends a synthetic patch to the chosen local GGUF using the official Codex read-only adapter. The test checks for a separate clean worktree, text response and no tool activity. The reviewer is the only live model.
- **capability_check** runs the real local challenge and verifies the saved pass or failure agrees with the native window. The test harness can pass when a model correctly remains manual-only. Check the printed capability result separately. The sampler counts the private test worker while the engine is present.

For repeated challenges use a standalone terminal. The opt-in diagnostic uses isolated repositories, prints synthetic command events and fails if any trial fails. It does not qualify your personal profile.

```powershell
$env:PRISM_LLAMA = (Resolve-Path $vulkan).Path
$env:PRISM_GGUF = (Resolve-Path $large).Path
$env:PRISM_TRIALS = '3'
cargo test --release --manifest-path src-tauri/Cargo.toml --offline --locked --bin prism native::capability::diagnostic -- --ignored --exact --nocapture
```

- **routing** uses a simulated capability pass in the isolated test profile and runs the CPU sidecar on a mixed batch using fixture capacities. It checks four predictions, explicit rule precedence and rejection of exhausted destinations. It never approves workers.
- **profiles** selects two local models, starts a short reply and changes the selected profile during execution. It verifies the original route and saved selection independently.
- **local** checks an actual file edit, a single completed shell or edit event, follow-up recall, session identity and Git isolation. It will fail if the model cannot perform the task. A six-minute prefill can be insufficient on CPU. The current test bounds each turn at ten minutes.
- **blind_review** spends allowance for three real authors, three read-only reviews and a single approved inline follow-up. It uses a prepared plan, one synthetic Shared Memory attachment, three distinct untracked edits and an unselected file in each checkout. GPT-6 Luna reviews Haiku, and Haiku reviews both Gemini and Luna. The driver checks the actual saved prompts and responses, verdict persistence, branch and session isolation, clean reviewer checkouts, feedback content and outdated status after revision. Gemini can only author work in this test.
- **hosted** spends allowance on a tiny fruit edit and one continuation per provider. It uses an explicit synthetic plan, Claude Haiku 5.5, Gemini Helium Low and GPT-6 Luna at low effort for Codex. The harness simulates two exhausted windows after the verified first turn. It checks the later reset, persistence, fresh official CLI allowance checks, single resumption, matching session IDs and unchanged branches. It never exhausts real limits on purpose. If a run stopped after the initial edits and before scheduling, `-ContinueHosted <run-id>` rechecks the three existing outputs before testing the continuations. Already-resumed logs fail the one-turn precondition. Resuming requires the same three models.

The PowerShell runner opts these two live cases into the Rust `economy-tests` feature. This selection is scoped to test binaries. The regular desktop retains its own destinations. Usage must confirm each requested model before dispatch. Run `cargo test --locked --manifest-path src-tauri/Cargo.toml --features economy-tests` to exercise the same routing and allowance guards offline.

The sampler separates Prism, CLI and inference processes. The hosted report requires three jobs in flight including preflight, and shows observed worker overlaps. The original four-worker test still requires one, two and four simultaneous workers. Both reports enforce the 100 MiB private working set mean and 200 MiB peak limit during seconds 15–75 after process exit. A passing memory report alone does not establish task success.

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
