# Prism validation

## Phase 4O offline project verification

The [Windows procedure](tests/live/README.md#phase-4o-offline-project-checks-and-combination) separates checks run by the Rust host from tests that open the instrumented Blood window. These results are local. The Windows 2022 and Windows 2025 CI targets remain configured. No remote CI result is claimed.

### Observed without a window

On the Windows x64 checkout based on `b9a20d0`, the release build and instrumented Blood build succeeded with cached dependencies. The focused Orchard regression passed in 173.91 seconds under concurrent load. It used the worker completion trigger and two real Node invocations in separate private directories. A deliberately unavailable fixture flag made the first run fail. A manual retry with the flag available passed on the same worker commit. The regression checked that the failure blocked completion before retry and compared the branch names, revisions, index entries, file bytes and saved jobs, including a previously accepted job. This exercise starts with synthetic completed work and calls no provider.

The deterministic Windows sampler test reproduced a queued verification batch being counted as idle when there was no child process. It passed after adding the batch check to integration sampling. The marker-based report tests cover invalid traces and the strict idle threshold.

### Earlier adapter measurements

These are individual checks on disposable snapshots during development. The harness used the actual discovery and execution adapters with synthetic patch metadata. Timings include the runner's preparation and checks. They do not measure an end-to-end desktop session.

| Check | Source | Elapsed | Observation |
| --- | --- | ---: | --- |
| Rust formatting | `f1e0ed7` | 7.625 s | Passed |
| Rust check with test targets | `f1e0ed7` | 127.934 s | Compiled only, retained private output |
| Node memory report tests | `f1e0ed7` | 11.529 s | 9 passed |
| Windows sampler test | `f1e0ed7` | 3.714 s | Passed before the new batch case |
| Blood package check | `f1e0ed7` | 17.685 s | Passed offline |
| Native UI-only build | `f1e0ed7` | 41.132 s | Linked from cached packages without launch |
| Publication Cargo suite | `ba7779b` | 837.831 s | Cold private target, 336 passed, 0 failed, 40 ignored |

The publication suite used locked, offline Cargo. Cleanup retained uncertain output. Stable Rust summaries establish a positive execution count but may lack individual test identities. The separate cached framework exercise used Vitest 3.2.4 and Playwright 1.66.1 with offline npm preparation and two files each. A missing browser produced a setup result. Jest lacked a cached package and had synthetic report coverage only.

### Observed in the Windows release desktop

On 1 January 2027 all four cases passed on the local Windows x64 release host with the instrumented Blood window. Each ran outside the sandbox in a fresh disposable offline profile with zero provider sends. At `5a45f3a`, `panel_ui` took 15.16 s, `panel_idle` 104.60 s and `integration_ui` 860.51 s. At `b756edd`, `integration_idle` took 452.45 s.

The integration cases used synthetic reviews and worker edits, real Git worktrees and Node tests, a disposable bare remote and a simulated GitHub CLI. Alongside the two-fix partial result and four-fix failure, Orchard exercised automatic verification on a clean worker checkout while the project's root checkout held private staged and unstaged edits. The driver verified that the first check failed and the open preview expired. Before restart, it closed and reopened the drawer and checked that the unsent diagnostic draft was intact. It then verified that a queued retry paused on restart, cancelled that request and ran a fresh retry that passed on the same commit. Protected review left the worker ready for explicit acceptance. The fixture compared branch names, revisions, index entries, file bytes and saved jobs, including the previously accepted task.

The run at `42c3401` exposed a duplicate warning, an internal root label and incorrect singular wording. After fixes at `5a45f3a`, the seven verification captures showed the trust prompt, failure in light and dark themes, unsent draft, protected change decision, passing result and recent runs. Both failure views at 1000 × 660 showed one actionable warning and the readable command `node --test label.test.cjs`. The driver used simulated Tab and Enter for **Recent runs**, Escape for drawers and scripted button messages for other verification actions. Physical key mapping and screen readers were outside this exercise.

| Offline case | Idle samples | Idle mean (MiB) | Idle peak (MiB) | Largest idle gap | Trace samples | Trace mean (MiB) | Trace peak (MiB) | Largest trace gap |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `panel_idle` | 82 | 64.299 | 66.871 | 0.937 s | 140 | 64.871 | 74.891 | 1.004 s |
| `integration_idle` | 108 | 64.970 | 65.004 | 0.628 s | 782 | 66.964 | 89.047 | 1.388 s |

The panel gate starts from the first sample without provider work and included brief Git activity. The integration gate allowed 15 seconds to settle after verification and cleanup, then measured a full minute against a minimum of 30 samples, a mean below 100 MiB and every sample below 200 MiB. The Rust host, Blood UI and console accounted for the entire integration idle working set. Two Node processes contributed to the active peak. All 461 panel and 3,651 integration process records matched the aggregate private bytes and process counts by timestamp. Neither trace contained an engine or provider sample. The integration trace showed no activity from its marker onward and stayed within the three-second gap limit. Sampling can miss processes between observations.

At `5a45f3a`, the integration report rejected a host-only row 85.109 seconds after the marker during normal shutdown. The failed trace was preserved without edits. At `b756edd`, the fixture kept the window open until the sampler saved its final snapshot and acknowledged its timestamp. The fresh run passed the same report and its acknowledgment matched the last row at +85.441 seconds. The separate 15-second acknowledgment timeout path was not exercised.

At `8248688`, the UI displayed the root as `project root (./)` to distinguish it from a folder named `project root`. A fresh disposable `integration_idle` run passed in 482.36 s. Its 105 idle samples averaged 65.162 MiB, peaked at 65.207 MiB and had a largest gap of 0.689 s. Across all 813 samples, the peak was 87.281 MiB and the largest gap was 2.589 s. All 3,812 process records matched the aggregate samples. The trace showed zero provider samples and no activity from the marker onward. The acknowledgment matched the final timestamp at +85.405 s.

## Phase 4N offline combination

The [Windows fixtures](tests/live/README.md#phase-4n-offline-combination) ran on 31 December 2026 with Prism 0.1.0, PowerShell 7.7.0, Git 2.48.1.windows.1, Rust and Cargo 1.101.0, Node 22.14.0 and Blood 0.0.27 (UI dependency `635fdfc3`). Both the release desktop and instrumented Blood window built. The four named tests (`panel_ui`, `panel_idle`, `integration_ui` and `integration_idle`) passed. Each used one release Rust test host and its own disposable profile. The integration cases enabled `economy-tests` with a zero-send budget. The fixtures ran locally without provider access, model inference or GitHub authentication.

The two-fix case preserved a different staged version in the Qwen worker and took its working file into the combined commit. One real Node test passed. The held third finding stayed open and the result was partial. Explicit local-only policy hid publication even with the same passing evidence. With separate sharing approval, the fixture pushed one candidate branch to a local bare repository. It lost the response and forced a save failure. After reopening the saved database and window, a simulated target change blocked the draft. After restoring that target, the simulated GitHub CLI created a draft before cancellation. A second restart and two checks found that same draft. There was no duplicate push or draft request.

The four-fix local-only case produced a clean merge but failed the Node contract with exit 1. The UI showed no publication action. It paged a 228,000-byte worker file in a frame smaller than 32 KiB. Closing the view cleared its owner and patch text before sampling. This checks view lifetime and subsequent process memory, without tracking individual allocations. Both cases compared source branches, HEADs, index entries, fixture files and saved jobs before and after.

The final `integration_idle` run repeated the workflow with the same UI binary across both restarts. At 1920 × 720 logical points, Page Down scrolled the review. Escape restored focus, scroll and unfinished text after opening the chooser. Page Up brought the chooser back into view. Tab and Enter opened it again. The driver then activated preview, **Combine locally** and **Cancel** by keyboard at 1160 × 720 in dark mode and 1000 × 660 in light mode. Other actions, including final approvals, used scripted button messages. These checks do not cover physical keyboard mapping or a screen reader.

Rejecting pre-push and pre-receive hooks blocked separate control pushes in disposable repositories. Neither ran in the measured fixture with global settings and templates isolated. The subsequent isolation change for direct Rust tests passed both dedicated hook cases under the same rejecting settings. Those cases use controlled hooks to test cancellation and rejection.

| Offline case | Idle samples | Mean | Maximum | Largest idle gap | Largest trace gap | Whole-run peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `panel_idle` | 65 | 64.74 MiB | 67.67 MiB | 1.099 s | 1.311 s | 74.80 MiB |
| `integration_idle` | 109 | 64.750 MiB | 64.754 MiB | 0.666 s | 1.738 s | 89.57 MiB |

The integration host wrote a UTC marker after the last Git, test and simulated publication work. The 60-second gate began 15 seconds later. The private working set included the Rust host, Blood window and its console. Their means were 2.741, 61.044 and 0.965 MiB respectively. The combined mean was 0.55 MiB above the 64.2 MiB Phase 4M live reference, below the strict 100 MiB limit. Different workloads can vary. The 2,896 process records matched all 628 aggregate samples. The 89.57 MiB peak during project testing included two Node processes using 23.44 MiB together. No interpolation was used. Sampling can miss short-lived processes.

The older panel gate still starts from the first sample without provider work and can include final Git activity. Its peak included Git and console processes. The integration gate rejects any observed extra child or pending operation from the marker onward, any observed provider or engine, a gap over three seconds or a 200 MiB idle sample.

## Phase 4M review recovery and Vellum

Windows x64, Codex CLI 0.180.0, Git 2.48.1, Rust 1.94 and a release build of Prism. [Live test instructions](tests/live/README.md) are separate from credential-free CI.

### Follow-up investigation

The original 2,038.3 MiB sample occurred at 02:33:21 UTC, after Haiku's answer at 02:33:18 and before Gemini's prompt at 02:33:36. The Qwen prompt arrived at 02:34:01. The sample had no CLI or engine working set. Among 42 older QA traces inspected, only one had an app-group peak above 600 MiB.

The old Windows sampler trusted a numeric parent PID after Windows had reassigned it. A system snapshot contained two parent links where the supposed child was older than its current parent. In a deterministic test, a 65 MiB host and UI inherited an unrelated 1,900 MiB parent and 73 MiB child in the measurement. The old sampler reported 2,038 MiB and the corrected sampler reported 65 MiB. A separate simulated 2,108 MiB app peak remained visible. This reproduces a measurement defect. The original aggregate-only CSV cannot prove what allocated those bytes.

The sampler now checks process start times, tracks surviving descendants by identity, and saves per-process memory counters. The live recovery gate covers the entire app trace, including intervals between workers. It rejects app peaks of 200 MiB or more and gaps over three seconds. The existing all-process 100 MiB idle mean remains in force. Sampling can miss a process that starts and exits between observations.

The old Qwen transcript contained a newline inside one assistant entry immediately after `BALLOT`. The new review prompt illustrates the required first line with a neutral placeholder per path and separates the requested body format. The parser still rejects split markers, invalid keys, copied placeholders and incomplete ballots. The original saved review remained unresolved when replayed with no new sends. Two local probes produced correct ballots but returned JSON objects in the body. The spelling fixture now illustrates the requested plain-text format using an unrelated file. The expected decisions and correction lines remain unchanged.

### Full reruns

Qwen passed the local-only test with both exact correction lines. The first fresh four-model test then passed its application checks in 405.11 seconds. All four ballots were valid, four replies recovered and Luna combined the review once. The app group peaked at 75.1 MiB. Idle averaged 63.9 MiB across 61 samples. **The full memory check failed** because a 3.78-second gap occurred during Qwen inference. The host and UI lifetime peaks did not change across that interval. No samples were interpolated.

Recovery tests now read Windows process performance counters directly when available. On this machine, four CIM queries took 496–673 ms each. Three direct reads after warmup took 72–98 ms each. The runner warms up the counter before starting the desktop, with CIM as a fallback. The three-second limit, peak limits and idle target are unchanged.

The second fresh live round **passed in 373.51 seconds**. Four real reviews (GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low, Qwen3 4B Q4_K_M) each had a valid one-line ballot and both expected plain-text corrections. All four original replies were restored across five window and scheduler restarts. Each round recorded four reviewer sends and one Luna synthesis, with zero duplicates within a round. The local probes made no hosted requests. Both live rounds stopped at **Awaiting commit**.

| Direct Windows counter trace | Samples | Maximum gap | App peak | Idle mean | Idle peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| Entire second run | 559 | 1.17 s | 74.6 MiB | 64.2 MiB | 66.0 MiB |
| Independent overlapping trace from before local inference through idle | 379 | 0.94 s | 68.1 MiB | 64.2 MiB | 65.9 MiB |

The full trace timestamped each processed process snapshot. The second trace used the final Windows counter capture timestamps and separate output files. All aggregate samples reconciled with 3,345 and 2,376 per-process records respectively. The full idle minute included 93 samples. The Haiku-to-Gemini interval peaked at 67.9 MiB across 35 samples. The independently measured lifetime resident high-water marks, including shared pages, were at most 13.9 MiB for the Rust host and 125.7 MiB for any Blood window. The local inference engine group peaked separately at 5,347.2 MiB while active.

### Original interrupted requests

On Windows, the disposable live fixture made four individual review requests and one GPT-6 Luna synthesis. Each reviewer caught both spelling errors. The driver capped sends by job ID, closed the Blood window and dropped its host after each reply, restored the database revision from just before the answer was recorded, then rebuilt the scheduler and window in the same test process. It compared original session IDs, transcript bytes and decisions after each recovery. The fifth restart had four answered jobs and only synthesis queued. No completed reviewer was called again. This simulated a lost final database write. It did not kill a provider mid-request or test a power failure.

| Reviewer | Saved reply restored | Decisions used for automatic approval |
| --- | --- | --- |
| GPT-6 Luna | Yes | Two valid decisions, advisory as the author's publisher |
| Claude Haiku 5.5 | Yes | Two valid decisions |
| Gemini Helium Low | Yes | Two valid decisions |
| Local Qwen3 4B Q4_K_M | Yes | None. Its JSON array started on a separate line after `BALLOT`. |

The paid run stopped at the test's strict ballot assertion after synthesis, before its idle minute. Prism left the invalid ballot empty. The planner described agreement, but both files required approval. The new `panel_saved` fixture verified these same outputs with a zero-send budget. The application ballot grammar and ordinary live repair test remain strict. Recovery testing did not launch repair jobs.

The live process sampler reported one **2,038.3 MiB** app-group sample between **65.1** and **66.4 MiB** during a restart. The process count doubled from six to twelve. The aggregate log cannot attribute the spike to a specific process. Every other app-group sample was at most **74.8 MiB**. Separate CLI and local inference processes peaked at **167.3 MiB** and **5,347.6 MiB**, respectively. These are workload measurements. The incomplete live trace cannot establish the idle target.

### Windows regression checks

The live run preceded the final shutdown, stale-state and chat detail fixes. The updated native fixtures cover clean shutdown while checking usage and starting the CLI, explicit stops, saved synthesis, ambiguous sends, retry confirmation, cancellation, changed settings and patches, delayed wake with an existing transcript, pending updates and folding completed tool calls. The native `panel_ui` exercise also verified that a disputed fix remained held until confirmation.

The Windows release binaries built successfully. At `1c67dda`, the default Rust suite passed 186 tests with 37 opt-in tests ignored. The economy configuration passed 191 with 42 ignored. All seven memory report tests, formatting and whitespace checks passed. The two suites overlap.

| Release fixture | Idle samples | Mean private working set | Peak |
| --- | ---: | ---: | ---: |
| Saved real four-model review, zero new sends | 61 | 63.2 MiB | 63.3 MiB |
| Native review through commit with synthetic replies | 45 | 64.6 MiB | 67.2 MiB |

Both cleared the 100 MiB idle mean target and the 200 MiB spike limit. The report discards the first 15 seconds, then measures a full minute in the open window. These separate offline measurements do not include a live engine or hosted CLI.

## Phase 4L reviewer decisions

### Windows startup and cleanup follow-up

The four-model release test passed in **298.12 seconds** with the new startup procedure at `707532e`. GPT-6 Luna, Gemini Helium Low and qualified local Qwen3 4B Q4_K_M returned FIFO in the controlled dispute. Claude Haiku 5.5 returned LIFO. The disputed change remained proposed and unapproved. After the matching commit, two Luna workers completed five commands and two edits across separate worktrees. There were no retries, approval prompts or failed actions. The sampler recorded 39 overlapping samples spanning 33.7 seconds. The original checkout and disputed file remained unchanged.

After inspecting both two-file diffs, I ran the independent behavior checks. The seeded modules failed 52,913 checks. The repairs passed **119,242 of 119,242**. Peak process-tree memory including local inference was 5,562.0 MiB. The desktop averaged 65.7 MiB during parallel repairs. Without restarting, the process tree averaged and peaked at **65.3 MiB idle** across 74 samples in the measured minute after 15 seconds of settling.

The later cancellation fix at `bb869cd` was tested offline. It keeps the startup lock until the app server is stopped on unconfirmed setup. The offline tests check both lock ownership during shutdown and release before opening a successful thread. The default Rust suite passed 170 tests (37 ignored), the economy suite passed 175 (41 ignored), and the seven report tests passed. The project refusal and open-reader tests also passed 80 paired runs across six processes during live review. The webview built successfully. Two Edge runs timed out on the first page load during release builds. All eight tests passed with the same 60-second timeout after the release compilers finished.

The Windows release host built at `bb869cd`. The native approval fixture passed again, including cancellation and explicit confirmation. A separate native idle run on this revision averaged and peaked at **64.3 MiB** over 86 samples. The four-model test above predates the shutdown correction. No additional paid turns were used to test cancellation.

#### Controlled diagnosis

I reproduced Windows access denied (error 5) on 2 of 16 simultaneous first writes in disposable Git worktrees. Both creating a file and editing an existing one failed. Waiting 300 ms and repeating inside the same command still failed. All 10 sequential writes succeeded. A separate managed-profile run also reproduced the denial before a later pair timed out.

I then tested the [official app-server command interface](https://developers.openai.com/codex/app-server/) without calling a model. Each worktree had its own app-server process. I checked both write operations and the original checkout after each pair.

| Startup order | Temp directory | Successful workers |
| --- | --- | ---: |
| Concurrent first writes | Separate | 14 / 20 |
| Ordered sandbox preparation, parallel writes | Shared | 16 / 16 |
| Ordered sandbox preparation, parallel writes | Separate | 16 / 16 |
| Four workers per batch, each free to write as soon as prepared | Separate | 32 / 32 |

The shared-temp experiment exposed a second problem. A setup helper spent over 90 seconds in the step that grants sandbox access to the Windows temp directory. This occurred even with ordered startup. With per-process temp directories, the logs showed separate temporary write roots and the stall did not recur. These comparisons isolate a startup hazard on this machine with CLI 0.180.0. They do not identify the exact internal operation responsible for error 5.

The original cleanup assertion depended on a scratch file created and discarded during project test setup. The project tests now create only the baseline they use. All 13 refusal cases remain. The original error was lost, and 8,000 instrumented fixture runs did not reproduce it spontaneously. Holding a reader open during completion reproduced an empty seal with Windows sharing violation 32, one file and no skipped paths. A new regression checks that even after the reader closes, Prism refuses to move that unverified file. Test builds now record the underlying sealing error. Production cleanup rules are unchanged.

### Earlier uninterrupted Windows rerun

The release desktop passed `panel_live -Live -Stress -Opposed` in **305.4 seconds** with one fresh profile. There were no retries, resumed sessions, manual edit approvals or restarts. The four reviewers were GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low and the qualified local Qwen3 4B Q4_K_M with llama.cpp b13810 Vulkan. The sampler observed up to three reviewers running at once.

The controlled criteria assigned opposite queue policies. Haiku chose LIFO. Luna, Gemini and Qwen chose FIFO. Each recorded decision matched the original reply. Luna's plan recognized the disagreement, and Prism retained the low-severity proposal for `priority.cjs` unchanged and unapproved. The other four files had unanimous decisions.

After the matching commit, two Luna workers ran in separate worktrees with 50 simultaneous samples spanning 37.8 seconds. Between them they completed seven commands and two edits with no failed actions. Each changed only its assigned file pair. The author checkout and disputed file stayed untouched. After inspecting both diffs, we independently reproduced 52,913 failures on the seeded modules and **zero failures across 119,242 checks** on the repairs. Each sibling retained the other's original defect.

| Private working set | Result |
| --- | ---: |
| Peak active process tree including local inference | 5,504.3 MiB |
| Desktop mean during parallel repairs | 66.3 MiB |
| Idle mean / peak after all workers exited | **66.0 / 66.0 MiB** |

The desktop stayed open for 15 seconds of settling and 60 seconds of idle measurement. All 80 idle samples were below 100 MiB.

One offline cleanup test failed while the live panel was running. Its temporary fixture had an empty seal at `src-tauri/src/artifacts/cleanup/tests.rs:51`. The cause is unknown. All ten isolated repeats passed. After the panel exited, the full default Rust suite passed (164 passed, 37 ignored), as did the economy suite (169 passed, 41 ignored), seven reporting tests and formatting checks. The panel launcher also refused to run without explicit `-Live` consent.

### Windows runtime investigation

The installed standalone Codex CLI was 0.180.0. The desktop's separate bundled CLI reported 0.180.0-alpha.5.1. Prism used the standalone binary first on PATH. The Windows Codex sandbox service was running. In the earlier staged test, three command events failed at process creation with an unavailable app runtime provisioning service. Both later file-change requests asked to retry outside the sandbox. Those were [Codex file-change approvals](https://developers.openai.com/codex/app-server/), separate from the disputed review decision.

In a disposable checkout, a model-free `codex sandbox` read failed with the desktop environment. Removing the previous set of session and app bindings still failed. Omitting only `CODEX_WINDOWS_REGISTERED_CORE` from the child environment succeeded. Restoring it reproduced the error. The same result held with the managed `:workspace` profile. This isolates the inherited desktop registration on this installation. It does not establish that the Windows service itself was down or why the desktop registration was unusable in a child.

With the marker removed, both worktrees could read their own files. Ten of twelve first writes across six fresh pairs of worktrees succeeded. Two reported file access denied, a separate error from provisioning. On the first affected pair, both sequential writes and six more parallel writes passed. The original checkout stayed unchanged. The cause of the intermittent access denials remains unconfirmed.

The [live panel driver](tests/live/README.md#checking-windows-provisioning-before-spending-allowance) now omits only that registration for its child process. The production app, installed CLIs, provider settings and system environment are unchanged. Codex workers still use workspace-write with on-request approval. Reviewers remain read-only.

### Original staged run

Two Windows desktop runs sent a five-file synthetic patch to GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low and the qualified local Qwen3 4B Q4_K_M profile. The local engine was llama.cpp b13810 Vulkan. All four replies came from fresh reviewer sessions. Luna also planned the repairs.

The first run did not produce the intended split. All hosted reviewers favored FIFO. Qwen used different remedy keys on three files and misread parts of the patch. The planner answered as another reviewer and returned no tasks. Nothing launched. The planner request now separates the decisions from the response-format instructions. An offline regression verifies that unresolved positions stay visible even when the plan is empty.

The second run used explicit keys in the criteria to exercise a controlled dispute. Luna, Gemini and Qwen chose FIFO. Haiku chose LIFO. The saved decisions matched all four transcripts. Only `priority.cjs` required approval. The planner falsely claimed consensus and proposed a low-severity FIFO edit. The original fixture stopped before committing because it expected the planner itself to request a hold. The revised test checks the review evidence and actual dispatch independently of that claim.

After reopening the same disposable round, we checked the matching commit with the original proposal unchanged. Prism kept the FIFO proposal pending and unapproved, and launched two independent Luna jobs on separate branches. The planner's disputed summary was hidden by default. The two workers overlapped across 22 samples spanning 19.7 seconds, but neither edited files on that attempt because the Codex Windows command runner could not provision a process.

We resumed those two Luna sessions with the original file contents supplied. The first retry stopped at a Codex edit approval prompt. On the final retry we inspected and approved each exact patch once in its disposable checkout. Codex requested these edits outside its sandbox. No permission was granted for the disputed file. The resumed jobs overlapped in seven process samples. Each edited only its own two files, and the original checkout and sibling files stayed intact. The [behavioral checker](tests/live/panel-check.cjs) reproduced 52,913 failures in the original code and zero failures across 119,242 checks of the repairs. The FIFO proposal remained unchanged and unapproved.

This was a staged live test. Temporary test code reopened the saved round and drove the approval controls. The code was removed afterward. The four-reviewer stage peaked at 5,588.2 MiB including local inference. After the final repairs the window stayed open for 15 seconds of settling and one idle minute. The process tree averaged **89.0 MiB** of private working set across 61 idle samples, peaking at **115.0 MiB**. Sixteen samples reached or exceeded 100 MiB. This passed the 100 MiB mean and 200 MiB spike gates. It does not demonstrate a continuous ceiling of 100 MiB or a fully unattended run.

The offline desktop fixture delivered three replies out of order. A low-risk disputed repair remained pending after the first click and cancellation, then queued once after explicit confirmation. Stale confirmation and changed decision records failed validation. A separate unanimous round with provider launches disabled averaged **65.0 MiB** of idle private working set across 46 samples, peaking at **67.7 MiB**.

These are controlled routing and approval tests. Agreement on keys cannot establish whether a suggested repair is semantically correct. See [the Windows test instructions](tests/live/README.md).

## Phase 4K multi-model review

### Five-file stress test

GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low and the qualified local Qwen3 4B Q4_K_M reviewed the same seeded patch in each of two live rounds. Luna combined duplicate reports and waited for the reviewed commit. Two Luna workers then fixed carton counts and overnight time windows in parallel, each in a separate Git worktree. Each changed exactly its assigned pair of modules. The disputed queue policy remained unchanged and pending approval in both rounds.

| Live round | Simultaneous repair samples | Desktop idle mean / peak | Active process tree peak |
| --- | --- | --- | --- |
| Free choice, uninterrupted | 40 over 26.0 s | 67.7 / 67.7 MiB | 5,598.3 MiB |
| Assigned opposing votes, reopened before commit | 36 over 23.8 s | 64.0 / 64.0 MiB | 5,632.9 MiB |

The desktop stayed open after repairs for 15 seconds of settling and 60 seconds of idle measurement (91 and 90 samples respectively). Active peaks include local inference. The second fixture initially rejected a valid standalone vote because it omitted the filename. After correcting the assertion, the test reopened the saved round and checked the commit explicitly, preserving all four original responses. Only the first run measured the full sequence in one process.

After inspecting each diff, we ran the [behavioral checker](tests/live/panel-check.cjs). In each round the original modules failed 52,913 of 119,242 checks. The repaired modules passed all checks, while each sibling still reproduced the unrelated defect. The separate offline scheduler tests held all competing proposals across six orderings of an overlap chain. They also checked high-risk overlaps, contradicting edits to a single file, the four-fix limit and a late dependency.

**Review limitation.** In the controlled round Luna voted LIFO, Haiku and Gemini voted FIFO, and Qwen requested a decision without choosing a side. Luna's synthesis credited its own review with requesting a hold and incorrectly said Gemini omitted that request. Gemini explicitly requested human approval. The planner rejected Qwen's incomplete negative-minute correction. The prompt explicitly marked the dispute high severity, so this test does not establish that Prism can detect unmarked disagreements. See [reproduction instructions](tests/live/README.md).

### Live desktop check

The Windows economy build used the official Codex 0.180.0, Claude Code 2.1.358 and Antigravity 1.6.6 CLIs. The local reviewer used Qwen3 4B Q4_K_M with llama.cpp b13810 Vulkan. Prism rehashed the installed engine and model and matched the existing capability result. The author was a seeded two-file spelling patch in a disposable Git project. All review, planning and repair responses were live.

GPT-6 Luna, Claude Haiku 5.5, Gemini Helium Low and Qwen each reported both corrections. The same-provider Luna response and the local response with unknown publisher were advisory. The planner recognized the local model's Git path prefixes, grouped eight reports into two low-severity tasks and waited for a commit. Two Luna workers then edited separate files in separate worktrees at that commit. Each changed only its assigned file. The original patch, sibling files, staged and unstaged changes and private untracked file stayed intact.

In the first run, 17 process samples captured both repairs over 12.2 seconds. The desktop averaged 65.4 MiB during that overlap. With local inference active, the process tree peaked at 5,479.6 MiB. After exit, the still-open desktop averaged **65.0 MiB** across 90 idle samples, with a 65.0 MiB peak. The gate measures private working set over one minute following 15 seconds of settling. The case checks routing, duplicate handling and isolation on a small fixture. It does not establish review quality on arbitrary projects. See [live reproduction instructions](tests/live/README.md).

### Offline desktop checks

The offline Windows desktop test confirmed three reviewers, including an advisory reader from the author's provider, on a two-file Git change. The fixture supplied three replies in reverse order. Only the last reply unlocked the planner. The synthesis input retained both reports of the same issue and omitted a private decision. A simulated planner proposed two independent fixes. Neither queued before the commit. Both queued from the matching commit. A later edit failed the launch check.

With automatic commit detection enabled, the open desktop averaged **64.4 MiB** of idle private working set across 60 samples, peaking at **67.1 MiB**. This passed the 100 MiB mean target without a restart. The test set project capacity to zero. It measured the desktop with two queued jobs, without provider processes or active fixes.

The separate manual case exercised **Check commit**. Unit tests cover qualified local choices, provider exclusivity, expired or unavailable capacity, policy restrictions, same-publisher independence, settings changes, overlapping files, risk, dependencies and acceptance scope.

## Phase 4J recovery retention and task reviews

Four GPT-6 Luna workers ran concurrently. Prism restored all eight files byte-for-byte, then reclaimed **5,808 bytes** from four expired build copies. The automatic cases covered esbuild and .NET. The confirmed cases covered TypeScript and CMake. All four temporary tests stayed restored.

The open desktop averaged **66.3 MiB** of idle private working set over 89 samples, with a 66.3 MiB peak, without a restart. Sampling covered 60 seconds after 15 seconds of settling. Idle commit averaged 134.6 MiB and GPU allocations peaked at 55.8 MiB. Across 16 four-worker samples the desktop group averaged 65.7 MiB and the process tree averaged 498.8 MiB. Across the full load, the process tree peaked at 738.9 MiB across 34 processes. The desktop group includes helper processes outside the CLI and inference engine groups. The 100 MiB target applies to idle private working set.

The Windows desktop test uses two Git worktrees and two ordinary folders in a disposable profile. It repeats the Phase 4I restore checks before moving the four builds into recovery again. The test backdates the saved move and observation times in that profile. It leaves the system clock alone. Each workspace type exercises one automatic deletion and one cancelled then confirmed deletion. The test also checks early protection, opt-in changes, existing files, restored temporary tests, unregistered data, private scratch, and the original Git index and working copy.

The separate Windows filesystem tests hold sibling writers open through deletion. They check that automatic reclamation waits, a confirmed deletion stays within the selected task and overlapping folder work blocks deletion. Cases include case-insensitive duplicate keys, a stale confirmation after moving the same file again, same-size content changes, hard links, extra streams, open handles, occupied originals, stale approvals and interrupted deletion.

The live driver supplies review decisions and private scratch probes. It does not make paid planning or review calls. Separate tests inspect the planner, worker, follow-up and blind review messages, including the Superpowers planning guidance and Ponytail review criteria. They cannot establish how consistently a model follows those instructions.

## Phase 4I automatic recovery of project files

In a disposable desktop profile, the driver enabled **Edits and builds** in three projects. Four GPT-6 Luna workers ran concurrently. Two Git worktrees produced an esbuild bundle and TypeScript output. Two ordinary folders produced an MSBuild DLL and a CMake Ninja archive. Each worker also added a declared temporary test and a deliverable.

After the required checks and acceptance, Prism moved all four build outputs and four tests to recovery without individual move clicks. The driver read persisted records, compared saved files to their pre-acceptance bytes and restored every file from Project settings. It checked that a second acceptance notification left those files in place. The original Git checkout, deliverables, pre-existing folder files and sibling results stayed intact. Private scratch automation was on for two tasks and off for two.

After restoration, the open desktop averaged **65.8 MiB** of idle private working set across 80 samples, peaking at 65.9 MiB. Measurement covered the first minute after 15 seconds of settling, without restarting Prism. Idle commit averaged 134.2 MiB and GPU allocations peaked at 55.8 MiB, both measured separately. Across 17 four-worker samples, Prism averaged 64.4 MiB. The full process tree averaged 548.8 MiB and peaked at 824.1 MiB. The 100 MiB gate applies to idle private working set.

The first live attempt stopped before acceptance when the Codex PowerShell wrapper included `-NoProfile`. The bundle stayed unverified. The completed run used the standard wrapper. Offline regression tests checked both wrapper variants and rejected unknown flags. Live testing used two four-worker batches in total. The fixture supplied the batch, private scratch probes and simulated independent Git approvals. It did not test live planning or review.

An offline desktop test repeated the workflow using four local workers and synthetic file edits. Filesystem tests covered duplicate notifications, disabled and replaced policies, stale or absent claims, pending reviews and dependents, overlapping folders, tracked files, active sibling writers, collisions, partial success and restoration after reopening the profile. Project recovery never participates in automatic expiry.

## Phase 4H JavaScript, TypeScript, .NET and CMake

Four concurrent GPT-6 Luna workers ran in the open native desktop. JavaScript and TypeScript used separate worktrees in one Git repository. .NET and CMake used two ordinary folders. Prism matched all four new build outputs to tool reports and all four temporary tests to exact Codex file additions. The desktop driver checked cancellation, individual moves and persisted recovery, then restored all eight files byte-for-byte. Deliverables, sibling outputs, the original Git checkout and pre-existing folder probes stayed intact.

| Tool | Live output | Evidence |
| --- | --- | --- |
| esbuild 0.28.2 | JavaScript bundle | New output manifest and matching byte count |
| TypeScript 5.9.3 | Emitted JavaScript | Absolute path in the emitted-file list |
| .NET SDK 11.0.101 | Managed DLL | Successful MSBuild Build result with matching full path and identity |
| CMake 4.3.1 and Ninja 1.13.2 | Archive from a custom target | New Ninja log entry in a preconfigured build directory |

Prism averaged **66.0 MiB** idle private working set over 84 samples in the first minute after a 15-second settling period. Peak idle also rounded to 66.0 MiB. Idle commit averaged 134.8 MiB and GPU allocations peaked at 55.8 MiB, both measured separately. Across 16 samples with four workers, Prism averaged 63.9 MiB. The full process tree averaged 540.5 MiB and peaked at 884.6 MiB. The 100 MiB limit applies to idle private working set.

Two additional offline rounds ran the four tools concurrently and swapped workspace types so each tool was exercised both ways. The tests use real tool processes with synthetic command events. Cases include stale, overwritten and hard-linked reports, conflicting identities, wrong paths, changes after a command and failed commands.

The live desktop used prepared tasks and build inputs, private scratch probes and simulated Git review approvals. It did not call a planner or an independent reviewer. Project-local Windows shim recognition and skipping report reads for test-only declarations were added after the live run and checked offline. Matching a build report cannot exclude unrelated writes from outside Prism.

## Phase 4G compiler and vendor evidence

Four live workers overlapped in the native desktop. GPT-6 Luna compiled real Rust object files in one Git worktree and one ordinary folder. Claude Haiku 5.5 used the second worktree and Gemini Helium Low used the second ordinary folder. All four workers wrote a deliverable and a temporary test. The two vendor tasks also wrote build logs.

| Evidence in the successful run | Files | What was checked |
| --- | ---: | --- |
| Luna compiler reports | 2 | Standalone rustc command, output absent at start, reported artifact, successful exit and unchanged file |
| Luna file additions | 2 | Structured additions and exact bytes |
| Claude Code writes | 2 | Write request, matching successful result and exact bytes |
| Antigravity writes | 2 | Completed write step and matching path. No contents supplied |

The driver checked declarations before completion, distinct sessions, cancellation, individual recovery moves, persistence and byte-for-byte returns for all eight outputs. Sibling outputs and deliverables survived. The prepared task batch, private scratch probes and Git review approvals were fixtures. No extra live reviewers or planners ran. In an earlier attempt Luna used shell writes and combined one compilation with other commands. Prism left those outputs unconfirmed and the test stopped. The successful run explicitly requested separate tool calls.

The open desktop averaged **66.1 MiB** of private working set over 71 idle samples with all eight files restored. The peak also rounded to 66.1 MiB. Sampling covered 60 seconds after 15 seconds of settling. Committed memory averaged 134.6 MiB and GPU allocations peaked at 55.8 MiB, tracked separately. Across five four-worker samples Prism averaged 65.0 MiB and the whole process tree averaged 378.1 MiB. The 100 MiB gate applies only to idle private working set.

Offline tests exercised four concurrent rustc processes, both vendor event formats in both workspace types, real Cargo check and build reports, and rejection of hard links. Other tests covered mismatched workspaces, sessions and tool IDs, failed and overlapping commands, cached artifacts, malformed reports, duplicate writes and files changed during a turn. Antigravity content matching was exercised with synthetic events only. No project files are automatically moved or expired.

## Phase 4F explicit artifact ownership

Four live GPT-6 Luna workers ran concurrently in two Git worktrees and two ordinary folders. Each turn declared the same two relative paths before launch. Prism matched all eight completed Codex additions to the expected paths, file contents and final identities. It checked persisted records, cancellation, per-file moves and byte-for-byte returns. Deliverables and sibling output remained intact. The offline desktop case required eight declarations without any confirmed creator.

With all workers gone and eight outputs restored, the open desktop averaged **65.5 MiB** of private working set over 59 idle samples, with a **65.5 MiB** peak rounded to one decimal place. The window covered one minute after a 15-second settling period. With four active workers, Prism averaged 63.6 MiB. The 100 MiB idle target excludes provider processes, GPU allocations and committed memory.

Four concurrent reservation attempts in two folders produced one winner per physical path. Other cases covered stale and conflicting declarations, existing paths, missing tracked files, alternate spellings, interrupted work, held return paths and changes after a CLI event. A bounded preview test checked that a declared path retains priority over 24 incidental build files.

The live run used a prepared task batch, text probes and simulated Git review decisions. It did not test a planner generating declarations or call live Claude Code or Antigravity. Preview prioritization, ancestor-path conflict checks and the final summary wording were tested offline after the live run.

## Phase 4E project file recovery

Four GPT-6 Luna workers overlapped in two isolated Git worktrees and two ordinary folders. They wrote different contents to identical relative paths. Each produced one deliverable, one disposable text probe at `build/result.obj` and a short `probe.tmp.test.js`. The harness supplied private scratch probes and simulated independent review decisions. The Git fixture ignored the two disposable paths. No existing user project was used.

The native window exercised cancellation, confirmation, the settings shortcut and restore. All eight files were moved individually, recorded on disk and restored byte-for-byte. The four deliverables, staged source changes, existing folder outputs and neighboring files stayed intact. The live test used 96 idle samples after all eight restores and a 15-second settling period. Without a restart, private working set averaged **65.6 MiB** and peaked at **65.7 MiB** over the next minute. With four workers active, Prism averaged 63.7 MiB and the combined processes peaked at 666.3 MiB. The 100 MiB target covers idle private working set only.

Offline tests also recovered a binary object produced by `rustc --emit=obj`, kept sibling writers open during moves, and covered approval, incomplete observations, path collisions, edits, tracked outputs, NTFS streams, hard links, interrupted moves and restart. The out-of-order restore guard was added after the live measurement and tested offline. These tests establish file handling on disposable fixtures. File timing cannot establish authorship.

## Phase 4D quarantine retention

Four live GPT-6 Luna edits overlapped in two Git worktrees and two ordinary folders. Each produced its own expected file. The desktop restored four disposable scratch probes, then reclaimed two automatically and two after cancellation and explicit confirmation. The fixture supplied the probes and independent review records and advanced only the test timestamps. The test invoked maintenance directly. It did not wait seven days. An unregistered quarantine directory, project files and sibling output survived.

With all workers gone and the desktop still open, 97 samples over the minute after a 15-second settling period measured **65.6 MiB mean and 65.7 MiB peak** private working set. Committed memory was 134.1 MiB and GPU memory peaked at 55.8 MiB. With four Codex workers active, Prism averaged 63.5 MiB and the combined processes peaked at 665.4 MiB. Only post-work private working set is subject to the 100 MiB mean gate.

The Windows tests also kept real writers open in sibling worktrees and folders during manual reclamation. They covered changed evidence, protected content, hard links, open handles, NTFS alternate streams on files and directories, interrupted operations, retention changes and preserving the restore record across later turns.

## Phase 4C reversible cleanup

Four GPT-6 Luna sessions overlapped in the native Windows desktop. Two edited separate Git worktrees, and two edited ordinary folders. Each wrote a different value to the same relative path. The harness wrote a probe into each live worker's private scratch directory and supplied simulated independent review records for the Git tasks. The Phase 4B workflow below covers the live reviewer separately. The two folder tasks used the local fingerprint comparison and explicit approval.

In each workspace type, one task used project-level automatic quarantine and the other used confirmation in the chat. All four scratch probes were restored byte-for-byte. Reloaded state reflected each move. The source checkout, pre-existing files, user build outputs and sibling scratch directories stayed intact. The offline desktop case repeated the exercise using four local processes that wrote their own probes.

| Private working set | Samples | Mean | Peak |
|---|---:|---:|---:|
| Four live workers, Prism and subprocesses | 12 | 548.3 MiB | 785.0 MiB |
| Idle after all four restores | 92 | 66.3 MiB | 73.5 MiB |

Prism stayed open through the 15-second settling period and the next 60 seconds. Average private commit was 133.7 MiB. The memory gate uses private working set, with a 100 MiB mean limit and a 200 MiB spike limit.

Separate tests kept sibling output handles open during quarantine and restore, checked active overlapping folders, and exercised simultaneous moves. Other cases covered stale approvals and edits, hard links and junctions, locked files, same-size edits with preserved timestamps, interrupted moves, restore collisions, incomplete inventories, ownership mismatches, and failed or pending work. An offline Cargo test verified private build output. Quarantine keeps data on disk. The tests do not claim disk reclamation, automatic removal of project files or isolation against arbitrary external filesystem races.

## Phase 4B verified completion preview

The native Windows fixture ran one GPT-6 Luna edit followed by a read-only Claude Haiku 5.5 review. The harness added a deterministic Node test and committed the fixture. Prism checked the patch and ran one passing test. Acceptance remained blocked until the independent review covered both files and the harness recorded approval. The saved task referenced the verified commit and reviewer. The original checkout stayed unchanged.

The first run stopped when the reviewer formatted PASS in Markdown and added an explanation. The fixture now checks for a standalone verdict on the first line. In normal use only the user records a review decision. The second run completed without restarting Prism.

| Private working set | Samples | Mean | Peak |
|---|---:|---:|---:|
| One hosted worker including subprocesses | 33 | 148.3 MiB | 350.3 MiB |
| Idle after verification | 80 | 64.6 MiB | 64.6 MiB |

The 60-second idle window after 15 seconds of settling passed the 100 MiB mean and 200 MiB spike limits. Private commit averaged 132.8 MiB. This was a sequential verification workflow. The four-worker load measurement is recorded below.

Separate tests covered a failing Node test, empty discovery, cancellation, offline Cargo, stale or partial approval, identity and base mismatch, interruption, missing coverage, JSON, conflict markers and preservation of worktree files. Ordinary folders continue to use manual acceptance. Cleanup remains observation only.

## Phase 4A observation-only acceptance

Four GPT-6 Luna workers at low reasoning effort ran concurrently in the native window. Two used independent branches and worktrees of a single Git repo with staged, unstaged and untracked changes. Two used different plain folders containing pre-existing files and build output. All wrote different values to the same relative filename. The test confirmed four session IDs, four separate scratch directories, four persisted observations with one addition each, unchanged protected files and working report controls. No provider was asked to delete anything.

The first attempt was interrupted by an unexpected input event in the scripted window. The fixture now accepts only scripted actions. An offline run with four local check processes verified scratch writes, and the subsequent live run passed. The live agents edited the workspace only. The full live measurement used 10 samples with all four jobs running and 98 idle samples in the 60 seconds after a 15-second warm-up, without restarting Prism.

| Private working set | Mean | Peak |
|---|---:|---:|
| Four workers including subprocesses | 492.2 MiB | 722.3 MiB |
| Idle after exit | 64.7 MiB | 64.8 MiB |

The 100 MiB idle mean and 200 MiB spike guards passed. Separate Rust tests cover concurrent groups of four Git worktrees and four ordinary folders, overlap scheduling, interrupted sessions, partial reports, redirected scratch roots and outstanding consumer holds. No destructive cleanup or disk reclamation is implemented or tested.

## Phase 3 live cross-vendor acceptance

The native Blood fixture and release-optimized Rust host completed a seven-turn live run using Codex 0.180.0, Claude Code 2.1.358 and Antigravity 1.6.6. All tasks used disposable fruit data. The test supplied a prepared plan and checked allowances before approving the three workers. Three jobs overlapped in preflight, with up to two running workers observed at a time. Each author and reviewer used its own session, branch and checkout.

| Author | Read-only reviewer | Finding |
| --- | --- | --- |
| Claude Haiku 5.5 | GPT-6 Luna low | Found plum instead of pear |
| Gemini Helium Low | Claude Haiku 5.5 | Found lime instead of pear |
| GPT-6 Luna low | Claude Haiku 5.5 | Found kiwi instead of pear |

The harness checked each saved Prism prompt against its frozen preview. Only the approved new file was included. An unselected file, the original instructions, an attached memory marker and author identifiers stayed out of all three packets. Reviewers performed no observed tool actions and left clean checkouts at the original base. This tests what Prism supplies. It cannot establish what the vendor already knows. Antigravity was used only as an author. Its CLI listed the pinned model and received the explicit model flag.

Three dispositions survived reload. A separate approved line comment resumed the original Haiku session. The worker corrected its own file, leaving the other file and the source checkout untouched. Prism marked the earlier review outdated. The follow-up contained only the approved note and line reference.

| Native run | Idle samples | Mean private working set | Peak private working set |
| --- | ---: | ---: | ---: |
| Hosted cross-vendor review and feedback | 58 | 65.4 MiB | 65.4 MiB |
| Local Qwen3 4B Vulkan review | 60 | 64.9 MiB | 72.3 MiB |
| Changes, keyboard and stale feedback | 60 | 63.5 MiB | 63.5 MiB |
| Shared Memory | 60 | 62.9 MiB | 62.9 MiB |

The windows remained open for the full idle interval. Some fixtures overlapped, each measured as its own process tree. The 100 MiB mean gate applies to private working set during seconds 15 through 75 after work ends. Hosted idle private commit averaged 134.5 MiB. The local process tree peaked at 5,474.5 MiB while inference was active. The 4B engine and weight pair also passed a fresh randomized challenge in 149 seconds with a persisted version 2 result.

The default and low-cost test builds each passed 57 offline tests. All six reporter tests passed. The opt-in test configuration originally misidentified the disabled Opus CVP preview as Codex when Haiku was selected. The test configuration now keeps that preview classified under Claude. The regular desktop keeps its original provider choices.

## Phase 3 and the local qualification retest

The original failures did not preserve enough detail for a retrospective diagnosis. Fresh controlled runs isolated two distinct failures. Qwen3 0.6B Q8_0 CPU returned the randomized value without using a tool. After the changes it echoed the command, still without a tool call or file. Qwen3 4B Q4_K_M Vulkan issued the right command, but Codex reported an unavailable Windows app runtime provisioning service. An independent sandbox echo reproduced that failure without any model. Launching the standalone CLI without the parent Codex desktop instance registration restored sandboxed commands. The shipping app leaves the CLI sandbox and the caller’s environment settings intact. Use a standalone launch for testing.

Local coding turns now have a shorter tool-use instruction, a separate command line in the challenge and a llama.cpp temperature setting of 0.1. These changes were tested together. The registration issue also reproduced with the shorter instructions. There is no evidence that sampling alone fixed it.

| Run | Outcome | Idle samples | Mean private working set | Peak private working set |
| --- | --- | ---: | ---: | ---: |
| 4B independent randomized probes | 3/3 passed in 352.73 s | — | — | — |
| 4B native capability button | Passed | 91 | 63.1 MiB | 63.1 MiB |
| Native keyboard, review and stale feedback | Passed | 78 | 63.3 MiB | 63.4 MiB |
| Shared Memory retest | Passed | 76 | 62.9 MiB | 63.0 MiB |
| 4B read-only review | Passed | 90 | 63.9 MiB | 63.9 MiB |
| 4B review with text-only result gate | Passed | 93 | 63.5 MiB | 63.5 MiB |

Each probe used a fresh checkout and value. All three traces showed the prescribed command. The native run additionally enforced the command text in the verifier. The test still requires the exact file bytes, a single successful shell command without manual approval, no extra files or staging, unchanged branch and HEAD, an exact final response and matching runtime and weight hashes. No production profile was granted a pass. These are narrow capability checks on one Windows laptop. The native challenge peaked at 5,667.6 MiB of private working set including the CLI and inference process. Idle private commit averaged 131.8 MiB.

The Phase 3 window fixture sends keyboard events through the Blood scene, checks that Escape restores focus, filters commands by typing and opens Changes with Enter. It uses a suspended queue for the outbound feedback and synthetic verdict. It verifies the patch preview excludes the unselected new file, memory, private instructions and earlier notes. Git tests cover combined changes, renames, binary and large file exclusions and stale snapshots. The local reviewer test uses a synthetic author and an actual local model through the Codex CLI. It correctly identified the wrong fruit in list.txt at line 1. The reviewer checkout stayed clean at the base commit and the original worktree retained its edit. The second run also found the mismatch but ended with a redundant correction that repeated the desired value on both sides. The text-only gate checks the transcript and checkout, not the quality of the judgment. No hosted models were used in these tests.

The final keyboard, memory and local review fixtures ran in overlapping time windows, with separate profiles and process trees. The gate measures the first full minute after a 15-second cooldown without restarting Prism. All 56 default Rust tests and six memory reporter tests passed. The Windows release and both optional feature configurations compiled.

## Earlier local capability testing and Shared Memory

On the same Windows x64 laptop, the native profile tester ran two real Codex app-server turns with local llama.cpp inference in separate disposable Git repositories. No hosted model calls were made in this round. Neither model passed the randomized edit. Both profiles remained manual-only after reloading their QA state. The initial diagnostic combined missing files, additional changes and incorrect contents. Later builds distinguish those cases. The earlier 4B success on a prescribed command is recorded below. The subsequent retest is reported above.

| Run | Outcome | Idle samples | Mean private working set | Peak private working set |
| --- | --- | ---: | ---: | ---: |
| Qwen3 0.6B Q8_0 CPU | Manual only | 97 | 62.6 MiB | 62.6 MiB |
| Qwen3 4B Q4_K_M Vulkan | Manual only | 97 | 63.5 MiB | 63.5 MiB |
| Shared Memory UI | Passed | 98 | 62.9 MiB | 62.9 MiB |
| Final first-launch and Shared Memory UI | Passed | 88 | 63.0 MiB | 63.1 MiB |

The final UI run averaged 132.1 MiB of private commit. The gate uses private working set. Its last portion overlapped a separate CPU Kev test. That isolated profile used a synthetic capability pass and synthetic allowances with the real local classifier. All four predictions, one explicit rule and the exhausted-provider block passed. No task workers were started by that routing case.

The offline Rust suite passed 53 tests with 14 opt-ins skipped by default. All six memory reporter tests passed. The Windows release build produced the same extracted Prism icon for the launcher and the Blood window.

Each run kept the window open through the idle interval. The two model runs took place during the visual migration. The Shared Memory case used a prepared task, saved an oversized multibyte draft and checked attachment preview and removal. The offline suite also covers positive and negative file and transcript evidence, hash changes, rule and Kev eligibility, revocation before launch, stale approvals, inline approval, isolation from routing, frozen attachments and follow-ups.

The Vellum walkthrough covers All projects, workspace, proposed tasks, routing preview, project settings, usage, updates, local models, light mode and Shared Memory. The offline transcript replay uses a previous Luna session and exercises tool output and checkout controls. Visual comparisons use the React source, CSS and rendered references. Native controls still differ in multiline editing, selection menus, transcript pagination, text metrics and icon drawing. There is no pixel-equality test.

## Hybrid provider and reset checks

Windows x64 on an Intel Core Ultra 7 155H with integrated Arc graphics. The release-optimized Rust tests drove the instrumented Blood window in isolated profiles. They verified real event packets, app actions, Git and CLI processes. The native workflow used disposable fruit examples. No Prism source or user project was provided to the hosted task workers.

| Check | Evidence |
| --- | --- |
| Claude Code 2.1.358 | Standard Opus 5.6. One usage window with a reset. Structured plan, isolated edit and same-session continuation passed. |
| Antigravity 1.6.6 | Gemini 4 Neon Medium. Two Gemini windows with resets. Structured plan, isolated edit and same-session continuation passed. The adapter now recognizes `write_file` in live and previously saved transcripts. |
| Codex 0.180.0 | One usage window with a reset. Both hosted turns used GPT-6 Luna at low effort. The local provider was tested separately. |
| Kev 4B | All five labeled prompts matched. With the real CPU sidecar, the mixed batch selected Luna for documentation, Astra for reasoning, Gemini for browser work and GGUF for local-only work. A fifth item kept its explicit rule. Classifications did not launch any models as task workers. A simulated exhausted Gemini bucket blocked approval. |

The native hosted case used three manually chosen destinations on a prepared plan. The two live structured-planning checks used the separate adapter test. Three workers wrote different words to the same relative filename in three branches. Antigravity's first edit revealed a generic tool label. After fixing the mapping, the test reopened the three original conversations, verified all three edits and ran the continuation checks in that window. Staged, unstaged and untracked source files remained intact.

The reset test injected two exhausted windows ending two and six seconds later into the test profile. It called the same scheduling and timer logic used by the desktop. It checked saved state, waited through the earlier boundary, triggered duplicate timer ticks at the later boundary, and required fresh CLI usage data and exactly one real continuation in each original session and worktree. The three resumed turns left the original files intact. Live accounts were never deliberately exhausted. Real provider limit messages can vary. Offline tests cover the terminal signal parsers, ambiguous errors, pending permissions, missing times, cancellation, stale models, changed weights, app restarts and another exhausted window after wake.

### Local workers and memory

The test used llama.cpp b13810 and checksum-verified public GGUF weights from [Qwen3 4B](https://huggingface.co/Qwen/Qwen3-4B-GGUF/tree/bc640142c66e1fdd12af0bd68f40445458f3869b) and [Qwen3 0.6B](https://huggingface.co/Qwen/Qwen3-0.6B-GGUF/tree/23749fefcc72300e3a2ad315e1317431b06b590a). The official Codex CLI handled local worker sessions with workspace-write protection and on-request approvals. The local endpoint used the selected GGUF. The 4B CPU attempt exceeded the original six-minute test limit. The first Vulkan attempt reported Windows directory error 267. With explicit checkout guidance and a precise PowerShell task, Vulkan wrote the expected file. The initial and final requests differed, so the directory hint alone cannot be credited for the result. Some runs overlapped. These checks establish compatibility for the tested tasks, with no controlled speed comparison.

The 4B Q4_K_M Vulkan worker wrote `plum` to `fruit.txt` and recalled it in the same session on follow-up. Git showed only the intended edit. The two-turn test took 822 seconds including the idle observation. Peak active private working set across the app and its subprocesses reached 5,620 MiB. GPU allocations peaked at 5,214.9 MiB, measured separately because integrated graphics share system memory.

The 0.6B Q8_0 CPU test failed its output check twice. The model returned generic status text instead of the requested word. The real response reached the native chat, the worker stayed in its original checkout on the original GGUF while another profile was selected, and the new selection survived reopening the profile. The idle sample comes from the repeat attempt. Keep this model out of unattended routing on this setup.

| Window kept open after exit | Idle samples | Mean private working set | Peak private working set |
| --- | ---: | ---: | ---: |
| Hosted continuations | 80 | 63.0 MiB | 63.0 MiB |
| Local CPU profile switch | 78 | 62.7 MiB | 62.7 MiB |
| Local Vulkan edit and follow-up | 100 | 63.4 MiB | 63.4 MiB |

The sampler counts the host, window and their descendants. Each idle interval starts 15 seconds after workers exit and lasts 60 seconds. All three windows passed the 100 MiB mean private working set gate. Mean private commit ranged from 131.4 to 132.2 MiB. GPU memory is tracked separately. See the [test instructions](tests/live/README.md#cross-provider-checks-in-the-native-window).

The offline Rust suite passed 48 tests with 12 opt-in tests skipped by default. All six memory reporter tests passed. The production release also opened in a clean profile, ran its four update checks and closed normally.

## Native Phase 2 desktop

The default desktop now pairs Blood 0.0.27 with the existing Rust core. The release-optimized Windows fixture ran two GPT-6 Luna plans, six workers and one directed follow-up, all at low effort. The verifier checked eight distinct session IDs and branches, six worker logs, commands, file contents and markers, one steering file and all six original dirty repositories. No provider other than Codex received a live prompt in this run.

| Simultaneous workers | Samples | Prism mean MiB | With subprocesses mean MiB | With subprocesses peak MiB |
| --- | ---: | ---: | ---: | ---: |
| 1 | 27 | 63.4 | 145.4 | 195.7 |
| 2 | 27 | 63.3 | 253.6 | 394.9 |
| 4 | 26 | 64.0 | 495.9 | 776.0 |
| Idle | 96 | 63.8 | 63.8 | 63.8 |

The window stayed open. The 15–75 second interval after exit passed both gates, a 100 MiB mean and a peak below 200 MiB. These numbers cover private working set. Idle mean private commit was 132.7 MiB, peak GPU allocation was 55.8 MiB and mean CPU was 0.016% of the system. Local inference was off. These are measurements from a single Windows machine.

One earlier driver attempt raced the incoming preview. Two workers then hit unavailable app runtime provisioning in a nested launch. Neither counted as a pass. The complete run used a standalone process with the normal workspace-write sandbox and on-request permissions. Subsequent chat presentation changes were checked by replaying the saved fixture offline. The offline walkthrough covers both themes, navigation, routing preview, Unicode notes, usage, updates and local settings. It dispatches window events programmatically and does not exercise physical mouse and keyboard input.

## Earlier Tauri Phase 2 integration

The Windows release fixture ran two plans, six workers in batches of two and four, and one worker follow-up through Codex 0.180.0. Hosted Codex testing used GPT-6 Luna at low effort throughout. All six workers passed their output checks. The follow-up touched only the original checkout. The sampler counted 15 readings with four concurrent workers. Active private working set including the CLIs peaked at 922.5 MiB.

| Post-worker measurement | Result |
| --- | ---: |
| Samples 15–75 seconds after the last worker | 97 |
| Mean private working set | 59.7 MiB |
| Peak private working set | 123.8 MiB |
| Mean private commit | 242.4 MiB |

This load test used the Luna-only build with Kev disabled. There was no restart or minimization. Memory use is machine-dependent. Private commit, GPU allocations and working set measure different things.

- Claude Code 2.1.358 and Antigravity 1.6.5 returned structured plans and resumed short conversations by ID on disposable projects. Each wrote a single fixture file in its own worktree. The first Claude edit was denied in dontAsk mode. Workers now use restricted acceptEdits mode with read and edit tools. The repeated edit passed. Planners keep read-only tools. No project source was supplied to Claude.
- Live, zero-turn metadata checks parsed Codex limits, Claude Code's usage report and Gemini-specific buckets. Controlled tests simulate reset timestamps, weekly overlap, unavailable quota after wake, permission holds, clock changes, cancellation, duplicate wakeups, crash recovery, session mismatches and transient failures. No paid account was deliberately exhausted. Provider changes to error shapes can require manual continuation.
- GPT-6 Luna generated a validated proposal for a sample rule on an empty repository. Edge tests cover reviewing and discarding unsaved proposals, displayed windows, queue pauses, rule ordering, risk confirmation, chat and drafts.
- The pinned Kev CPU export passed its reference case. The isolated Rust worker matched five labeled prompts covering documentation, mathematical reasoning, browser workflows, refactoring and local-only processing in 22 seconds with file verification. This small diagnostic does not establish general classifier accuracy. SHA-256 checks and executable version checks passed for all three pinned llama.cpp builds. End-to-end model compatibility remains specific to the chosen GGUF, hardware and tool format.
- Reproduce individual opt-in tests with `cargo test --manifest-path src-tauri/Cargo.toml TEST_NAME -- --ignored --nocapture`. Use `installed_allowances` for metadata, `fruit_planners`, `fruit_sessions` and `fruit_edits` for live Claude and Gemini turns, `live_proposal` for a Luna turn, `install_engines` for downloads and `labeled_batch` for local inference after `npm run kev` and setting `PRISM_KEV_DIR` to the verified directory.

## Earlier routing and queue baseline

A seeded release build exercised the real Windows WebView2 and Tauri commands. The test saved a project rule, checked the AI project exclusion, disabled local workers, previewed a blocked browser assignment and selected the existing plan model manually. The plan stayed unapproved, no worker was created and the test made no model calls. Offline tests also cover revision conflicts, manual overrides, high-risk confirmation, profile changes, unknown destinations, preview-only lanes, per-project persistence, blocked mixed batches and pausing a dependent queue.

The UI-only idle check began immediately after the routing test. In the standard 15–75 second window, 97 samples averaged 72.1 MiB of private working set and peaked at 143.6 MiB. Mean private commit was 227.0 MiB. This earlier build was measured without hosted load.

The regression threshold is **100 MiB mean private working set** across Prism and its children in that window. A sample reaching 200 MiB also fails. CI exercises the reporting logic with synthetic readings. Actual memory sampling is a separate Windows test. Keep UI-only and post-worker results separate.

## Phase 1 worker chat

The chat release was tested on Windows with a seeded plan and one hosted GPT-6 Luna worker at low effort. The worker changed a fixture file and ran a Node assertion. The resulting marker, original base and worker branch were independently checked. After a desktop restart, a follow-up resumed the same Codex thread and checkout. A more precise follow-up produced the expected eight-letter marker. All six source repositories retained their staged, unstaged and untracked files and private notes.

The run exposed two issues. Windows could temporarily block an atomic log replacement, and abruptly stopping the subprocess could leave the Codex conversation busy. Prism now retries transient file replacement errors and requests thread unload before closing stdio. Two consecutive resume and unsubscribe cycles returned thread closure without starting additional turns.

Offline checks cover four concurrent bounded chat logs, single-use and thread-scoped decisions, rejected incomplete actions, session and route validation, interrupted output, Windows file contention and duplicate sends. Edge tests simulate approvals, command output, edits, follow-ups, preserved drafts, both themes and compact layouts from 830 × 560 through 1440 × 900. At 1240 × 780 the top bar is 44 CSS pixels, the workspace heading 54, activity rows 30 and the empty reply composer 86.

### Hosted load on chat build c2adf20

A separate GPT-6 Luna run at low effort completed two workers, one directed follow-up and four concurrent workers in one visible window. All six workers passed their checkout and content assertions, all six original repositories kept their private changes, and the same window reopened a conversation and accepted an unsent draft after sampling.

| Interval | Samples | Mean resident MiB | Peak resident MiB | Mean private commit MiB |
| --- | ---: | ---: | ---: | ---: |
| Four workers including CLI processes | 29 | 655.6 | 957.1 | 847.0 |
| 0–60 seconds after exit | 99 | 106.9 | 190.1 | 260.3 |
| 15–75 seconds after exit | 99 | 69.2 | 139.4 | 258.7 |
| 75–135 seconds after exit | 98 | 25.1 | 29.4 | 259.6 |

The private working set first dropped below 100 MiB at 40.7 seconds. Commit remained higher. The recording passed the Phase 2 regression check. No local inference was measured. All terminal measurements below describe earlier builds.

## Historical terminal execution

A read-only Codex coordinator proposed independent tasks. The harness reviewed their count and dependencies, replaced the proposed text with fixed test instructions and approved batches through the desktop UI. The live run used GPT-6 Sol. No provider API key, direct model endpoint or CLI login files were needed.

- Two concurrent workers edited the same relative path in separate checkouts. Each ran its own Node assertion, which wrote a distinct result marker. A follow-up in one terminal added a file only to that checkout.
- Four further workers repeated the exercise at the same base with four different expected values. The driver switched among them 20 times. After three workers exited, the remaining worker reran its check and was stopped through Prism.
- A seventh worker passed after the model availability check, terminal environment and lazy renderer changes. The verifier checked the expected branch name, base, content and test marker independently for every retained worker.
- Six fixture repositories had distinct private notes, staged and unstaged versions of the same file and an untracked source-only file. Source HEADs, staged blobs, working files and Git status remained unchanged. The source-only file was absent from every worker checkout. These checks cover Git isolation, not containment of arbitrary commands.
- An earlier attempt found a terminal compatibility warning and an unavailable sandbox provisioning service in a nested app launch. Neither job counted as a pass. Prism now declares the terminal type explicitly. Use a standalone launch with a working Codex sandbox. A normal CLI exit alone cannot establish that a task passed.

## Warm idle with lazy terminal loading

Two matched Windows release runs used six new fixture repositories each. Each completed the two-worker batch, a directed follow-up, the four-worker batch with 20 switches, three individual exits, a solo rerun and a stop. All six workers passed worktree and content verification in each run. The same test window stayed open across the batches and idle interval. The machine also ran development tools outside the measured tree. This is a local comparison, not a guarantee for other systems.

The control used lazy loading with an ineffective memory hint because the main window lacked its Tauri permission. A separate earlier run on the original lazy build averaged 248.7 MiB but had sandbox command failures, so it is excluded from the matched comparison. The live harness now requires a native WebView2 acknowledgement before planning. Both matched runs used a standalone test process without inherited parent Codex runtime variables.

| Post-load idle | Samples | Private working set mean / peak | Mean private commit | Mean CPU |
| --- | ---: | ---: | ---: | ---: |
| Lazy terminals, no effective hint | 67 | 275.0 / 275.5 MiB | 351.4 MiB | 0.008% |
| Lazy terminals and WebView2 idle target | 88 | 77.0 / 153.9 MiB | 347.0 MiB | 0.039% |

The [report script](tests/live/report.mjs) starts 15 seconds after the last running job and CLI disappear and measures 60 seconds. In the second run the seven remaining processes used 242 MiB at exit and 150 MiB about ten seconds later. Later samples dropped below 25 MiB. No terminal process remained. The visible workspace responded to navigation, showed all six projects and accepted a draft without restarting. The mean fell below 100 MiB, but individual samples exceeded it. Private commit barely changed. [WebView2's low target](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19) lets Windows reclaim resident pages and may cause paging. The result does not imply a 77 MiB allocation footprint.

| Live workers with final build | Samples | Prism mean MiB | Combined mean / peak MiB | CPU mean | Peak GPU allocation MiB |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 42 | 278.7 | 398.3 / 460.8 | 2.1% | 131.6 |
| 2 | 71 | 216.9 | 455.6 / 789.6 | 5.4% | 119.4 |
| 4 | 47 | 280.6 | 828.1 / 1,065.4 | 10.0% | 115.5 |

The idle target never applies during live work. Active figures vary with generated output, check duration and Windows scheduling. No manual garbage collection, window minimization or process restart was used to achieve the reported figures.

## Earlier resource observations

The table uses point samples from a single instrumented release session before the lazy renderer change. Each interval had the indicated number of live workers. Process membership can change between samples. CPU is a share of total logical processor capacity. Memory is private working set in MiB, including WebView2, CLI subprocesses and their observed descendants. Peaks are simultaneous samples. GPU allocations are separate and should not be added to RAM.

| Live workers | Samples | Prism mean | CLI trees mean | Combined mean | Combined peak | CPU mean / peak | GPU allocation peak |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 28 | 275 | 145 | 420 | 560 | 2.6% / 10.8% | 75 |
| 2 | 54 | 222 | 284 | 506 | 899 | 6.5% / 21.9% | 98 |
| 4 | 61 | 287 | 537 | 824 | 1,128 | 9.7% / 31.1% | 112 |

The four-worker interval reached 48 processes and 1,384 MiB of private committed bytes. GPU counters reported shared memory and zero dedicated bytes. With the test driver attached, returning to zero workers left seven Prism and WebView2 processes, averaging 272 MiB across 243 samples. No Codex process remained in the tree. This exceeded the 200 MiB cold-idle target during the warm session. Restarting the same profile without the driver averaged 130.7 MiB, peaking at 131.5 MiB, and 0.015% CPU over 69.6 seconds after 60 seconds of warm-up. Restart and instrumentation both changed, so the comparison cannot attribute the whole difference to the driver.

Time to an interactive six-project list was 1.9 seconds on the first automated launch. It includes WebView2 driver attachment. That build loaded the terminal separately, reducing initial JavaScript from about 581 to 250 kB before compression. These figures do not predict GPU-intensive local inference or long-running builds.

## Historical terminal regression checks

The Windows suite exercises native ConPTY, four parallel terminals, missing executables, a stalled renderer, cancellation with a full output queue, duplicate approvals, dependencies, model and allowance gates, interrupted work, offline update states and protected cleanup. A deterministic burst writes over 1 MB through a real terminal. The renderer withholds acknowledgements at 32 frames. Delivery resumes to the final marker or cancels without waiting for the renderer. The in-flight payload cap is 256 KiB per thread, independent of xterm scrollback and serialization overhead.

The Edge tests use synthetic IPC and check the project view, edited task approval, hidden terminal cursor response, switching, draft preservation, themes, Usage and Updates. Public Windows runners exercise compatible builds and fixtures only.
