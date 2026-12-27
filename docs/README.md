# kawoosh's docs

Three kinds of file, each with one job:

- **[backlog.md](backlog.md)**: what is wanted and not built. The one
  open list.
- **[parked.md](parked.md)**: what is set aside on purpose, why, and
  what would bring it back.
- **[design/](design/)**: one note per subject, saying why kawoosh is
  shaped the way it is — each decision with the alternative it beat,
  then what the build changed. A note's "Not built" or "Left" was
  true when it was written; the backlog and parked.md are what is
  true now.

[design/roadmap.md](design/roadmap.md) is the history: the steps in the
order they were built, 1 to 92. Code and notes cite it as "roadmap
step N".

How to use it is not here: that is the in-app help, `kawoosh/help/`
(`:help`, `:tutor`).

## Where it stands, 2026-10-07

mvp.md's nine milestones (2026-08-28), kui.md's eight (2026-09-15),
and the roadmap's 92 steps since are built, except folds (step 38,
parked). After step 92 the work has come as rounds on the notes: the
compile decisions 14–18, the language servers' initialisation and
incremental sync, and lua-boundary.md's thirteen rounds. 1,121
commits; 70 integration test files and 31 Lua test scripts.

## The design notes

### Foundations

- [mvp.md](design/mvp.md): the original design: tmux and neovim as one
  process, and its decisions.
- [kui.md](design/kui.md): the rebuild on kui, which replaces parts of
  mvp.md; the crate table.
- [kui-requirements.md](design/kui-requirements.md): what kawoosh asks
  of kui.
- [core.md](design/core.md): buffers, the journal, layers of runs (the
  `doc` crate).
- [domains.md](design/domains.md): where a process spawns and a path
  lives; ssh as a domain; a failed connection said in a toast.
- [disk.md](design/disk.md): a buffer against its file: the watch, a
  change reloaded or asked about, a growing file followed, a save on a
  mount without macOS's full sync.

### Keys and editing

- [keys.md](design/keys.md): the default keymap and the clusters behind
  it.
- [keymap-regroup.md](design/keymap-regroup.md): the regroup of
  2026-09-28 (LSP under `gr`, help under `<leader>i`).
- [local-maps.md](design/local-maps.md): maps local to a view, a
  buffer, a language.
- [selections.md](design/selections.md): helix's selections by a
  pattern.
- [substitute.md](design/substitute.md): `:s` previewed as it is
  typed, over the selection, with many carets.
- [pairs.md](design/pairs.md): auto-closing brackets.
- [comments.md](design/comments.md): `gc`, `gcc`, `gb`.
- [indent.md](design/indent.md): indentation from the syntax tree.
- [nodes.md](design/nodes.md): the syntax tree in Lua, text objects,
  `%`.
- [node-actions.md](design/node-actions.md): `g.`, actions on a node.
- [jumps.md](design/jumps.md): `<C-o>` `<C-i>`, the tab's trail.
- [wrap.md](design/wrap.md): soft wrap.
- [terminal-keys.md](design/terminal-keys.md): what a terminal pane's
  keys send.
- [terminal-cleanup-freeze.md](design/terminal-cleanup-freeze.md): safe
  Windows cleanup-output probes and the freeze they have not reproduced.

### Panes and the window

- [launcher.md](design/launcher.md): a new pane asks what it is for.
- [pane-placement.md](design/pane-placement.md): where a pane opens.
- [scrolling-tab.md](design/scrolling-tab.md): a tab as a strip of
  columns.
- [workspaces.md](design/workspaces.md): the directory per tab, the
  dock.
- [status.md](design/status.md): the title bar and tab strip.
- [statusline.md](design/statusline.md): the status line as modules.
- [breadcrumbs.md](design/breadcrumbs.md): the outline in the title
  bar.
- [menus.md](design/menus.md): a right-click's menu and the Mac's bar.
- [default-editor.md](design/default-editor.md): Kawoosh made the
  system's default editor for its text types, asked, and given back.
