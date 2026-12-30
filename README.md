# Prism

A Windows desktop workspace for coordinating coding tasks in separate Git worktrees. The Rust and Tauri 2 host manages Git, native processes, scheduling and local state. React and xterm.js render the Vellum interface in WebView2.

**Early Phase 1 build.** Codex is the first supported CLI. Claude Code and Antigravity task adapters, automated reset handling, Kev routing and inline reviews are future work. This is an independent project.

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
3. Review and edit the proposed instructions. A single approval queues the batch. Each worker starts its own Codex terminal in a new worktree on a unique branch. Each approved task has one destination. CLI permissions remain in the terminal.
4. Exit Codex to end a worker. Inspect tracked and untracked files, review the work in your editor and commit wanted changes in the worker checkout. Accept a clean revision to release dependent tasks. Distinct dependency revisions require manual integration and replanning.
5. Archive keeps files. Removing a verified clean checkout requires a separate confirmation and retains its branch. Prism never merges or pushes your tasks.

## Operational limits

- Project state, including prompts, replies, paths and private notes, is stored in plaintext under `%LOCALAPPDATA%\dev.prism.workspace`. No automatic terminal transcript logging. Keep secrets out of prompts and notes.
- Worktrees share Git configuration, refs and system resources. Use trusted repositories, models, executable paths and CLI settings. Avoid switching providers or models in the interactive CLI. Prism cannot control activity inside the official client.
- The local worker path is experimental. It uses an existing llama-server.exe and GGUF via a loopback Responses endpoint. Validate tool calls, permissions and networking on a disposable checkout before relying on this path. Planning remains hosted. No local inference engine or model is bundled.
- Startup checks are advisory. Prism compares public GitHub release metadata for Prism, Codex and Claude Code. It reads the Windows manifest used by [Google’s Antigravity installer](https://antigravity.google/cli/install.ps1). No automatic installations. No signed Prism release feed yet.
- Unexpected interruption requires manual inspection. Automatic resume, installer distribution, full local-agent compatibility and full end-to-end model testing remain in progress.

## Verification

```powershell
npm run build
npm test
npx playwright test
```

Rust tests use temporary Git repositories and Windows ConPTY. Playwright runs Edge against synthetic workspace data. The default test suite and Windows CI do not need model accounts or prompts. To check the installed Codex CLI separately, run `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --test-threads=1`. This queries account allowance metadata through the CLI and opens, resizes and stops a temporary interactive terminal without submitting a prompt.
