# Prism

A Windows desktop workspace for coordinating coding tasks in separate Git worktrees. The Rust and Tauri 2 host manages Git, native processes, scheduling and local state. React renders the Vellum interface in WebView2.

**Phase 2 · Windows x64.** Coordinate official Codex, Claude Code and Antigravity subprocesses. Review tasks before dispatch, route locally with rules or optional Kev 4B, and opt in to usage reset checks. This is an independent project. See [validation and memory measurements](VALIDATION.md).

The [offline Blood preview](experiments/blood/README.md) uses simulated data. The separate [live Blood prototype and benchmarks](experiments/blood-live/README.md) pair a native Blood workspace with the shared Rust worker core. Live fixtures use real Codex allowance. Saved runs reopen offline.

## Run locally

Use Windows x64, current Node 22 LTS, Git, the Rust MSVC toolchain, Visual Studio C++ build tools, a Windows SDK and WebView2. Install the official CLIs you want to use separately. Sign in through each CLI. Prism can open projects without a model or an account.

```powershell
npm ci
npm run kev  # optional, builds the independent CPU runtime
npm run desktop
```

To build an unsigned local executable, run `npm run tauri -- build --no-bundle`. The binary is written to `src-tauri/target/release/prism.exe`.

## First project

1. Choose a trusted local Git repository with an existing commit. Uncommitted edits stay in the original checkout.
2. Pick a coordinator. **Plan** sends the goal, repository context and up to four planning exchanges from that model to the selected provider. It checks reported capacity before creating a dedicated checkout and requesting a structured read-only plan. An unavailable allowance holds the request.
3. Review and edit the proposed instructions. A single approval queues the batch. Each worker opens a conversation in its own branch and worktree. Expand a command or edit to inspect its output. When Codex asks for a decision, check the exact action and directory before choosing **Allow once** or **Decline**.
4. Each turn releases its worker slot. Reply with Enter, insert a newline with Shift+Enter, or stop a running turn. Replies resume the same session and model in the original checkout. Expand **Worktree and changes** to review the result. Inspect tracked and untracked files, review the work in your editor and commit wanted changes in the worker checkout. Accept a clean revision to release dependent tasks. Distinct dependency revisions require manual integration and replanning.
5. Archive keeps files. Removing a verified clean checkout requires a separate confirmation and retains its branch. Prism never merges or pushes your tasks.

## Project routing

Open **Routing Rules** in a project or a proposed batch. Test an instruction against unsaved rules without launching a provider or touching Git. Rules match whole words or phrases in the task title and instructions, ignoring case and punctuation. The first enabled match wins. Unmatched tasks show the coordinator's plan model. For a batch, **Ask Kev** classifies unmatched tasks using eligible destinations and reports confidence, risk and review needs. Use a task's destination selector to override the suggestion before approval. A blocked match requires attention and never silently falls through to a different model.

