# Backlog: what is open

The one list of work that is wanted and not built. Everything set aside
on purpose — waiting for use to ask, declined, out of scope, or
blocked on kui, a platform or an upstream — is in
[parked.md](parked.md) instead, with the reason. What was built, and in
what order, is the history in [design/roadmap.md](design/roadmap.md).

Gathered 2026-10-07 from the roadmap's tracks and steps, every design
note's "Not built", "Left" and "Open", and the personal todo, each
item checked against the code. A design note's "Not built" was true
when it was written; this file is what is true now. When an item is
built, it leaves this file and the commit says so; when one is
parked, it moves to parked.md with its reason.

Each item names where its design is. "Small" marks what is under an
afternoon.

## Runtime and tooling round, 2026-11-12

- **Scoop cleanup window freeze**: reported while Nushell ran cleanup of
  roughly 30 GB of old LLVM versions. Safe ConPTY output and isolated
  metadata-deletion probes, including a watched directory pane, did not
  reproduce it. Obtain a trace from the actual native-window failure
  before choosing a terminal fix.
  ([terminal-cleanup-freeze.md](design/terminal-cleanup-freeze.md))

## Editing and keys

- **Bound completion work when syntax results arrive.** In a headless
  release run on 10,000 Rust functions, a typing frame requested 11.2 MB
  on the UI thread when `completion_outline` materialized the symbols.
  A separate `completion_words_indexed` refresh requested 2.3 MB.
  Measure these frames separately from ordinary inserts. Check repeated
  vector growth, cloned labels and index rebuilding in
  `kawoosh/src/completion.rs`. Keep a regression check for the peak
  alongside the steady typing budget. ([completion.md](design/completion.md))

- **`'a` and `` `a `` as an operator's motion** (`d'a`, `y`a`). The
  marks are normal-mode bindings only. Small. ([marks.md](design/marks.md),
  "Built", round two)
- **`%` on more blocks**: `repeat … until`, grammars whose keywords
  are named nodes, an injected language's blocks; and `%` finding the
  next bracket on the line when the caret is on none, as vim does.
  ([nodes.md](design/nodes.md) Decision 10)
- **`]F` `[F`** to a function's end, and walks over the other text
  objects; only `]f` `[f` exist. ([nodes.md](design/nodes.md) Decision 9)
- **Text objects for Lua**: `kawoosh.node.objects("function")`.
  ([nodes.md](design/nodes.md) Decision 9)
- **`]]` `[[` outside a man page**: nothing binds them elsewhere yet
  (a markdown heading, a function). Small. ([keys.md](design/keys.md),
  "]x / [x")
- **A node action: conditional ↔ ternary**, per language — the second
  round, if missed. ([node-actions.md](design/node-actions.md),
  Decision 7)
- **Lua's unclosed keyword blocks indent**: `function f()` inside an
  ERROR still gets the fallback; a `(ERROR "function" …)` pattern in
  lua's `indents.scm` is the fix. Small. ([indent.md](design/indent.md)
  Decision 7)

## Panes and pickers

