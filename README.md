# Prism

A Windows desktop workspace for coordinating coding tasks in separate Git worktrees. The Rust and Tauri 2 host manages Git, native processes, scheduling and local state. React renders the Vellum interface in WebView2.

**Phase 2 in progress on Windows.** Codex is the execution backend. Project rules and per-task routing are available. Claude Code, Antigravity and special Daybreak access are preview-only. Kev inference, automatic continuation after a reset, natural-language rule changes and inline review are still pending. This is an independent project. See [validation and memory measurements](VALIDATION.md).

## Run locally

Use Windows x64, current Node 22 LTS, Git, the Rust MSVC toolchain, Visual Studio C++ build tools, a Windows SDK and WebView2. Install the official Codex CLI separately and sign in through the CLI. Prism can open projects without a model or an account.

```powershell
npm ci
npm run desktop
```

To build an unsigned local executable, run `npm run tauri -- build --no-bundle`. The binary is written to `src-tauri/target/release/prism.exe`.

## First project

1. Choose a trusted local Git repository with an existing commit. Uncommitted edits stay in the original checkout.
2. Choose a hosted GPT model available to your account. **Plan** sends the goal, repository context and up to four previous planning exchanges for the same model to Codex. It checks reported capacity before creating a dedicated checkout and requesting a structured read-only plan. An unavailable allowance holds the request.
3. Review and edit the proposed instructions. A single approval queues the batch. Each worker opens a conversation in its own branch and worktree. Expand a command or edit to inspect its output. When Codex asks for a decision, check the exact action and directory before choosing **Allow once** or **Decline**.
4. Each turn releases its worker slot. Reply with Enter, insert a newline with Shift+Enter, or stop a running turn. Replies resume the same session and model in the original checkout. Expand **Worktree and changes** to review the result. Inspect tracked and untracked files, review the work in your editor and commit wanted changes in the worker checkout. Accept a clean revision to release dependent tasks. Distinct dependency revisions require manual integration and replanning.
5. Archive keeps files. Removing a verified clean checkout requires a separate confirmation and retains its branch. Prism never merges or pushes your tasks.

## Project routing

Open **Routing Rules** in a project or a proposed batch. Test an instruction against unsaved rules without launching a provider or touching Git. Rules match whole words or phrases in the task title and instructions, ignoring case and punctuation. The first enabled match wins. Unmatched tasks show the coordinator's plan model. Use a task's destination selector to override the suggestion before approval. A blocked match requires attention and never silently falls through to a different model.

- The local worker control defaults to manual selection. Turn it off or allow rules to suggest the configured GGUF. Hosted GPT still coordinates planning. Mark AI development repositories explicitly. The current build excludes local models from AI development pending identity checks.
- The rule editor stores a project revision and the previous settings. Restore previous returns the phrase list without changing project restrictions. Save changes to apply them to future decisions. Approved workers retain their destination and checkout.
- The host rechecks the displayed decision, profile and rule version before accepting the batch. Sensitive keywords can require extra confirmation. These heuristics can miss cases. Review every destination and prompt. No additional review job starts automatically.
- **Usage** shows dependencies, model and task state. Pause a queued task, return it to the queue, or retry a held preflight. Codex must confirm model availability and allowance before a hosted checkout starts.

## Operational limits

- Project state, including prompts, replies, paths and private notes, is stored in plaintext under `%LOCALAPPDATA%\dev.prism.workspace`. Recent worker messages, commands, output and file edits are stored locally in plaintext under `chats`, capped at 160 entries and about 256 KiB of content per thread. Archived threads retain this history. Outputs can contain sensitive data. Protect the profile and avoid secrets in prompts and logs.
- Worktrees share Git configuration, refs and system resources. Use trusted repositories, models, executable paths and CLI settings. Prism starts the installed [Codex app-server](https://developers.openai.com/codex/app-server/) over stdio. Sign-in stays in the official CLI. Only command and file approvals are interactive. Additional permission requests are denied and unsupported prompts can end the turn. Old terminal sessions without a saved Codex thread ID remain available for file review only.
- The local worker path is experimental. It uses an existing llama-server.exe and GGUF via a loopback Responses endpoint. Validate tool calls, permissions and networking on a disposable checkout before relying on this path. Planning remains hosted. No local inference engine or model is bundled.
- Startup checks are advisory. Prism compares public GitHub release metadata for Prism, Codex and Claude Code. It reads the Windows manifest used by [Google’s Antigravity installer](https://antigravity.google/cli/install.ps1). No automatic installations. No signed Prism release feed yet.
- When no job is active and the window has been idle for ten seconds, Prism requests [WebView2's low memory target](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19). The page stays open. Starting work, focusing the window, typing, clicking or using the wheel restores the normal target. The runtime controls how much memory it releases and may page some memory to disk. Older runtimes can ignore the request.
- Unexpected interruption requires manual inspection. Queued work that never acquired a worktree can be retried explicitly. A completed turn with no Git changes is flagged separately. There is no automatic retry after a usage reset or installer distribution yet.
- Open the executable from Windows or start development from a standalone terminal. If Codex reports an unavailable app runtime provisioning service, check the standalone CLI and its sandbox before retrying. Handle CLI setup and repository trust in Codex. Never disable the sandbox to resolve a setup error.

## Verification

```powershell
npm run build
npm test
node --test tests/live/report.test.mjs
npx playwright test
```

Rust tests use temporary Git repositories, simulated chat events and Windows file contention. Playwright runs Edge against synthetic workspace data. The default test suite and Windows CI do not need model accounts or prompts. To check the installed Codex CLI separately, run `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --test-threads=1`. This queries account allowance metadata through the CLI without submitting a prompt.
