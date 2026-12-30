# Working on Prism

For a multi-task implementation, use Superpowers’ `subagent-driven-development` skill when available. Give each implementation agent one scoped task with acceptance checks and a fresh context. Keep unrelated changes out of its commit. Coordinate writes to shared files and don't ask workers to launch their own reviewers.

Use a fresh, read-only reviewer for each completed task, and review the integrated changes before delivery. Reviewers should use the `ponytail` skill. Return separate verdicts for requirements and code quality. Check for missing tests, data loss, concurrent work, unnecessary complexity and performance regressions. Cite concrete problems by file and line. Send blockers back to the implementer and verify the fixes.

If skills or delegation aren't available, follow the same checks directly and say which independent checks were skipped. Never install a plugin or start a paid CLI just to get a reviewer. A worker or reviewer already assigned one task should stay in its assigned role.

Keep provider authentication in the official CLIs. Run live tests only with approval and disposable profiles. Use GPT-6 Luna for live Codex tests. Keep the desktop idle private working set below 100 MiB.

Run `cargo fmt --manifest-path src-tauri/Cargo.toml --check`, `cargo test --locked --manifest-path src-tauri/Cargo.toml` and `node --test tests/live/report.test.mjs` for desktop changes. See [desktop validation](tests/live/README.md) for Windows fixtures.