- **`:picker files|grep here` from a terminal** uses the working
  directory, not the terminal's: `here_dir()` knows it in Rust, but
  `kawoosh.term` gives Lua only `send`. Small. (roadmap.md, "Panes
  and pickers")
- **`<C-w>x` across tab and dock**: `pane swap` trades panes on one
  side only. Small. (roadmap.md, "Panes and pickers")
- **⌘-hover in an editor pane**: the terminal's underline and hand
  cursor over a link, in an editor pane too. (roadmap.md step 49)
- **The dock's panes kept by a session**: only `dock_open` and
  `dock_ratio` are saved. ([workspaces.md](design/workspaces.md),
  roadmap.md "Workspaces")
- **A dock task ending or failing in another workspace says so** in
  the title bar. In the recommended shape of step 32, never carried
  into the note. (roadmap.md, "Workspaces")
- **`layout.column_width` as a kui size** (a clamp, a percentage); it is
  still the `Width` enum. ([launcher.md](design/launcher.md) Decision 8)
- **The picker's frame when a 100k-file walk lands** (108 ms): a row
  list kept in the engine and lent to Lua.
  ([lua-boundary.md](design/lua-boundary.md), "Open")

## Buffers with a shape

- **Hex**: the pane restored by a session (`session = false` in
  `hex.lua`); search off the frame's thread (`fs.find` runs on it);
  encodings other than ASCII in the text half. (roadmap.md step 88)
- **Pictures**: the pane restored by a session; a checkered ground
  under a transparent image; EXIF orientation; an animated picture in
  a markdown buffer (its first frame is drawn); tiles for an SVG past
  the 4096 px cap; a change stamp finer than a second. (roadmap.md
  step 89)
- **Manual pages**: a page rendered again when its pane is resized
  (or opened beside at the new width in one step); a page's section
  heads in `grs`. ([man.md](design/man.md), "Not built")

## Search, lists and marks

- **Results that follow their query** after edits, searched again
  live; today `⏎` searches again. ([search.md](design/search.md)
  Decision 10)
- **A mark in a multibuffer**, on the source's line: `m` there still
  says the buffer is no file. ([marks.md](design/marks.md), "Beside
  the search")

## Code: grammars, servers, formatters

- **Completion, after its five rounds** (all built 2026-10-17): a
  candidate's `textEdit` range and `additionalTextEdits` (an
  auto-import); a `:snippets` command; the signature's parentheses read
  from the syntax tree. ([completion.md](design/completion.md), "Built")
- **`textobjects.scm` shipped by kawoosh-grammars**: kawoosh reads
  them, the builder ships none (builder, compile check, samples).
  ([grammars.md](design/grammars.md), "Text objects, 2026-10-03")
- **`; extends` in a user's own `queries/NAME/`**: a user file still
  replaces the builtin one. ([grammars.md](design/grammars.md), "Built")
- **Libraries added through `kawoosh.language` in `:grammars`**: they
  are missing from the pane. Small. ([grammars.md](design/grammars.md),
  "Built")
- **A server's `rangeFormatting`**, for a selection.
  ([formatters.md](design/formatters.md), "Left")
- **A formatter's config made after a buffer opened**: the indent is
  probed again only when the path or the settings change.
  ([formatters.md](design/formatters.md), "Left")
- **Formatters run on a real project**: prettier, biome, stylua, ruff,
  taplo and shfmt are checked against their docs only. Verification.
  ([formatters.md](design/formatters.md), "Left")
- **`.editorconfig` for a file on an ssh host** is not resolved.
  ([editorconfig.md](design/editorconfig.md) Decision 3)

## Version control

- **Blame asked again after a second of stillness**, as Decision 7
  says; today on save only. `kawoosh.on_tree` is the hook it lacked.
  Small. ([vcs.md](design/vcs.md) Decision 7, "Built")
- **Conflict washes in a multibuffer**: a review's excerpts show a
  conflict's lines unwashed. ([vcs.md](design/vcs.md), "Not built")

## Terminal

- **Hover motion reported** (mode 1003, motion with no button held).
  ([kui.md](design/kui.md), implementation notes)

## Memory

- **A moments flush that meets another process's lock waits on the
  frame**: two Kawoosh processes on one `state.db` (the kawoosh
  project's `run` tool's dev build shares it unless `KAWOOSH_STATE` is
  set) — a second writer holding the lock 150 ms of every 200 made the
  `moments` lap 11.5 and 89 ms at 1.3–1.6 ms on a CPU, SQLite's busy
  handler sleeping 1, 2, 5, 10, 15, 20, 25… ms up to `BUSY_MS` (250).
  The shape of the 13 and 70 ms reported 2026-10-14, not reproduced
  with one process (flush 0.4–0.8 ms, its eviction look 0.25 ms). The
  flush already keeps its deltas for the next tick; not waiting at all
  on the frame (busy 0 for the flush and a history's save, the session
  at quit still waiting) is the change, once the `on cpu` column shows
  a user's spike to be a wait. ([memory.md](design/memory.md) Decision
  3, "Two processes, one db")
- **The edit journal pruned**: `Journal::prune` runs only in a test,
  so a buffer's journal grows for its life.
  ([kui.md](design/kui.md), implementation notes;
  [core.md](design/core.md))
- **Co-occurrence**: the files that were open beside this one, from
  the session layouts. Wants a note of its own first.
  ([memory.md](design/memory.md), build order item 5)

## Lua and plugins

- **The status line's 20 ms worst** (reported 2026-10-14, in a big
  repository with many untracked files): not reproduced — 0.25 ms
  worst in a 40 000-file repository with the user's settings and font,
  under sixteen busy loops, with a 23 MB heap; its Lua is `vcs`'s and
  `status`'s segments, a text measured per module. The `on cpu`
  column says next time whether it computed or waited (a page read
  back in after the window was away). Not the collector
  ([lua-boundary.md](design/lua-boundary.md) Decision 12).
