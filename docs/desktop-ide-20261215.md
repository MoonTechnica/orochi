# The window as a place to work: editor, source control, palette (2026-12-15)

Until this date the desktop window watched and talked: a file was read, never changed
([`files-pane-design.md`](files-pane-design.md) R3 named editing a non-goal), git was read, never
written, and every command was a button to find. This records what was added on top, measured
against Orca 1.4.310 as installed on the same machine, and — separately — what was verified and how.

Nothing here changes what an agent may do. Every write below is the **person's own**: a key they
pressed or a button they clicked in the window. No agent is given a tool that reaches any of it, and
none of it is offered to a paired phone (`remote.rs` lists what a phone may call; these are not on it).

## What was built

| | What it is | Where |
|---|---|---|
| **Editor** | A file tab is a CodeMirror 6 editor: syntax colours, search, folding, bracket matching, ⌘S. The side pane's viewer stays a quick read, now coloured. | `desktop/src/vendor/codemirror/` (`entry.js` is ours), `drawFileTab` in `app.js` |
| **Save** | `tree_write` writes an **existing** file inside the conversation's folder through a temporary file and a rename, keeping its permissions. The save names the modification time the text was read at; a file that changed since is refused, and the window offers *Load theirs* / *Keep mine*. A file read only in part (over the read limit) or binary is not editable. | `files::write`, `Client::tree_write` |
| **Unsaved text** | Kept per conversation and path while the window is open: a redraw, another tab, another conversation lose nothing. A tab with unsaved text shows a dot, and closing it asks. Not kept across a restart of the window. | `buffers`, `closeTabAsking` |
| **Diff** | *Changes* in a file tab compares the text with the last commit side by side (unified where the tab is narrow), unchanged stretches folded. | `tree_original` (`git show HEAD:./path`), `OrochiCode.diff` |
| **New file, new folder, rename** | From the tree's context menu, by name; never over an existing entry, never outside the folder, never into `.git`. An open tab follows a renamed file. | `files::create`, `files::rename` |
| **Source control** | The Changes pane's *Working tree* scope: staged and unstaged files, stage / unstage (one or all), discard or delete after a confirmation, a commit message and Commit (⌘↵; with nothing staged it commits everything, and says so on the button), Push / Publish branch, Pull (fast-forward only), switching to another local branch or making a new one from the branch's name, and a pull request through the `gh` the person is signed in to. | `desktop/src-tauri/src/scm.rs`, `drawWorkingTree` |
| **Comments on lines** | Asked for under the line, in the page. They were asked with `window.prompt`, which a Tauri webview does not have, so in the installed app the feature did nothing. | `askNote` |
| **Code in messages** | A fenced block has its language, a Copy button and colours. Patches in Changes are tinted by side, the sign kept so colour is not the only signal. | `codeBlock`, `colour` |
| **Command palette** | ⌘K: commands, conversations, files of the open conversation and what was said, in one list; every Settings page is a command. | `// Palette` in `app.js` |
| **Shortcuts** | ⌘/ lists every key; ⌘, Settings; ⌘N new thread. | `SHORTCUTS` |
| **Message box** | A draft per conversation (text kept across a restart); `/` runs a window command and is never sent; `@` also finds files by name; ↑ in an empty box brings back what was sent; Esc in an empty box stops the turn. | `syncDraft`, `SLASH` |
| **Appearance** | Settings → General: light / dark / system, text size, language (the window opens again in it). | `drawGeneral`, `applyTheme` |
| **Japanese** | About 150 labels that were shown in English in a Japanese window now go through the word table, including the static page's hints and screen-reader names. | `WORDS.ja`, `LABELS` |

### Rules the git commands keep

- A path is checked lexically before git sees it (no absolute path, no `..`, nothing under `.git`), and
  always follows `--`, so a file named like an option is a file.
- `GIT_TERMINAL_PROMPT=0` and `GIT_EDITOR=true`: nothing waits for a keyboard nobody is at. A push that
  needs a credential the machine does not have fails with git's own words.
- Pull is `--ff-only`. A merge or a rebase is not something a button decides.
- Discard is `git checkout --` for a tracked file and `git clean -fd` for one git never saw, each after the
  window's confirmation. There is no undo, and the dialog says so.
- A pull request pushes the branch first and is opened as the account `gh` is signed in to. The form says
  it is public where the repository is.

## What was not built

No model or route picker (the standing decision of 2026-12-11). No merge, rebase, stash, blame or history
editing; no
language server, so no go-to-definition or diagnostics; no multi-file search-and-replace; no editing from
the phone.

## Verified, and how

| | |
|---|---|
| **Automated tests** | `desktop/tests/ui.test.mjs` (the page against a fake DOM): palette, shortcuts, drafts, slash commands, the note form, source control, the tree's new entries. `desktop/src-tauri/tests/files.rs`: save, the stale-save refusal, paths refused, create, rename, the committed side of a diff. `desktop/src-tauri/tests/scm.rs`: stage, unstage, commit, discard, option-like names, publish and push against a real bare remote, switching branches. |
| **Seen in a browser** | The editor, its diff, source control, the palette and both themes, in `preview.html` served over http with recorded answers, light and dark, in Japanese. |
| **Not verified** | **The installed window.** Nothing above was run inside the Tauri webview (WKWebView): the editor's loading under the app's CSP, ⌘S not being taken by the system, IME input in the editor, and the save round trip through the real commands are untested there. The fake DOM never loads the editor, so the UI tests cover the plain-text fallback and not CodeMirror itself. A pull request was never opened against GitHub (`scm::pull_request` has no test; it would need a network and an account). Windows and Linux were not built. |
