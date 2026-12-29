# kawoosh

**tmux and neovim, collapsed into one process.**

kawoosh is a modal editor and a terminal multiplexer in one GPU-drawn window. Terminals, buffers and plugin panes are peers in the same splits, tabs and dock, and you drive all of them with vim's keys.

## Why collapse them

If you live in tmux with an editor per tab, every editor starts its own `rust-analyzer`, its own `tsserver`, its own everything. In kawoosh there is one process, so there is one language server per project, shared by every pane that looks at it. The same holds for buffers, search, history and sessions.

The terminal stops being a foreign country:

- `$EDITOR` in a kawoosh terminal opens the file in the pane next to it.
- Scrollback becomes a buffer you search and yank from with ordinary motions.
- Build output lands in a buffer, and `]q` walks the errors.

## Everything is text you can edit

- **The file manager is a buffer.** Rename, move, create and delete by editing the listing.
- **Project search results are a live multibuffer.** Edit the matches in place and the files change.
- **Diagnostics and references** open the same way.
- **What you yanked, deleted and visited is kept**, across restarts, in a working memory you can browse.

## Remote without a server

Edit on another machine over the `ssh` you already configured: files, terminals, builds and language servers run there. Nothing is installed on the host.

## Hackable all the way down

The file manager, pickers, project search, version control and settings panes are Lua plugins, written against the same API your `init.lua` gets. Settings are plain data. If you dislike how a built-in works, its source is the example for replacing it. Below Lua, a native extension — a shared library in C — reaches the same API by the same names, and can draw panes of its own (`:help lua`, "Native extensions").

## Batteries included

- Vim's editing (motions, operators, text objects, macros, `.`) with several selections: `<C-n>` adds the next match, `<C-j>`/`<C-k>` add carets on nearby lines, and Alt moves the selected text or selects syntax nodes.
- Language servers (diagnostics, completion, hover, rename, code actions, formatting, inlay hints) with one-command installs (`:lsp install`), and formatters.
- Tree-sitter highlighting for two dozen languages, more installed on demand (`:grammar install`), plus grammars of your own.
- Pickers for files, buffers, grep, symbols, commands and recent places.
- Version control: hunks in the gutter, review, blame and log.
- Splits, tabs, a dock, and tabs that scroll as a strip of columns; marks, jumps, sessions and workspaces.
- Terminals with prompt jumps for shells that mark their prompts.
- Markdown drawn rendered in the buffer that edits it.
- Secret files keep values masked and out of history. Use `:mask toggle` to show or hide values in the current file. With the caret on a secret, `yim` copies its full value to the clipboard and `vim` selects it. Secret yanks use concealed clipboard marks.
- Themes and fonts panes, with a lab that checks a theme's contrast.
- Start with `:tutor` to edit three words at once. Try `:tutor fork` to keep two leads open or `:tutor json` to reshape nested data. Each opens an editable scratch buffer.
- `:help workflows` shows how to narrow search results by example, review changes since a test passed and check which edits would survive a crash.

## Status

Young, single-author, and macOS-first; Windows and Linux builds exist but are less tested. Written in Rust on kui, a GPU UI toolkit built for it, and configured and extended in Lua 5.5.

## How it was built

Most of the code was written by an AI coding agent (Claude Code) under one person's direction. The design is the author's: what the editor is, how it should behave, and which trade-off wins were decided in conversation, one feature at a time, and each decision is recorded in `docs/design/` with the alternative it beat. Commit messages quote the request that started each change and the result of the full check (`cargo xtask verify`: formatting, clippy with warnings denied, every test) that it passed before merging. The author uses kawoosh daily, and most changes began as something that got in the way.

## Requirements