- [icons.md](design/icons.md): one set of icons and key caps.
- [screenshots.md](design/screenshots.md): the window's own pictures —
  `:screenshot`, `:screencast` — answered over the socket once written.
- [headless.md](design/headless.md): kawoosh with no window —
  `--headless`, driven over its socket with `ex`, `keys` and `wait`.

### Search and places

- [search.md](design/search.md): the project search over live
  multibuffers.
- [lists.md](design/lists.md): diagnostics and references as
  multibuffers.
- [marks.md](design/marks.md): the outline, marks, folds.
- [memory.md](design/memory.md): what was yanked, deleted and visited,
  kept.
- [matching.md](design/matching.md): the pickers' fuzzy matching, a
  space splitting the query into terms.
- [picker.md](design/picker.md): the picker's preview placed by its
  room; a walk rooted in an ignored directory, `<A-g>`, the walk's cap.

### Code

- [grammars.md](design/grammars.md): grammars built ahead, installed on
  demand.
- [injections.md](design/injections.md): a language inside a string,
  `` /* wgsl */ `…` ``, a template's `${…}` left to javascript.
- [lsp-rules.md](design/lsp-rules.md): a language's server, switched
  per project.
- [lsp-servers.md](design/lsp-servers.md): a server for every language.
- [tool-catalog.md](design/tool-catalog.md): server and formatter recipes
  with their own releases, offline snapshot and explicit refresh.
- [typescript-native.md](design/typescript-native.md): the native
  TypeScript server versus its newer compiler API, before an opt-in trial.
- [lsp-installs.md](design/lsp-installs.md): installs, and qd.
- [completion.md](design/completion.md): when completion asks, how it
  shows (a ghost, a popup), what it offers, snippets; designed, built
  in five rounds.
- [formatters.md](design/formatters.md): formatters, and what they say
  of indentation.
- [formatter-installs.md](design/formatter-installs.md): formatters
  installed as servers are, a kind beside them.
- [editorconfig.md](design/editorconfig.md): `.editorconfig` and the
  languages' ways.
- [compile.md](design/compile.md): compile commands, deduced, and their
  runs.
- [vcs.md](design/vcs.md): hunks, review, blame, history, worktrees.
- [mise.md](design/mise.md): mise task discovery and project environments through bundled plugin hooks.

### Buffers with a shape

- [dir.md](design/dir.md): the file manager after the listing (mvp.md
  5b): modes and owners as commands on the entries, the sort kept per
  directory and the last chosen for the rest, `:du here`.
- [markdown.md](design/markdown.md): the source, rendered.
- [secrets.md](design/secrets.md): masks, a private buffer, a register
  that forgets.
- [sqlite.md](design/sqlite.md): a database's pane.
- [man.md](design/man.md): `:man` into a buffer.
- [kitty-graphics.md](design/kitty-graphics.md): images in a terminal.
- The byte pane (`:hex`) and the picture pane (`:image`) have no note:
  roadmap.md steps 88 and 89 hold their design.

### Look and settings

- [memory-footprint.md](design/memory-footprint.md): controlled startup
  measurements and the cost of loading the bundled fonts.
- [themes.md](design/themes.md): a registry, a dark and a light, the
  pane.
- [fonts.md](design/fonts.md): the fonts pane and lab.
- [settings.md](design/settings.md): the settings pane.
- [pane-settings.md](design/pane-settings.md): settings local to a
  pane, `:setlocal`, a pane's own font size.

### Lua

- [plugin-panes.md](design/plugin-panes.md): what a Lua plugin can
  draw; the map of the API.
- [lua-boundary.md](design/lua-boundary.md): where Lua ends and Rust
  begins, the bundled plugins reviewed.
- [lua-types.md](design/lua-types.md): the API's types for
  lua-language-server, said at the source — typed Rust signatures,
  `---@param` in the Lua, classes beside their functions — and the
  ratchet holding the untyped at zero.
- [native.md](design/native.md): native extensions, a C ABI the kui
  way; rounds one to four built (Windows the fourth), and the
  extension pack (`cargo xtask pack`).