- Choose **Project settings → Local model** to save a named engine and model pair. Use **Local task** to skip hosted planning. Explicitly mark AI repositories under **Routing Rules**. Prism sends detected AI planning requests to GPT, excludes Claude and requires explicit non-Claude approval for local AI workers. Project flags and keyword detection are safeguards, not a semantic guarantee. Inspect the CLI's delegation and tool configuration too.
- **Draft a rule with Codex** uses GPT-6 Luna at low effort with an empty disposable repository. Only the edit request and phrase rows are included. Review the proposed list, apply it to the draft, then save.
- Build the optional worker with `npm run kev`. Keep the resulting `kev` folder beside the executable. Under **Local model**, download the pinned [Kev ONNX export](https://huggingface.co/onnx-community/kev-4b-ONNX/tree/195bdf73096df2bca7150223c9279af7893163c4) or choose a directory containing tokenizer.json, model_q4.onnx and all three matching data shards, flattened. The worker checks SHA-256 on each run and exits after each batch. Installing it runs a reference test. Enable automatic classification in **Local model** or use **Ask Kev** on demand. Allow about 2.53 GB on disk and several GB of free RAM. No hosted routing service is involved.
- The rule editor stores a project revision and the previous settings. Restore previous returns the phrase list without changing project restrictions. Save changes to apply them to future decisions. Approved workers retain their destination and checkout.
- The host rechecks the displayed decision, profile and rule version before accepting the batch. Sensitive keywords can require extra confirmation. These heuristics can miss cases. Review every destination and prompt. No additional review job starts automatically.
- **Usage** shows dependencies, model and task state. Pause a queued task, return it to the queue, or retry a held preflight. Prism checks the official CLI before starting a hosted checkout. **Resume at reset** is opt-in. A confirmed exhausted window can defer a first launch. A stopped worker needs a recognized terminal usage error, a known session and a reported reset. At the last applicable reset Prism checks capacity again before continuing the original session with a progress-check instruction. It never automatically replays a plan or assumes that a timer restored capacity. Pausing, archiving or disabling resume cancels a wait. Keep Prism running or reopen it for overdue waits. Unknown, denied or uncertain outcomes require manual review.

## Provider boundaries

- [Claude Code](https://code.claude.com/docs/en/cli-reference) is off by default. Enable it under **Usage** only for authorized use. Review [Anthropic’s commercial and integration requirements](https://code.claude.com/docs/en/legal-and-compliance) before distribution. Standard Opus is separate from CVP. Restricted mode confines built-in tools. No shell is enabled. Tool denials require manual attention.
- [Antigravity](https://antigravity.google/docs/cli/headless/) uses headless JSON streams, Gemini Neon, terminal sandboxing, plan mode for coordinators and accept-edits for workers. Review account permissions before approval. Prism cannot independently verify CLI-internal delegation.
- Native sign-in, permissions, subscription eligibility and billing remain with each CLI. A reported model or usage window cannot prove entitlement. Prism never selects paid overflow. Check your own provider settings. Daybreak and CVP stay unavailable without a verified selection mechanism.

## Operational limits

- Project state, including prompts, replies, paths and private notes, is stored in plaintext under `%LOCALAPPDATA%\dev.prism.workspace`. Recent worker messages, commands, output and file edits are stored locally in plaintext under `chats`, capped at 160 entries and about 256 KiB of content per thread. Archived threads retain this history. Outputs can contain sensitive data. Protect the profile and avoid secrets in prompts and logs.
- Worktrees share Git configuration, refs and system resources. Use trusted repositories, models, executable paths and CLI settings. Prism starts the installed [Codex app-server](https://developers.openai.com/codex/app-server/) over stdio. Sign-in stays in the official CLI. Only command and file approvals are interactive. Additional permission requests are denied and unsupported prompts can end the turn. Old terminal sessions without a saved Codex thread ID remain available for file review only.
- The local worker path is experimental. It uses an existing llama-server.exe and GGUF via a loopback Responses endpoint. Validate tool calls, permissions and networking on a disposable checkout before relying on this path. Engine downloads use pinned [llama.cpp builds](https://github.com/ggml-org/llama.cpp/releases/tag/b13810). Profile checks pin file contents. Model provenance is user-attested. A local endpoint alone does not provide network isolation.
- Startup checks are advisory. Prism compares public GitHub release metadata for Prism, Codex and Claude Code. It reads the Windows manifest used by [Google’s Antigravity installer](https://antigravity.google/cli/install.ps1). No automatic installations. No signed Prism release feed yet.
- When no job is active and the window has been idle for ten seconds, Prism requests [WebView2's low memory target](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19). The page stays open. Starting work, focusing the window, typing, clicking or using the wheel restores the normal target. The runtime controls how much memory it releases and may page some memory to disk. Older runtimes can ignore the request.
- Unexpected interruption requires manual inspection. Queued work that never acquired a worktree can be retried explicitly. A completed turn with no Git changes is flagged separately. Installer distribution is pending.
- Open the executable from Windows or start development from a standalone terminal. If Codex reports an unavailable app runtime provisioning service, check the standalone CLI and its sandbox before retrying. Handle CLI setup and repository trust in Codex. Never disable the sandbox to resolve a setup error.

## Verification

```powershell
npm run build
npm test
node --test tests/live/report.test.mjs
npx playwright test
```

Rust tests use temporary Git repositories, simulated chat events and Windows file contention. Playwright runs Edge against synthetic workspace data. The default test suite and Windows CI do not need model accounts or prompts. For live usage metadata only, run `cargo test --manifest-path src-tauri/Cargo.toml installed_allowances -- --ignored`. Do not run the entire ignored suite unless you intend to use provider quotas and download optional runtimes.