- The Rust toolchain pinned in `rust-toolchain.toml`, including rustfmt and clippy.
- A C compiler: Lua and the tree-sitter grammars are built from source.
- On Linux, `pkg-config` and the ALSA, Hunspell, Fontconfig and FreeType development libraries (`libasound2-dev`, `libhunspell-dev`, `libfontconfig-dev` and `libfreetype-dev` on Debian and Ubuntu).
- [kui](https://drydock9.qxuken.dev/qxuken/kui), the UI toolkit. Its crates come from crates.io at one exact pre-release. While `Cargo.toml` takes them by path (pointing at `../kui/crates/...`, during a kui round), clone kui next to this repository as `../kui`.
- Git LFS, for the shipped fonts under `assets/fonts` (about 250 MB). Run `git lfs install` and `git lfs pull` after cloning. Without them the app looks for Iosevka installed on the system, and otherwise draws in the system's monospaced font.
- `curl` for catalog downloads and Windows ConPTY, and `tar` for archives. The Windows terminal integration tests also exercise [Nushell](https://www.nushell.sh).

## Build and run

```sh
cargo run --release -p kawoosh            # open the last session
cargo run --release -p kawoosh -- PATH    # open a file, or list a folder
```

`kawoosh --help` lists every way in: `kawoosh test` for Lua tests, and the `edit`, `ex`, `theme` and `pick` commands that talk to a running kawoosh from one of its terminals.

On Windows `kawoosh.exe` is a GUI program, so that Explorer and the Start menu open it with no console window, and cmd and PowerShell neither wait for a GUI program nor read its output. The command line is `kawoosh.com`, a console program built as `kawoosh-cli` and shipped beside it, which runs `kawoosh.exe` and, for a command, waits and passes its output and exit code on; it starts the window and returns at once. cmd, PowerShell and nushell look a name up by `PATHEXT`, where `.COM` comes before `.EXE`, so with the folder on the `PATH` `kawoosh` is the console one there: `$d = kawoosh pick dirs`, `cmd`'s `for /f` and nushell's `cd (kawoosh pick dirs)` get the answer. Git bash finds `kawoosh.exe`, and waits for it and reads it as it does any program. Outside the app folder, `cargo build --release -p kawoosh` leaves it as `target\release\kawoosh-cli.exe`, to run where you would run `kawoosh`; a terminal of that build has it as `$KAWOOSH_BIN`.

As an app:

- macOS: `cargo xtask app` builds `Kawoosh.app` in `target/release` (or in a folder you name as the first argument). `--no-fonts` leaves the fonts out of the bundle. To use the CLI from a shell, link the binary onto your `PATH`: `ln -s /Applications/Kawoosh.app/Contents/MacOS/kawoosh ~/.local/bin/`. Built over an app a Kawoosh is running from, the new one takes its place and the running Kawoosh offers to relaunch into it. Use `cargo xtask app --install` to put it in Applications. The bundle advertises Kawoosh as an alternate editor for files and folders. Finder's Open With, a drop on the Dock icon and `open -a Kawoosh FILE` all open in the running window.
- Windows: `cargo xtask app` builds a `Kawoosh` folder in `target\release` (or a folder you name). Microsoft's console host goes in beside it (`conpty.dll`, `OpenConsole.exe`: a terminal's output arrives as the program wrote it, where Windows' own redraws it in pieces), downloaded once into `target\conpty`. `--no-fonts` leaves the fonts out, and `--install` puts it in `%LOCALAPPDATA%\Programs` with a Start menu shortcut, and registers it as an editor for your account. The `--install` build uses Setup for Explorer, Settings → Default apps and `kawoosh` in Run. It needs `makensis` on your `PATH` (`mise install --locked http:nsis`). What Explorer opens goes to the Kawoosh running already, its window brought to the front (`kawoosh --reuse PATH`), or starts one when none runs. It takes no file type from the app that is its default. Built while a Kawoosh runs from that folder — the one you build it in — the new one waits beside it (`Kawoosh.new`), and the running Kawoosh offers to relaunch into it: `:relaunch` quits, puts the new folder in place (or puts nothing back out of place when it can't) and starts it on your session. The same staging applies to `--no-fonts` builds. The folder also holds what a native extension is built against: `kawoosh.lib` and the headers in `include\`.
- Linux: `cargo xtask app` lays Kawoosh out under a prefix in `target/release/Kawoosh` (or a prefix you name as the first argument): `bin/kawoosh` and `bin/kawoosh-edit`, the fonts in `share/kawoosh/fonts`, the launcher's `share/applications/kawoosh.desktop` and its icon in `share/icons/hicolor`. `--no-fonts` leaves the fonts out, and `--install` puts it in `~/.local`, where the desktop's launcher finds it: Kawoosh is in Open with for each text type `kawoosh --languages` lists, and opens what it is handed in the running window (`kawoosh --reuse PATH`). It takes no file type from the app that is its default. For `kawoosh` in a shell, `~/.local/bin` has to be on your `PATH`. Installed over a Kawoosh that is running from there, the new one takes its place and the running Kawoosh offers to relaunch into it.
- Native extensions: `cargo xtask pack` writes an extension pack for each platform (macOS arm64, Linux x64 and arm64, Windows x64) into `target/pack/`: the headers, an example, the line that builds it, and on Windows the import library. Every platform is packed from any machine; a Windows pack needs `llvm-dlltool` or `zig`.

`:relaunch` quits as `:qa` does and starts Kawoosh again on your session, on every platform: the Kawoosh installed by then, so after a build or an install it is the new one, and with none it is the same one started afresh. `:relaunch?` says which.

## Open in Kawoosh

- **Finder**. Right-click one or more files or folders and choose **Services → Open in Kawoosh**. If the service is hidden, enable it under System Settings → Keyboard → Keyboard Shortcuts → Services.
- **Explorer**. Right-click a file, a folder or the background inside a folder and choose **Open in Kawoosh**. On Windows 11, look under **Show more options**. Explorer also offers Kawoosh under **Open with** for supported extensions.
- **Other apps**. If an app accepts a custom editor, select `Kawoosh.app` or `kawoosh.exe`. For a custom command, use `/Applications/Kawoosh.app/Contents/MacOS/kawoosh` on macOS or `%LOCALAPPDATA%\Programs\Kawoosh\kawoosh.exe` on Windows. Expand `%LOCALAPPDATA%` if necessary. Pass `--reuse` followed by the app's file or folder placeholder as one quoted argument. For tools that wait for edits, point `EDITOR` or `VISUAL` at `kawoosh-edit` in the same directory as the main executable (`Kawoosh.app/Contents/MacOS` on macOS). Apps with a fixed editor list need to add Kawoosh themselves.

Installing leaves existing file defaults in place. Run `:default-editor` to see which types already open in Kawoosh and `:default-editor on` to opt in.

## Releases

Run `mise install --locked rust` for the CI toolchain. Windows CI also installs `nu` for terminal tests and `http:nsis` to build the release installer.

Get the Apple silicon DMG, Windows x64 Setup, or Linux x64 or arm64 archive from [GitHub Releases](https://github.com/qxuken/kawoosh/releases).

- **macOS**. Open the DMG and drag `Kawoosh.app` into Applications. Kawoosh verifies notarization and the Developer ID team on each update.
- **Windows**. Run Setup to install for your account. Updates downloaded in Kawoosh use Setup to stage the new version. Running Setup yourself also works, including while Kawoosh is open.
- **Linux**. Extract the archive into a writable parent directory and run `Kawoosh/bin/kawoosh`. Keep the dedicated `Kawoosh` directory for in-app updates. The archive is built on Ubuntu 24.04 and requires the ALSA, Fontconfig and FreeType runtime libraries. Install `curl` for release updates. For system packages and source installs, use the package manager or build command that installed Kawoosh.

Startup update checks are off by default. To check for the latest stable version when a release install starts, add `update = { download = "ask" }` to the table in your personal `settings.lua`. Click **Update** in the title bar to download it, or choose `"auto"` to download releases automatically. Click the progress ring to open the log. You can run `:update` at any time to check for, download, and verify an update. When the update is ready, choose **Relaunch** in the title bar to install it and restore your session. You can also dismiss the button with **×** and run `:relaunch` later. On macOS and Linux, relaunch from the same session that downloaded the update.

Set `update.url` in your personal `settings.lua` to use an HTTPS mirror, or set it to an empty string to turn off release updates. It defaults to the GitHub latest-release API. A mirror serves GitHub-compatible release JSON with `tag_name`, `draft`, `prerelease`, and `assets`. Each asset provides `name`, `browser_download_url`, and `digest` in `sha256:<hex>` form. Include the optional asset `size` in bytes to show a download percentage and progress bar. Choose a source you trust to distribute the binaries. [GitHub release asset format](https://docs.github.com/en/rest/releases/assets)

Pushing a tag that matches the workspace version in `Cargo.toml`, such as `v0.0.1`, creates a draft GitHub release with all four packages and their SHA-256 checksums. A manual run of the `release` workflow builds all four packages and checks their names and checksums without publishing.

The Mac package is in a separate run linked from the `mac-build` job. After Windows and Linux finish, assembly checks the Mac result and retries up to five times if GitHub confirms that no runner took the job and no steps ran. The release uses packages from the same commit and stops on any build or signing failure.

## Configuration

Your configuration lives in `~/.config/kawoosh/` (or `$XDG_CONFIG_HOME/kawoosh/`):

- `settings.lua` returns a table of settings. It is data, not code, and is read again when you save it.
- `init.lua` is Lua code run at startup, and again when you save it: commands, keys, hooks, panes of your own.
- `fonts/` holds font files of your own, picked up as they are added.

A project can carry `.kawoosh/settings.lua` and `.kawoosh/init.lua`. A project's `init.lua` runs only after you trust it.

State (sessions, the memory, trusted files) is kept in `~/.local/share/kawoosh/state.db` (or under `$XDG_DATA_HOME`).

Environment variables override the paths:

| variable | what it names |
|---|---|
| `KAWOOSH_SETTINGS` | the settings file |
| `KAWOOSH_INIT` | `init.lua` |
| `KAWOOSH_STATE` | the state database |
| `KAWOOSH_FONTS` | the user fonts folder |
| `KAWOOSH_TYPES` | where the Lua type files for lua-language-server are written (default: a folder per kawoosh executable under `types` beside the state database) |

## Help

Inside kawoosh, `:help` opens the help pages and `:help TOPIC` goes to a page, a command or a key; `:tutor` opens a hands-on tutorial to practise on. The pages are the Markdown files in `kawoosh/help/`.

## Repository layout

| path | what |
|---|---|
| `text-buffer/` | the text storage: a persistent piece table, where a snapshot is a cheap clone |
| `doc/` (`kawoosh-doc`) | buffers, the edit journal, and layers of runs (syntax, diagnostics) carried through edits |
| `editor/` (`kawoosh-editor`) | the modal engine: views with selection sets, modes, the command registry, the keymap, settings |
| `term/` (`kawoosh-term`) | terminals: `alacritty_terminal` and a pty behind a grid of cells |
| `systems/` (`kawoosh-systems`) | background threads talking to the main loop over channels: io, files, search, tree-sitter, language servers, the state store, SFTP |
| `languages/` (`kawoosh-languages`) | what kawoosh knows about each language: how a file is recognised, its grammar and highlight queries |
| `lua/` (`kawoosh-lua`) | the `kawoosh` Lua API; `lua/lua/boot.lua` is its Lua half |
| `kawoosh/` | the application: the window, panes, terminals, commands, and the headless test harness |
| `kawoosh/lua/` | the bundled Lua plugins, and their tests in `kawoosh/lua/tests/` |
| `kawoosh/help/` | the in-app help pages |
| `assets/` | the shipped fonts (Git LFS) and the icons |
| `xtask/` | workspace checks, builds, packaging, releases and performance tools |
| `docs/` | the backlog, what is parked, and the design notes (`docs/design/`) |

## Development tasks

Run `cargo xtask --help` for the full list and `cargo xtask <command> --help` for options. The alias builds the workspace's unpublished `xtask` crate. You can run it from any workspace directory. Explicit paths are relative to the directory you run it from.

```sh
cargo xtask verify        # cargo fmt --check, clippy with warnings denied, every test
cargo xtask verify --fix  # format the tree instead of failing on it
cargo xtask lint          # pinned catalogs and formatting only
cargo xtask ci            # editor workflow for this host
cargo xtask lua-types     # requires lua-language-server
cargo xtask audit         # requires cargo-audit
```

Verification uses cargo-nextest when installed and falls back to `cargo test`. The headless harness runs the Lua plugin tests in `kawoosh/lua/tests/`.

Use `cargo xtask app --install` to install a local build for this host. Use `cargo xtask pack --platforms linux-x64,win32-x64` to build selected extension packs. The [catalog guide](docs/design/tool-catalog.md) covers explicit snapshot updates.

For performance work, `cargo xtask gen csv 500M` and `cargo xtask gen js 1723` write fixtures under `target/gen`. The windowed probes use isolated settings and state. Run `cargo xtask probe-fonts` or `cargo xtask probe-scroll FILE --families ",Victor Mono,JetBrains Mono"`. The empty family selects the bundled font.

The `release` subcommands run in GitHub Actions. They use the runner environment for native builds, installer checks, macOS signing, package verification and draft upload. `cargo test -p xtask` exercises the Mac retry rules offline.

## Design notes and the backlog

[docs/README.md](docs/README.md) is the map. In short:

- [docs/backlog.md](docs/backlog.md): what is wanted and not built.
- [docs/parked.md](docs/parked.md): what is set aside on purpose, and why.
- `docs/design/` records why kawoosh is shaped the way it is, one note per subject: [mvp.md](docs/design/mvp.md) the original design, [kui.md](docs/design/kui.md) the rebuild on kui, [keys.md](docs/design/keys.md) the default keymap, and one note for each feature since (search, marks, lists, themes, fonts, domains, memory, secrets, version control and more).
- [roadmap.md](docs/design/roadmap.md): the history, the steps in the order they were built.

## License

MIT; see [LICENSE](LICENSE). That covers kawoosh's own code and its icons. Two things in the tree keep their own licences:

- The fonts under `assets/fonts`: each family's folder carries its licence, the SIL Open Font License for most, MIT for Hack and the Nerd Fonts symbols.
- The indent and text-object queries under `languages/queries` taken from [helix](https://github.com/helix-editor/helix): MPL-2.0, as the first lines of each such file say.
