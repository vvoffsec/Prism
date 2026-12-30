# Phase 1 validation

Windows x64, Codex CLI 0.180.0, Git 2.48.1, Rust 1.94 and a release build of Prism. [Live test instructions](tests/live/README.md) are separate from credential-free CI.

## Hosted execution

A read-only Codex coordinator proposed independent tasks. The harness reviewed their count and dependencies, replaced the proposed text with fixed test instructions and approved batches through the desktop UI. The live run used GPT-6 Sol. No provider API key, direct model endpoint or CLI login files were needed.

- Two concurrent workers edited the same relative path in separate checkouts. Each ran its own Node assertion, which wrote a distinct result marker. A follow-up in one terminal added a file only to that checkout.
- Four further workers repeated the exercise at the same base with four different expected values. The driver switched among them 20 times. After three workers exited, the remaining worker reran its check and was stopped through Prism.
- A seventh worker passed after the model availability check, terminal environment and lazy renderer changes. The verifier checked the expected branch name, base, content and test marker independently for every retained worker.
- Six fixture repositories had distinct private notes, staged and unstaged versions of the same file and an untracked source-only file. Source HEADs, staged blobs, working files and Git status remained unchanged. The source-only file was absent from every worker checkout. These checks cover Git isolation, not containment of arbitrary commands.
- An earlier attempt found a terminal compatibility warning and an unavailable sandbox provisioning service in a nested app launch. Neither job counted as a pass. Prism now declares the terminal type explicitly. Use a standalone launch with a working Codex sandbox. A normal CLI exit alone cannot establish that a task passed.

## Resource observations

The table uses point samples from a single instrumented release session before the lazy renderer change. Each interval had the indicated number of live workers. Process membership can change between samples. CPU is a share of total logical processor capacity. Memory is private working set in MiB, including WebView2, CLI subprocesses and their observed descendants. Peaks are simultaneous samples. GPU allocations are separate and should not be added to RAM.

| Live workers | Samples | Prism mean | CLI trees mean | Combined mean | Combined peak | CPU mean / peak | GPU allocation peak |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 28 | 275 | 145 | 420 | 560 | 2.6% / 10.8% | 75 |
| 2 | 54 | 222 | 284 | 506 | 899 | 6.5% / 21.9% | 98 |
| 4 | 61 | 287 | 537 | 824 | 1,128 | 9.7% / 31.1% | 112 |

The four-worker interval reached 48 processes and 1,384 MiB of private committed bytes. GPU counters reported shared memory and zero dedicated bytes. With the test driver attached, returning to zero workers left seven Prism and WebView2 processes, averaging 272 MiB across 243 samples. No Codex process remained in the tree. This exceeded the 200 MiB cold-idle target during the warm session. Restarting the same profile without the driver averaged 130.7 MiB, peaking at 131.5 MiB, and 0.015% CPU over 69.6 seconds after 60 seconds of warm-up. Restart and instrumentation both changed, so the comparison cannot attribute the whole difference to the driver.

Time to an interactive six-project list was 1.9 seconds on the first automated launch. It includes WebView2 driver attachment. The final frontend loads the terminal separately, reducing initial JavaScript from about 581 to 250 kB before compression. These figures do not predict GPU-intensive local inference or long-running builds.

## Automated regression checks

The Windows suite exercises native ConPTY, four parallel terminals, missing executables, a stalled renderer, cancellation with a full output queue, duplicate approvals, dependencies, model and allowance gates, interrupted work, offline update states and protected cleanup. A deterministic burst writes over 1 MB through a real terminal. The renderer withholds acknowledgements at 32 frames. Delivery resumes to the final marker or cancels without waiting for the renderer. The in-flight payload cap is 256 KiB per thread, independent of xterm scrollback and serialization overhead.

The Edge tests use synthetic IPC and check the project view, edited task approval, hidden terminal cursor response, switching, draft preservation, themes, Usage and Updates. Public Windows runners exercise compatible builds and fixtures only.
