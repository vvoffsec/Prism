# Reading and reviewing in Prism

A worker chat should answer three questions in order. What did the worker say? What actually changed? Where can I check the rest?

## What shaped the interaction

- Claude Code's desktop designers describe developers switching among parallel tasks, using session status to decide where to return, and inspecting work beside the conversation. Prism keeps project navigation and the thread tree visible while the center column moves between chat and a focused review. [Anthropic desktop redesign](https://claude.com/resources/articles/claude-code-desktop-redesign) and [desktop documentation](https://code.claude.com/docs/en/desktop).
- Codex gives file rows an expand target and lets readers attach a comment to a specific line. In Prism the entire filename row toggles a short excerpt. Review changes opens a new snapshot at the selected path, where line notes belong. [OpenAI review pane](https://developers.openai.com/codex/app/review).
- Windows recommends grouping by proximity. Linear describes lowering the visual weight of surrounding navigation. Prism gives prose the center column, puts tool output behind a quiet action row, and keeps a worker's reply field and Send together. [Windows content spacing](https://learn.microsoft.com/en-us/windows/apps/design/style/spacing) and [Linear UI refresh](https://linear.app/changelog/2026-03-12-ui-refresh).
- Progressive disclosure works best when the next level is obvious. A change count and the first excerpt offer immediate evidence. An explicit review action leads to the complete file list. [Nielsen Norman Group](https://www.nngroup.com/articles/progressive-disclosure/).

## What makes this Vellum

The warm palette and serif headings alone are common in generated interfaces. Other recurring choices include identical cards around every object, decorative gradients and repeated all-caps labels. These are tendencies, not reliable tests of authorship. [Anthropic frontend design guidance](https://github.com/anthropics/skills/blob/main/skills/frontend-design/SKILL.md).

The distinctive part of Prism is the transition from the worker's account of the work to evidence from the checkout. An inset prompt and its signature distinguish the user's words. The worker writes on the page, with a small Prism mark, model name and time. A ruled file list ends the conversation. Only edited lines have full-width change tints, with explicit signs and line numbers so color is optional. The branch underneath expands to show the full worktree details.

The following are Prism's logical layout sizes, chosen from native window replays. They are not measurements of proprietary desktop apps.

| Element | Size | Line spacing |
| --- | ---: | ---: |
| Worker prose | 14.5 | 22 |
| User prompt | 14 | 21 |
| Tool detail in a collapsed row | 12 | 17 |
| Diff excerpt | 12.5 | 18 |

## Native text and the Windows title bar

The Rust host parses assistant and coordinator replies with CommonMark. Blood measures the inline runs with the same native faces it draws. Short code spans stay together. Fenced blocks have a language label and a separate copy action. Copy on the speaker still returns the original message. Links show their destination as text. Prism never loads remote images or interprets HTML. Messages above 32 KiB and messages with too many layout rows fall back to plain text. Long paragraphs can lose inline styling to keep rendering bounded.

The title bar combines the Prism home action, File, Edit and View menus, project sidebar toggle, history and workspace controls. Back and forward track the last 64 project and thread transitions for this window. Alt+Left and Alt+Right traverse them. Ctrl+B toggles project navigation. On narrow windows it opens as an overlay.

Each Windows caption button occupies 46 by 44 logical pixels, with its glyph centered. The same dimensions drive hover and mouse handling. The center title and a 48-pixel strip between app actions and the caption controls remain draggable. The host still handles resize borders, the maximize and restore state, and Snap Layout hit testing. [Microsoft title bar guidance](https://learn.microsoft.com/en-us/windows/apps/develop/ui/controls/title-bar).

## Scope and checks

The preview compares the current worker checkout to its original task base. It covers the thread across turns. It does not attribute edits to one message. Git runs locally and asynchronously. Chat retains at most six file summaries with five excerpt rows per file. The first file starts open. Omitted files explain why a preview is unavailable. Counts include changes beyond the excerpt. Clicking Review changes reads the checkout again and finds the selected path even if the list was reordered. Existing review limits and stale-feedback checks still apply.

Use the [native tests](tests/live/README.md) to replay a saved multi-file task in both themes. Check the conversation, second file, review, expanded command and worktree. The offline Phase 3 acceptance test also switches files, checks that an unsent message survives, and rejects stale feedback. It measures idle private working set after returning to All Projects.
