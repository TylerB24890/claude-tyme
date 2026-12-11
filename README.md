# Claude Tyme

Claude Tyme is a macOS terminal built around Claude Code. The terminal uses a rich-text style input with complete mouse cursor control.

Written in Rust with egui for the UI and `alacritty_terminal` for the terminal itself. What started as a project for improving my Rust skills has turned into my daily driver for working with Claude Code.

## What it does

- Grouped terminal tabs (optional) with Claude Code status indicators for the given tab.
- Rich text input box with full history, completion and syntax highlighting. Place your cursor and select text using your mouse as a normal text input would.
- A file explorer and a code editor with `tree-sitter` highlighting. Language servers for TypeScript and PHP download on first use. Saving runs the project's own ESLint, Stylelint, Prettier or PHPCBF if the project has them.
- Diff panel with a built-in code review UI for commenting on lines and sending back to Claude for follow up. Works inside and outside git repositories.
- Diff panel shows uncommitted files by default, with a "Branch" tab to show all files in the current branch diffing from `HEAD`.
- A search bar (⌘K) for actions and project files.
- Dedicated Claude Worktree's using the "New Claude Tab in Worktree" action.

## Requirements

- macOS
- Rust 1.95 or newer
- zsh as your shell
- Claude Code
- Node and PHP if you want the language servers and project tools for those languages

## Building

Run it from source:

```sh
cargo run
```

Or build the app and install it to `/Applications/Claude Tyme.app`:

```sh
scripts/bundle.sh
```

The script builds a release binary, wraps it in an app bundle, signs it locally and replaces any copy already in `/Applications`.

### Keeping macOS permissions

macOS ties permissions such as Screen Recording to the app's signature. By default the script signs ad hoc, and that signature changes on every build. macOS then treats each build as a new app and asks for the permission again.

To keep permissions across builds, create a signing certificate once:

1. Open Keychain Access.
2. Choose Keychain Access → Certificate Assistant → Create a Certificate.
3. Name it `Claude Tyme Local Signing`.
4. Set Identity Type to "Self-Signed Root" and Certificate Type to "Code Signing".
5. Click Create.

The script uses that certificate when it finds it. The first build asks if `codesign` may use the key. Choose "Always Allow". Then grant the permission one more time.

The certificate only helps on your own Mac. It does not let the app pass Gatekeeper on another machine.

## The Claude Code plugin

Claude Tyme learns what Claude is doing through a small plugin of hooks in `claude-plugin/`. Without it the terminal still works, but tabs won't show Claude's status and the diff panel can't track Claude's edits outside a git repo.

Install it from inside Claude Code:

```
/plugin marketplace add /path/to/this/repo/claude-plugin
/plugin install claude-tyme@claude-tyme
```

Claude Code runs hooks from a cached copy of the plugin. If you change anything in `claude-plugin/`, bump the version in its `plugin.json` and update the plugin, or Claude Code keeps running the old copy.

## Development

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

App data lives in `~/Library/Application Support/claude-tyme`. That includes saved sessions, the list of trusted projects and downloaded language servers.