- **A listing's ids as payloads only**: `ids` still mirror the tracked
  lines in Lua. ([lua-boundary.md](design/lua-boundary.md), "Open")
- **What typing the API found** (2026-10-17, comments only were
  changed): `buf.line_count` counts a trailing newline's empty line
  and `buf.lines`/`buf.line` do not, and `buf.line(0)` answers line 1;
  `buf.private` takes a handle only where its siblings take a name too;
  `picker.spans` needs `theme` as a third argument and errors without
  it; `search.lua` passes `kawoosh.search_replace` a callback its doc
  does not have; `vcs.root(fs.parent(path))` can index `roots[nil]` at
  the file system's root; `kawoosh.store(ns).set` keeps a table's Rust
  `Debug` text; `kawoosh.icon`'s `color` takes an integer only, not a
  `#rrggbb`. Each small. ([lua-types.md](design/lua-types.md), "Built")
- **The launcher as a contribution slot**: `kawoosh.launcher`, a
  module the launcher's layout names, its contributions placed with the
  pane and its origin — and whether it replaces `launcher.layout`'s Lua
  modules. ([plugin-extensions.md](design/plugin-extensions.md)
  Decision 3, "Open")
- **`kawoosh.status` as a contribution**: whether a segment becomes
  sugar over `kawoosh.contribute`, the fitting of the status line's path
  kept. ([plugin-extensions.md](design/plugin-extensions.md) Decision 4,
  "Open")
- **A plugin's components for other plugins**: picker's list as a
  `picker/list` another plugin places in its own pane — an API kawoosh
  documents, or kui's mechanism only. ([plugin-extensions.md](design/plugin-extensions.md),
  "Open")
- **A native extension's pane title and status line slots**: a C
  extension's `kui_ext_contributions` reach a slot only while a Lua
  plugin contributes to it too — kawoosh draws a slot's row only for
  the slots it knows a plugin fills. Its own list of the native ones'
  is the fix short of kui F219. Small.
  ([plugin-extensions.md](design/plugin-extensions.md), "What the
  building changed")
- **A pane's title bar contributions keep the keyboard on the pane**: a
  click on one is tested only in the status line, which keeps it; the
  pane's title bar row has no `keep_focus`. Small.
  ([plugin-extensions.md](design/plugin-extensions.md))
- **A focus ring for a control inside a pane**: every pane's sink says
  `focus_ring` transparent (kui C93, the title bar shows the pane's
  focus), which turns kui's ring off for everything under it too — a
  Lua view's button reached by Tab shows none. A wrapper under the
  sink that sets the theme's ring back, if a view's Tab stops are
  wanted. Small. (commit 43cc3bd3, the alpha.68 pin)
- **Native extensions, round five**: a `kawoosh-ext` crate for Rust
  authors, when the first asks. Rounds one (the loader, `kw_call`,
  `kw_fn`, `:extensions`), two (native panes, `kw_wake`), three (the
  parity test, the typed buffer doors) and four (Windows: the exports,
  `kawoosh.lib` shipped, a run there) are built.
  ([native.md](design/native.md))

## Look

- **`icon =` on a `kawoosh.status` segment.** Small.
  ([icons.md](design/icons.md), "Not yet")
- **A spinner for "running"**, and the strings still standing in for
  icons (`‹ 2`, `⏎`, the theme check's report, the message line) drawn
  as icons. ([icons.md](design/icons.md), "Not yet")

## Remote

- **A reconnect that reopens the master's pane by itself.**
  ([domains.md](design/domains.md), "Built")

## The app

- **The window's size kept by a session** (its position waits on kui,
  in parked.md). ([kui-requirements.md](design/kui-requirements.md)
  §10)
- **A notices file in the built apps** for the Rust dependencies and
  the Windows folder's conpty files. Small. (commit a1c8f7e, the
  licence)
- **A beep on a failed motion**; the terminal's bell is built.
  Small. ([kui-requirements.md](design/kui-requirements.md) §9)
- **UTF-8 boundaries in the buffer**: whether an edit off a char
  boundary is refused or rounded, decided deliberately.
  ([core.md](design/core.md), "Deliberately not here")
