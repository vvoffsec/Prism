# Prism

A Windows desktop workspace for coordinating coding tasks in local folders or isolated Git worktrees. Blood renders the native Vellum interface in light or dark mode. Rust owns scheduling, Git, provider subprocesses and saved state. The two executables communicate through private standard I/O pipes.

**Phase 4O preview · Windows x64.** Coordinate official Codex, Claude Code and Antigravity subprocesses. Review tasks before dispatch, route locally with rules or optional Kev 4B, and opt in to usage reset checks. This is an independent project. See [validation and memory measurements](VALIDATION.md).

The [native desktop](desktop/) is the default. The [earlier prototype](experiments/blood-live/README.md) and the optional Tauri reference build remain available for comparisons.

In a finished worker chat, expand a filename to preview its first change. **Review changes** opens the selected file in the full review. Expand **Worktree** for the full branch and checkout details. See the [Vellum chat design](CHAT-DESIGN.md) and [Prism interface language](NAMING.md).

Choose **Project settings → Chat detail** to control how much tool activity you see. **Standard** groups consecutive successful calls. **Summary** also folds single successes. **Detailed** lists every entry. Expand a group to inspect the original output. Edits, failures, approvals and unfinished work stay visible. Claude's separate tool requests and results also stay visible so a failed result cannot disappear inside a group. Theme and update controls are in **View**.

## How workers and reviewers collaborate

The planner uses the planning principles of Superpowers’ subagent-driven development. It proposes up to eight tasks with scopes and acceptance checks, schedules independent work in parallel and orders overlapping changes. You review the plan before Prism starts workers. Each worker gets one assignment and instructions to check its changes and report what it could and couldn't verify.

When you request a blind review, a separate reviewer receives your selected patch and criteria. Prism asks for a Ponytail review with separate verdicts on requirements and code quality. The instructions include the checks directly so they also work without installed skills. The reviewer cannot load plugins or fetch additional context through Prism. These are instructions to the models. The existing approval and verification checks still decide whether work can proceed. Prism waits for your confirmation before sending a patch.

### Multi-model review on the native Windows desktop

1. In a Git project's **Settings → Multi-model review**, enable the offer and select defaults. Choose one supported model per hosted provider and any qualified local profiles with distinct weights, up to eight reviewers total. The picker shows names such as **GPT-6 Luna** and **Claude Opus 5.6**. Saved routes and CLI arguments retain the exact model IDs.
2. On a finished task choose **Multi-model review…**. Check the files, criteria, eligible models and skipped destinations. **Preview patch and recipients** shows the outgoing packet and the planner. **Send for review** starts separate readers. A fresh reviewer from the author's provider can give a second opinion. Only a known independent publisher can count toward independent approval.
3. **Review findings** waits for every selected reply. A fresh session on the planner's route receives the selected patch and numbered replies, including any local replies. It groups duplicates, cites disagreements, ranks severity and proposes fixes. Your private notes and dispositions stay out of this request. A failed or incomplete review can prevent synthesis. Cancel the combined review to keep reading individual results.
4. Approve proposed fixes yourself, or separately enable **Set up automatic fixes…** in project settings. Prism can combine findings before you commit. Commit the reviewed changes in the original task checkout. While Prism is open, automatic mode checks for the commit. Use **Check commit** after restarting or when working manually. A changed patch needs a new review.

**After an interruption**, open **Review findings**. For rounds approved in Phase 4M, the native app checks local CLI output saved by Prism against the reviewer, session, patch and original request. Verified answers count once. Approved requests that never reached the send step can resume after the usual route, checkout and capacity checks. A paused request stays paused. Changed settings, an altered patch or a modified reviewer checkout can block recovery.

If a request may have reached a model and Prism has no verified answer, **Retry … once** asks you to confirm that single request. It may use more allowance. Prism rechecks the saved result before starting a new session. **Keep paused** spends nothing. No remote history lookup is needed. A recovered planner response with fixes waits for **Check commit**. Saved replies can still require manual approval if the reviewer did not provide a valid decision for every file.

**Reviewer decisions by file** shows the decisions saved from each original reply. Open a numbered reviewer to read their reasoning. Each file can be kept, held for a human, or assigned a proposed remedy such as `fix:wrap-minutes`. Prism binds decisions to the actual reviewer jobs in the round. The planner's summary cannot override those records. When decisions conflict or are incomplete, the summary stays collapsed behind **Show interpretation**. The proposed tasks remain editable.

Automatic mode queues up to four independent, low- or medium-risk fixes once per round, in separate checkouts from the matching commit. Every reviewer must propose the same remedy key for every affected file, and the planner must repeat those keys in file order. Prism checks them again at launch. Different keys, a hold or incompatible decisions require human approval. Missing, malformed or legacy ballots prevent automatic repairs across the round. If a proposed plan omits a dispute, Prism holds the whole plan.

To resolve a disagreement, read the original responses, edit the proposed instructions to reflect your decision, choose **Resolve reviews…** and confirm. Cancel to leave the changes pending. High risk, conflicting file lists, unreviewed files and dependencies also require manual review. Nothing merges or earns independent approval automatically.

Keys are exact labels. Different wording for equivalent fixes can require manual review. Matching labels cannot guarantee that descriptions or generated code agree. Prism checks the declared scope and blocks acceptance of out-of-scope changes, but a worker can still edit other files inside its checkout.

Multi-model review uses a hosted planner. For a task without an eligible parent planner, Prism proposes GPT-6 Luna. AI development requires a GPT planner and excludes Claude. Local authors and local-only work stay outside hosted review. Antigravity review requests plan mode, sandboxing and session-specific tool restrictions using [CLI settings](https://antigravity.google/docs/settings/?tab=cli) and [permissions](https://antigravity.google/docs/permissions/). The [live desktop test](VALIDATION.md#live-desktop-check) used lower-cost hosted models and one qualified local profile. Verify provider versions and permissions before using sensitive material.

### Combine fixes on the native desktop

Open **Combined review → Choose fixes** to compare two to four independent repairs from one round against the same original commit. The original and workers must have registered Git worktrees and recorded scopes. Ordinary folders, dependent fixes and older jobs without that evidence stay on their existing paths. Local combination works without a remote, GitHub login or model call.

Use **Page Up** and **Page Down** outside text fields to bring controls into view. **Tab** moves between visible controls and **Enter** activates the focused button.

1. **Preview changes** compares each worker's final files with the original. If staged and working versions differ, the working file wins. Check both versions and opt in to each new file. Ignored files stay out.
2. **Combine locally** freezes the selected inputs. A conflict stops the attempt. Correct the worker and preview again. A clean result gets a separate checkout and one commit whose only parent is the original. Source branches, files, indexes and worker approvals stay in place. Combining leaves dependents on hold.
3. With [project checks](#project-checks) enabled, open **Combined checks → Inspect checks**. Review the baseline results and confirm any additional publication checks. Otherwise, **Run tests** shows the configured Node or Cargo command and directory before approval. For nested Cargo projects, give the tracked manifest relative to the combined checkout. Tests run with your Windows permissions. Publication requires a passing suite, unchanged policy and the same clean checkout. With no suite, you can still inspect locally.
4. Open each changed file, read its combined patch and **Confirm remedy**. Check shared edits and changes to tests explicitly. Use **Exclude finding** only for an unrelated hold without shared scope, dependencies or required behavior. The result stays marked partial and the original finding stays open.

**Choose files for review** previews a separate request with the selected current diff and your criteria. Sending needs confirmation. The original panel alone creates no requirement to ask again. Project rules, high risk, audit flags or outstanding review obligations can require fresh independent approval of every combined file. Resolve pending reviews and requested changes first. Advisory opinions and unknown publishers cannot provide independent coverage.

Local authors, including Qwen, stay out of hosted review. A local model choice alone still permits separate GitHub consent. Missing sharing history and recognized restrictions such as “Keep changes local” or “No GitHub” block publication. Prism checks for common English phrases and can miss other wording. Review the sharing restrictions before approving either GitHub action.

Use a full, non-sparse Git checkout with regular UTF-8 text changes and Git supporting `merge-tree --write-tree`. Links, submodules, binary changes, ambiguous Windows paths, custom filters or merge drivers and unfinished Git operations can block combination. Split changes exceeding 512 paths, 256 KiB per file or patch, or 2 MiB of patches. Review packets are limited to 96 KiB and criteria to 4,000 bytes.

### Share a fixes-only draft

**Review publication** contacts GitHub to check the repository and branch names. The preview supports one non-fork repository on `github.com`, one direct HTTPS destination and a matching fetch URL. SSH, redirects, URL rewrites, credentials in URLs, mirrors and multiple destinations are unsupported. Install GitHub CLI under Program Files and sign in as `vvoffsec` with write access. Git authenticates separately and may use a different identity. The original task branch must already exist there at the exact reviewed commit. Prism never substitutes the default branch.

Check both full commit IDs, the diff, omissions, author, message and draft text. **Push new branch** shares the commit and can start CI. **Open draft PR** separately shares the title and body and may notify others. Merge on GitHub. After edits, refresh the preview before approving.

After stopping or restarting, reopen **Combined changes**. Reinspect the checkout and rerun interrupted tests. If a write is uncertain, choose **Check remote branch** or **Check for existing PR**. These checks read the saved destination, including closed and merged PRs. Prism never repeats an uncertain write automatically. An inconclusive check leaves publication paused. If the target moved, inspect any already shared branch on GitHub and start a new review at the updated commit. External changes can race these checks. Cancellation cannot retract shared data, CI or notifications.

Escape returns to the review. Prism keeps the checkout by default. Before sharing, **Checkout and missing coverage → Remove checkout** asks separately and refuses changed, locked or ignored contents. Local branches, frozen worker snapshots and test scratch remain.

## Verified completion

### Project checks

Choose **Review suggested checks** when adding a Git project, or **Project settings → Completion requirements → Rescan project checks**. Prism reads the tracked files at a commit. Check the exact commands, directories, setup inputs, covered paths and nested projects left out. **Review commands** shows the previous suite and affected open work. Resolve existing test failures first. **Trust and save requirements** gives standing approval to matching baseline checks. Saving starts no checks and preserves accepted revisions and released tasks. Use this native desktop to reopen the upgraded profile.

**Only trust projects whose code you are willing to run.** Checks run outside the agent sandbox with your Windows permissions. Project code can read or change other files, start processes and access the network. A private copy isolates the checked files. Offline options and static inspection cannot establish that project code is safe. Changed setup can require new approval. Dependency preparation requires separate permission for an offline npm install with a tracked lockfile, cached packages and scripts disabled. Supply missing tools, dependencies or browsers yourself.

Prism suggests `node --test` for tracked JavaScript tests with a recognizable `node:test` import. Review excluded files and choose Jest, Vitest or Playwright separately. Each framework needs a tracked `package-lock.json` in its package. Prism checks recognized entries and runner configuration at the selected commit for explicit live, paid, download and focus overrides. Discovery stops at 512 inspected files, 256 KiB per file or 4 MiB of Git response data. Review custom loaders, dynamic imports and other unsupported scopes manually.

1. Open **Completion** in the worker chat or **Combined checks** in the combined review. A clean, committed worker completion or new combination can queue baseline checks. After committing pending work externally, return to Prism or use **Check again**. **Inspect checks** shows the revision, coverage, timing and remaining requirements. Refresh after results arrive. A changed preview requires fresh inspection.
2. Review failures first. **Run original** compares the base commit and cannot excuse a failure. For edits to recognized JavaScript test entries, inspect the original setup stamp and changed inputs before granting one-time permission. The same runner, file set, configuration and dependencies are required. A cancelled comparison leaves the last comparable result intact. **Rerun full check** runs the entire declared check again. Removing a failed check leaves the failure blocking that revision. A clean manual retry retains the first failure and shows **Passed on retry**. **Recent runs** displays up to ten batches, including after acceptance. Compiling tests, running zero tests or skipping every test cannot prove a test pass.
3. Check changed test coverage and each protected path, even after a pass. You can add protections for memory reporting, routing or your own paths and checks. A deleted or renamed member blocks acceptance and publication. Use **Review setup on this revision** to confirm a replacement or retire the protection. Acknowledging a missing scope applies to that gap and revision only. You can undo it. A combined remedy can include related test or protection changes after inspection. Recheck decisions on each combination. Required independent reviews and explicit **Accept revision** still apply.
4. **Draft follow-up** prepares an editable message. Choose a worker when a failure location has no unique owner. Other workers’ paths and the session excerpt are separate opt-ins. **Add to review** selects a file for review without sending it. Check **Preview send** before confirming. Sending retains the text in chat and invalidates the combination. Recombine before sharing. Publication checks require separate approval from pushing a branch or opening a draft.

Use **Stop checks** to cancel. After restart inspect paused or interrupted work before resuming. Session excerpts expire and unsent diagnostic drafts are temporary. Prism saves bounded result metadata locally, including timing, counts, codes and verified locations. Review retained private folders in **Quarantine and storage**. Failed, interrupted or uncertain outputs can remain there and may contain sensitive project data. A cleanup issue is separate from a test failure.

Prism runs at most one verification batch per project, two across projects and four overall tasks, subject to smaller project limits. Quick checks have a five-minute deadline. Full Cargo tests have 45 minutes. Other suites, preparation and the optional native build have 20 minutes. Unknown free space or less than 2 GiB pauses work. A one-run override is available only for known low space.

For this repository, the suggested baseline runs `cargo fmt --manifest-path src-tauri/Cargo.toml --check`, `cargo check --tests --locked --offline --manifest-path src-tauri/Cargo.toml` and `node --test tests/live/report.test.mjs`. The second command compiles test targets without running them. The Node check covers memory reporting. Confirm `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml` separately for publication. Review coverage of nested packages before relying on these results. Optional Blood and Windows sampler checks are separate. The optional native build runs `desktop/build.ps1 -UIOnly -Offline` with pinned cached packages and leaves the app closed.

### Built-in checks and the previous suite

Open **Project settings → Completion requirements** in the native desktop. The default runs built-in Git checks. You can require independent approval and select a Node or Cargo suite per Git project. Policy changes apply immediately to open tasks. Ordinary folders use separate user approval and file comparisons.

1. After a successful edit, expand **Completion** in the worker chat. Prism checks the registered checkout and the patch from the task base, including untracked files. It checks whitespace, conflict markers and strict JSON syntax. Binary, oversized, unreadable and incomplete patches block verification. Split large changes when necessary.
2. Commit in the worker checkout and choose **Check again**. If a suite is required, inspect the command and path before clicking **Run tests**. Prism runs `node --test --test-reporter=tap` or `cargo test --locked --offline` with your Windows permissions, outside the agent sandbox. Only run trusted projects. Project code can modify files, start other programs or use the network. The five-minute timeout and Stop control apply to the runner. Descendant programs can outlive it.
3. The runner requires exit zero, a positive passing-test count and a clean, unchanged revision. Prism stores the result locally and discards raw output. These checks depend on the project’s own tests and their reporting. They cannot establish that the implementation meets every requirement.
4. Use **Open changes → New review** to preview selected changes and start a separate reviewer. Prism never sends a review automatically. Read the response and record your decision. High-risk or audit-flagged work, projects requiring approval and outstanding review requests require independent approval across all files. Multiple packets can cover the same patch. Pending reviews and requests for changes block acceptance. A failed review can be retried. Dismissing a review never counts as approval.
5. **Accept revision** checks the checkout again. Test results are bound to the commit and patch. Reviews are bound to the task base and patch contents. Only acceptance releases dependents. **Verified** means checks passed and an independent review covered every file. **Accepted** alone indicates manual acceptance or checks without independent approval. Neither merges the branch or deletes artifacts.

## Declaring temporary files

In the desktop, review the planning model’s proposed **Instructions** before approving a batch. The planner can declare known disposable files. You can add, edit or remove those lines or include them in a task reply. List only files the task already needs to create.

```text
Build the example and run the temporary smoke test. Keep the source.
@temporary build/example.obj
@temporary probe.tmp.test.js
```

Each line names one new project-relative file. Use up to 12 supported paths per turn. Use ASCII letters, digits, spaces, underscores, hyphens and periods with folder separators. Avoid absolute paths, parent traversal, reserved device names, wildcards, hidden directories and alternate data streams. Normal tests and deliverables do not qualify. Do not add declarations to reference notes. They are read only from the current task instructions or reply.

Prism checks the initial inventory and records task, turn, workspace and path before launching the editing CLI. An existing or reserved path, tracked Git entry or incomplete baseline can prevent a declared task from starting. Different worktrees and separate folders can use identical relative names. A file held in recovery reserves its return path. These are coordination checks inside Prism. They do not lock out editors, other processes or undeclared writes.

**Cleanup preview** shows what Prism could verify for each file.

- **File contents matched** counts exact byte matches from completed Codex additions, paired [Claude Code](https://code.claude.com/docs/en/headless) Write calls and results, or completed [Antigravity](https://antigravity.google/docs/cli/headless/) writes that include contents.
- **Contents unconfirmed** means Antigravity reported the path in a completed write but omitted the bytes. Prism never fills the gap from chat text.
- **Matched a compiler artifact report** means a standalone command in the current [Codex session](https://developers.openai.com/codex/app-server/) reported the output. The file had to be absent at command start, present on successful completion and unchanged at the end of the turn. The report identifies a path. It cannot prove which process wrote every byte.
- **Creator unconfirmed** covers a declared file without matching evidence, including shell redirection, chained commands and unsupported build tools.
- **Observed only** means no declaration was made. Existing project recovery rules still apply.

### Matching build reports

Declare the disposable output before launch and ask the Codex worker to run one standalone command from the workspace root. Keep the tool's report separate from the artifact. These examples assume installed tools and prepared inputs.

| Toolchain | Example command | What Prism checks |
| --- | --- | --- |
| JavaScript | `esbuild sample.js --bundle --outfile=build/bundle.js --metafile=build/meta.json` | A new [esbuild metafile](https://esbuild.github.io/api/#metafile) lists the exact bundle or source map and its size. Use a fresh manifest path each turn. |
| TypeScript | `tsc sample.ts --outDir build --pretty false --listEmittedFiles` | [TypeScript's emitted files](https://www.typescriptlang.org/tsconfig/listEmittedFiles.html) list contains the absolute output path. Mixed diagnostic text prevents a match. |
| .NET | `dotnet build Sample.csproj -o build -v:q -getTargetResult:Build` | A successful [MSBuild target result](https://learn.microsoft.com/en-us/visualstudio/msbuild/evaluate-items-and-properties) identifies the same DLL by identity and full path. |
| CMake | `cmake --build build` | A [CMake Ninja](https://cmake.org/cmake/help/latest/generator/Ninja.html) build adds the output to its [build log](https://ninja-build.org/manual.html#ref_log). Prism checks only new rows, rejects a replaced or rewritten log, and recognizes log versions 5–7. |

Generated JavaScript, DLLs and static libraries require a matching declaration and build report for recovery. Files named as temporary tests still follow the test rules. Use output directories such as `build` and `dist`, or `bin` for DLLs. The report reader limits each report to 1 MiB. Complex shell expressions, unrecognized wrappers, generic npm scripts and other CMake generators don't establish a match. A build report supports attribution inside Prism and cannot rule out another process writing concurrently.

For Rust builds, use [rustc artifact messages](https://doc.rust-lang.org/rustc/command-line-arguments.html#--json-configure-json-messages-printed-by-the-compiler) with `--error-format=json --json=artifacts`, or [Cargo reports](https://doc.rust-lang.org/cargo/reference/external-tools.html) with `cargo build` or `cargo check` and `--quiet --message-format=json`. Cargo must report a new artifact and a successful finish. Mixed or truncated output, cached products and hard-linked files cannot qualify. Prism does not change build flags or rerun commands.

Contradictory evidence, incomplete or interrupted work and missing outputs do not authorize moves. A declaration alone grants no permission to move files. Git and folder checks still apply and the CLI receives no additional access. Scratch retention remains separate.

## Project file recovery

**Automatic moves are off by default.** Open **Project settings → Project file recovery → Set up automatic moves…** in the native desktop. Choose one of two options for that project.

- **Exact edits only** requires a declared temporary file and a successful write whose reported contents matched the observed bytes.
- **Edits and builds** also accepts supported build reports for declared temporary outputs. A report can identify an output path without proving who wrote each byte. Use this option only when you trust the project and its build tools. Neither option moves undeclared files, path-only writes or files whose creator is unconfirmed.

Review the temporary paths in the task instructions before starting work. The setting is recorded at worker launch. Turning it off cancels pending automatic moves. Turning it back on applies to new turns only. Expand **Cleanup preview** to see candidates before approval and the outcome afterward. Prism checks the latest worker turn once, at verified acceptance. Running a test suite does not replace the worker turn. A later worker reply supersedes earlier declarations. There is no startup sweep or delayed retry.

For manual moves, inspect each path and choose **Review move… → Move to recovery**. To undo either kind of move, open **Project settings → Quarantine and storage → Inspect**, then choose **Restore file… → Return file**. Each file moves independently. If a check fails, the file stays in the project and the preview shows the reason. A restored file stays put until you choose to move it manually.

- **Git** requires an unchanged, clean revision with independent review. The selected file must be ignored, untracked and absent from the index and HEAD. Prism checks the exact path using [git ls-files](https://git-scm.com/docs/git-ls-files) and the committed tree. It never edits ignore rules to make files eligible.
- **Ordinary folders** require **Check folder → Approve checked folder**. A folder within a Git repository needs a registered worktree instead. Prism compares the approved fingerprint and computes the expected contents without the selected file in one pass. After out-of-order restores, additional moves may wait until all files are back. Later edits do not inherit approval.
- **Limits** include up to 12 suggestions per successful, fully observed turn, 16 MiB per file, 32 MiB of reads and a 350 ms observation budget between reads. The preview considers new build outputs such as `build/result.obj` and deliberately temporary test names such as `probe.tmp.test.js`. Existing files, ordinary tests, whole directories, links and incomplete inventories are excluded. If an old path vanished, a rename might look new, so the turn has no suggestions.
- Each move uses a [Windows rename by handle](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info) to a unique file under `%LOCALAPPDATA%\dev.prism.workspace\project-recovery`. The profile and project must share a volume. The file identity, parent folders, contents and destination are checked again. Occupied paths block replacement. Interrupted moves require inspection of both locations. Restore held files before removing a checkout.

### Freeing space in recovery

Open **Project settings → Project file recovery → Recovered files**. **Forever** keeps every copy by default. Choose 7, 30 or 90 days to allow deletion after that many days since the last move. This also adjusts the deadline for existing dated copies. Older copies without a move date stay protected. Returning a file and moving it again starts a new clock.

- **Manual deletion** is available in the task’s **Cleanup preview** after the deadline. Check the path and size, then choose **Review deletion… → Delete permanently**. You can still restore an expired copy until deletion.
- **Set up automatic file deletion…** applies to future qualifying moves, including those made by hand. Choose **Delete exact edits** for content matches alone. **Delete edits and builds** also allows supported build reports, which identify paths but cannot establish who wrote each byte. Selecting a retention period disables automatic deletion. Turning it back on leaves earlier moves out.
- **Deletion is permanent** and bypasses the Recycle Bin. Prism checks the accepted work, original location and recovery file again. It skips changed, linked, busy or ambiguous entries. Interrupted deletions need inspection. Prism only deletes the recorded copy in recovery. The byte count measures file contents. Actual space freed can differ.

Scratch and project files have independent settings. While Prism is open and idle, it considers one expired entry per minute across both, with scratch first. Keep backups and stop external tools that might still need an output. In an ordinary folder, deleting one copy and restoring others out of order can invalidate the approved fingerprint. Remaining copies can still be restored, but further cleanup for that task may be blocked.

## Reversible scratch cleanup

Expand **Cleanup preview** in a native worker chat. Prism can move one verified private scratch folder into quarantine and return it to the original path. Scratch controls never move project files. Project recovery has separate controls and does not participate in scratch expiry.

- Choose **Quarantine scratch** and confirm the move, or turn on **Project settings → Quarantine verified scratch** for future acceptances. The setting is per project and off by default. Prism checks once at acceptance. If another task still needs the output, inspect the preview again after it finishes. There is no background sweep.
- **Git worktrees** require an accepted, clean, unchanged commit with independent approval of all changed files and passing required checks. Acceptance without independent review leaves scratch in place.
- **Ordinary folders** require your review. Use **Check folder**, then **Approve checked folder**. This reads local file contents and compares fingerprints again before approval and cleanup. Prism stores a digest in the local profile. The comparison confirms stability, not correctness. It does not provide Git history or independent model review. **Accept manually** leaves scratch in place.
- **Restore scratch** reverses the move. Prism refuses to overwrite a recreated path, merge directories or automatically move back modified quarantine contents. Both locations are under `%LOCALAPPDATA%\dev.prism.workspace`, in `scratch` and `quarantine`, keyed by turn ID. Interrupted transfers reconcile on restart. A conflict requires manual inspection. Moving files alone does not free disk space.

### Quarantine and storage

Open **Project settings → Quarantine and storage**. **Forever** is the default. Choose 7, 30 or 90 days, counted from the last move into quarantine. The period also applies to existing entries. Changing it switches automatic deletion off. **Inspect** opens the task’s cleanup preview.

- After the deadline, choose **Free disk space…** and confirm **Delete permanently**. Until deletion you can still restore the folder. Permanent deletion bypasses the Recycle Bin.
- Separately, **Set up automatic deletion…** requires confirmation and applies only to future moves into quarantine. Turning it off and back on does not enroll older entries. While open and idle Prism considers at most one eligible entry per minute. No scheduled deletion runs while Prism is closed.
- Prism rechecks the accepted work, evidence, ownership and sealed contents before removing private scratch by open Windows handles. It skips unknown folders, unsupported streams, links, open files and altered content. No project file, branch or worktree is a deletion target. Interruptions can leave a partial entry. Inspect conflicts manually. Prism does not retry interrupted deletions. The byte count represents file contents, not a guarantee of available space on the volume.

Each turn can use a fresh directory through `PRISM_SCRATCH`. The official CLI and its sandbox decide whether tools can use it. Prism's own confirmed Node and Cargo tests use private `TEMP` and `TMP`, with a separate `CARGO_TARGET_DIR` for Cargo. Other commands can still create files in the project. Private test output is scoped to each run, which may require Cargo to rebuild dependencies.

**Limits.** At turn boundaries Prism compares file sizes and modification times in the workspace and records up to six sample paths per report for the latest five worker or test turns. These hints can miss short-lived or same-size edits. Workspace inventories stop at 4,096 entries, 12 levels or 350 ms between filesystem calls. Incomplete observations, stopped or failed turns, pending reviews, unfinished dependents and overlapping folder workers block cleanup. Earlier reports without a fingerprint remain observation only.

Scratch fingerprints and requested folder checks cover file identity, names, sizes, timestamps and contents. Each scan is limited to 64 MiB, 4,096 entries, 12 levels and three seconds between reads. Unsupported names, inaccessible files, active scratch handles, links, junctions, Git metadata and dependency trees can prevent verification. Prism coordinates its own workers. External programs can still race filesystem checks. Use trusted folders and keep backups.

## Updates

Prism checks installed versions on launch. **Updates** shows the installed and offered versions, the last check and the pending action. Stable upgrades queue automatically. **Defer** skips a specific version. **Queue** restores it. **Update now** opens a provider-specific confirmation. **Force update** bypasses the idle and external session checks. The CLI can decline an upgrade. Prism never sends a stop command to make room for an update.

The scheduler runs one installer at a time. It waits for 30 seconds without running or queued work on that CLI, including Codex-backed local workers and capability checks. A matching external executable defers the update for another check in a minute. External process detection is best effort. New work for that CLI waits during installation. Prism verifies the version after the updater exits and surfaces failures for manual retry. Package-managed and bundled copies should be upgraded through their original installers.

- **Codex** runs `codex update`. Its managed background server can restart and interrupt active or queued work, including sessions outside Prism. [OpenAI updater source](https://github.com/openai/codex/blob/main/codex-rs/cli/src/main.rs).
- **Claude Code** runs `claude update` and respects the native release channel. Updates normally apply to new sessions. Windows can lock running executables. [Anthropic setup guide](https://code.claude.com/docs/en/setup).
- **Antigravity** runs `agy update`. The shared server remains on its current version and may require a separate restart if a new client cannot connect. [Google CLI reference](https://antigravity.google/docs/cli/reference/) and [shared server lifecycle](https://antigravity.google/docs/cli/agent-view/).
- **Prism** waits for all projects to be idle. The native desktop stages both Windows executables, then replaces them on normal exit. **Update now** stages the files immediately and leaves the desktop open. This requires a writable installation folder, GitHub CLI with `gh release verify-asset` under Program Files, and an [immutable GitHub release](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity) tagged `vX.Y.Z` in `vvoffsec/Prism` with assets `prism.exe` and `Prism-UI.exe`. Local builds and branch pushes do not trigger an installation. Verification failure leaves the installed pair in place.

## Run locally

Use Windows x64, current Node 22 LTS, Git, the Rust MSVC toolchain, Visual Studio C++ build tools, a Windows SDK, PowerShell 7, [Blood 0.0.27](https://github.com/anomalyco/blood/releases/tag/v0.0.27), Clang and lld-link 21.1.8. Put the compilers on PATH or use the existing local layout under `blood.local/bin` and `blood.local/llvm`. The first build needs the locked package downloads. Install the official CLIs you want to use separately. Sign in through each CLI. Prism can open projects without a model or an account.

```powershell
npm ci
npm run kev  # optional, builds the independent CPU runtime
npm run desktop
```

Use `npm run build` for an unsigned build without launching. Start `src-tauri/target/release/prism.exe` and keep `Prism-UI.exe` beside it. On startup Rust locks the existing `%LOCALAPPDATA%\dev.prism.workspace` profile. Close older Prism builds first. Your worktrees and chats stay in place.

The [Blood window](desktop/main.blood) renders native controls with DirectWrite and Direct3D 12. A small [Windows bridge](desktop/pipe.c) handles framed I/O, the clipboard and the multiline editor. The [Rust desktop module](src-tauri/src/native/) restricts events to visible actions, checks submitted fields and binds dispatch to the reviewed destinations. Production builds contain no test driver. Use `npm run webview` only for the older React interface with WebView2.

## First project

1. Choose a trusted local folder. Prism uses the exact directory you select. In an ordinary folder, a nested subdirectory or a repository without a first commit, workers edit files directly. Prism serializes work across overlapping direct folders. Review those files in your editor and select **Accept manually** to release dependent tasks. Keep your own backups. Prism does not initialize a repository or provide automatic rollback. A committed Git root uses separate worktrees. Uncommitted changes stay in the original checkout.
2. Open **Project brief** and choose a planning model. **Plan** sends the goal, repository context and up to four planning exchanges from that model to the selected provider. It checks reported capacity before requesting a structured read-only plan. An unavailable allowance holds the request.
3. Review and edit the proposed instructions. Use **Preview routes** after editing. Review each destination before approval. High-risk batches require confirmation. Each worker opens a conversation. In Git mode it gets a separate branch and worktree. Expand a command or edit to inspect its output. When Codex asks for a decision, check the exact action and directory before choosing **Allow once** or **Decline**.
4. Each turn releases its worker slot. Conversations show recent entries first. Use **Earlier messages** for history and **Copy** for the original message. Reply with Enter, open the multiline editor with **Expand** or Shift+Enter, or stop a running turn. Replies resume the same session and model in the original checkout. Expand **Worktree and changes** to review the result. Inspect tracked and untracked files, review the work in your editor and commit wanted changes in the worker checkout. Expand **Completion**, check the final revision and accept it to release dependent tasks. Distinct dependency revisions require manual integration and replanning.
5. Archive keeps files. Removing a verified clean checkout requires a separate confirmation and retains its branch. Prism never merges or pushes your tasks.

## Review and navigation

In Git mode, open **Changes** on a finished worker. Prism compares the checkout with the stored base commit, combining committed, staged and unstaged changes. New files appear separately. Select an added, removed or context line, save a note and choose **Preview feedback**. Only current drafts go to the original session. Refresh to find outdated notes. Prism checks the snapshot again before sending. A sent note indicates submission to the queue, not confirmation that a provider received it.

**New review** lets you choose files, add acceptance criteria and preview the exact patch packet before starting a separate read-only worker at the same base. New files start excluded. Files over 256 KiB, binaries, links and submodules are omitted. Review packets are limited to 96 KiB. Inspect every hunk for private information.

- Hosted Codex models share a single publisher. For **New review** the available reviewers are GPT-6 Luna, enabled Claude Code and saved local profiles. Antigravity is available as a reviewer in **Multi-model review**. Local authors keep reviews local.
- Enter the local model publisher when known. Prism normalizes common publisher names and relies on your identification. Unknown publishers get a separate review without an independence claim. The blind packet excludes Prism's memory, author identity, prior judgments and conversation. Git history, content and vendor-managed context can still reveal authorship.
- Record your own findings and disposition on a completed review. Findings stay local. The author’s Changes view flags old reviews after a patch change. Approving a review does not merge the branch or release dependencies.

Use the **Ctrl+K** button, Ctrl+K or Ctrl+Shift+P to find projects, tasks and actions. The Blood window also binds Cmd+K. Type to filter, press Enter for the first result or Tab to another choice. Escape closes the drawer.

## Reference notes

Open a project and choose **Reference notes** in the left sidebar. Save project context locally, then choose **Preview reference notes** beside a proposed task to review the text and destination. **Attach to this task** includes a snapshot with that worker's first prompt when the batch is approved. Changing the destination requires a new preview. The planning model, router and other tasks get no automatic attachment. Project settings notes remain private.

The 24 KB meter counts UTF-8 bytes. Prism saves drafts up to 65,536 bytes, but only attaches nonempty text up to 24,576 bytes. Editing or clearing memory leaves earlier attachments and sessions intact. Approved snapshots are stored in Prism's local state and may be retained in CLI history. Review the text before sharing it with any provider.

## Project routing

Open **Model rules** in a project or a proposed batch. Test an instruction against unsaved rules without launching a provider or touching Git. Rules match whole words or phrases in the task title and instructions, ignoring case and punctuation. The first enabled match wins. Unmatched tasks show the planning model. For a batch, **Ask Kev** classifies unmatched tasks using eligible destinations and reports confidence, risk and review needs. Use a task's destination selector to override the suggestion before approval. A blocked match requires attention and never silently falls through to a different model.

- Choose **Project settings → Local model** to save a named engine and model pair. Select **local/gguf** and use **Preview local task** to skip hosted planning. Explicitly mark AI repositories under **Model rules**. Prism sends detected AI planning requests to GPT, excludes Claude and requires explicit non-Claude approval for local AI workers. Project flags and keyword detection are safeguards, not a semantic guarantee. Inspect the CLI's delegation and tool configuration too.
- Under **Project settings → Local models**, select a saved profile and choose **Run capability test**. The local worker gets a temporary Git worktree, one randomized PowerShell file edit and an exact reply check. No project context or hosted model is used. The test can take up to 15 minutes. A failed, stopped, interrupted or untested profile stays manual-only. Testing again suspends automatic eligibility immediately. A passing result applies to the tested engine and GGUF hashes and the current test version. Run it again after upgrading from the first test version. Prism checks both files before each launch. A pass shows basic tool use, not general coding reliability.
- Set **Local workers** to **Rules** under **Model rules** to let Kev and phrase rules assign qualified profiles. This keeps the existing batch approval and CLI permission prompts in place.
- **Draft a rule with Codex** uses GPT-6 Luna at low effort with an empty disposable repository. Only the edit request and phrase rows are included. Review the proposed list, apply it to the draft, then save.
- Build the optional worker with `npm run kev`. Keep the resulting `kev` folder beside the executable. Under **Local model**, download the pinned [Kev ONNX export](https://huggingface.co/onnx-community/kev-4b-ONNX/tree/195bdf73096df2bca7150223c9279af7893163c4) or choose a directory containing tokenizer.json, model_q4.onnx and all three matching data shards, flattened. The worker checks SHA-256 on each run and exits after each batch. Installing it runs a reference test. Enable automatic classification in **Local model** or use **Ask Kev** on demand. Allow about 2.53 GB on disk and several GB of free RAM. No hosted routing service is involved.
- The rule editor stores a project revision and the previous settings. Restore previous returns the phrase list without changing project restrictions. Save changes to apply them to future decisions. Approved workers retain their destination and checkout.
- The host rechecks the displayed decision, profile and rule version before accepting the batch. Sensitive keywords can require extra confirmation. These heuristics can miss cases. Review every destination and prompt. A confirmed multi-model review includes a separate planner call after all replies arrive.
- **Usage** shows dependencies, model and task state. Pause a queued task, return it to the queue, or retry a held preflight. Prism checks the official CLI before starting a hosted checkout. **Resume at reset** is opt-in. A confirmed exhausted window can defer a first launch. A stopped worker needs a recognized terminal usage error, a known session and a reported reset. At the last applicable reset Prism checks capacity again before continuing the original session with a progress-check instruction. It never automatically replays a plan or assumes that a timer restored capacity. Pausing, archiving or disabling resume cancels a wait. Keep Prism running or reopen it for overdue waits. Unknown, denied or uncertain outcomes require manual review.

## Provider boundaries

- [Claude Code](https://code.claude.com/docs/en/cli-reference) is off by default. Enable it under **Usage** only for authorized use. Review [Anthropic’s commercial and integration requirements](https://code.claude.com/docs/en/legal-and-compliance) before distribution. Standard Opus is separate from CVP. Restricted mode confines built-in tools. No shell is enabled. Tool denials require manual attention.
- [Antigravity](https://antigravity.google/docs/cli/headless/) uses headless JSON streams, Gemini Neon, terminal sandboxing, plan mode for planning and accept-edits for workers. Review account permissions before approval. Prism cannot independently verify CLI-internal delegation.
- Native sign-in, permissions, subscription eligibility and billing remain with each CLI. A reported model or usage window cannot prove entitlement. Prism never selects paid overflow. Check your own provider settings. Daybreak and CVP stay unavailable without a verified selection mechanism.

## Operational limits

- Project state, including prompts, replies, paths and private notes, is stored in plaintext under `%LOCALAPPDATA%\dev.prism.workspace`. Recent worker messages, commands, output and file edits are stored locally in plaintext under `chats`, capped at 160 entries and about 256 KiB of content per task. Archived tasks retain this history. Outputs can contain sensitive data. Protect the profile and avoid secrets in prompts and logs.
- Worktrees share Git configuration, refs and system resources. Use trusted repositories, models, executable paths and CLI settings. Prism starts the installed [Codex app-server](https://developers.openai.com/codex/app-server/) over stdio. Sign-in stays in the official CLI. Only command and file approvals are interactive. Additional permission requests are denied and unsupported prompts can end the turn. Old terminal sessions without a saved Codex thread ID remain available for file review only.
- The local worker path is experimental. It uses an existing llama-server.exe and GGUF via a loopback Responses endpoint. Validate tool calls, permissions and networking on a disposable checkout before relying on this path. Engine downloads use pinned [llama.cpp builds](https://github.com/ggml-org/llama.cpp/releases/tag/b13810). Profile checks pin file contents. Model provenance is user-attested. A local endpoint alone does not provide network isolation.
- Startup checks are advisory. Prism compares public GitHub release metadata for Prism, Codex and Claude Code. It reads the Windows manifest used by [Google’s Antigravity installer](https://antigravity.google/cli/install.ps1). No automatic installations. No signed Prism release feed yet.
- The native build uses a 1024-pixel glyph atlas from a verified private build copy. The 100 MiB target measures post-worker private working set. GPU allocations and committed memory are tracked separately.
- Unexpected interruption requires manual inspection. Queued work that never acquired a worktree can be retried explicitly. A completed turn with no Git changes is flagged separately. Installer distribution is pending.
- Open the executable from Windows or start development from a standalone terminal. If Codex reports an unavailable app runtime provisioning service, check the standalone CLI and its sandbox before retrying. Handle CLI setup and repository trust in Codex. Never disable the sandbox to resolve a setup error.

## Verification

```powershell
npm run build
npm test
node --test tests/live/report.test.mjs
npx playwright test
```

Rust tests use temporary Git repositories, simulated chat events and Windows file contention. Playwright runs the reference webview against synthetic data. See the [native test instructions](tests/live/README.md) for offline navigation, replay and the opt-in load test. Hosted CI compiles the Rust host and tests the reference frontend. The Blood toolchain and native graphics checks currently run locally. The default test suite and Windows CI do not need model accounts or prompts. For live usage metadata only, run `cargo test --manifest-path src-tauri/Cargo.toml installed_allowances -- --ignored`. Do not run the entire ignored suite unless you intend to use provider quotas and download optional runtimes.
