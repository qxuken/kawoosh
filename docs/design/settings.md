# Settings: a panel to find a setting, see it and change it

Status: decided and built 2026-09-29 (roadmap step 72), in the four
rounds of the build order; "Built" at the end says where the build
departed from the text. Asked: "i think it's
time to make settings into user-facing panel with search good ux,
etc". Two calls were the user's, asked before this note: a change
made in the panel goes **into the file** (the user's `settings.lua` or
the project's), and the panel **replaces** the devtools Settings tab.
Every other call is taken here, with the alternative it beat, and is
the user's to overturn.

## What there is

- **The devtools Settings tab** (`settings.rs`, `:settings`): the
  four layers from the one that wins down, each source's leaves as
  `path = value`, a file's name a click from opening it, the default
  layer folded, the effective tree with where each value came from, a
  boolean there a switch flipped for the session, and a *reload*
  button. It is a debugger's view. It cannot be searched, says nothing
  about what a setting does, and a change it makes is gone at the next
  launch.
- **What a setting is**: `Settings::schema()` (the defaults' leaves
  and the declarations over them, `Decl { kind, doc }`), with the kind
  one of `Bool`, `Int`, `Float`, `Str`, `OneOf(words)`, `List`, `Open`
  (a table whose keys are the user's) or `Size`. The engine's own
  defaults carry **no doc**: what each does is a comment in
  `Settings::new` and a line of `help/settings.md`'s table. The
  declarations from the shell and the plugins have one.
- **What changes a value**: a settings file saved (the watch reloads
  its layer), `:set` (the session's), `kawoosh.opt` (the session's, or
  the user's from `init.lua`), and the themes and fonts panes (the
  session's, with `y` copying the line that keeps a pick). Nothing
  writes a settings file for the user. `:settings user` and
  `:settings project` open one, from a template when there is none.
- **To build on**: `tree-sitter-lua` in `kawoosh-languages`; a Lua
  pane (`kawoosh.view`) with a field (`ctx.field`), local maps, and
  `env.reveal`, as the launcher, themes and fonts panes use.

## Decisions

### 1. A pane of its own, over a door of data; the devtools tab goes

`:settings` opens the **settings pane**, `settings.lua` among the
bundled plugins, a Lua view like `:themes` and `:fonts`. It opens as a
column beside the focused one (half the width), so a change is seen on
the code at once. `:settings QUERY` opens it with the search filled
(`:settings font`). `<D-,>`, the macOS key for an app's settings,
opens it too, and so does `<leader>,`, the same comma without ⌘. `:settings user`, `:settings project` and
`:settings reload` stay what they are.

The pane reads `kawoosh.settings` (Decision 9), the same door a
statusline or a user's own pane would read. The devtools tab is
removed, and its jobs move into the pane: every value's origin, the
value in each layer (Decision 4), the files and the reload (Decision 8).

*Beat:* drawing the panel in Rust as the tab was. That is quicker to
wire, but it is the one pane a user could not reshape, and it is the
pane about reshaping the editor.
*Beat:* keeping the tab for debugging, the user's call.

### 2. Every setting says what it does, in its declaration

Each default of the engine's gets its doc beside its value, one line
in the voice of `help/settings.md`'s table. `Settings::new` declares
it where it sets it, so `schema()` has a doc for every setting. The
same line then reaches the language server's types
(`types::settings_meta`), which today show a bare `integer` for
`tabstop`. The shell's and the plugins' declarations already have one.

A doc may name its **choices' meaning** after a colon, as the table
does (`` `tab`: the tab's buffers, `all` ``); the pane shows the doc
as it is.

Settings are grouped into **sections**, and the sections are data in
the plugin: `kawoosh.settings.sections`, a list of
`{ name, doc, paths }`. `paths` holds names and prefixes (`"font."`),
and a setting goes to the first section with a match. The shipped
sections: Editing, Look, Layout, Status line, Code, Search & lists,
Files, Terminal, Memory & secrets, Remote. A setting none of them
names (a plugin's own) goes to **Other**, under the plugin's prefix. A
config adds or reorders sections by changing the list.

*Beat:* a `section` field in each declaration. It would put the
grouping in Rust, and one plugin's setting could not be moved without
declaring it again.

#### Auto installer

Declare each built-in policy once in `INSTALLER_SETTINGS` in
`editor/src/settings.rs`. The declaration supplies its path, action and
help text. The order of the declarations is the default section order.
For example, a new managed tool could register an update setting with

```rust
InstallerSetting {
    path: "debuggers.update",
    action: InstallerAction::Update,
    doc: "Check for updates to managed debuggers.",
},
```

`Install` starts at `ask`. `Update` starts at `never`, including
`update.download`. The declaration gives the setting its choices and
makes it available to the pane, search filters and `:installer` commands.
Each subsystem still implements its own work and reads `transfer_policy`
so a project can suppress a policy without enabling automation.

Extensions opt in through `kawoosh.setting(path, { installer = "install" })`
or `installer = "update"`. The declaration registers a new policy with
the same choices, default, filters and bulk actions. The extension reads
`kawoosh.opt(path)` and implements the action. Registration resolves the
policy in the published settings immediately so even the first callback
respects project suppression. Reloading the declaring init file removes
its old registrations while preserving saved preferences.

`installer.default` is an optional fallback for every registered policy,
including future ones. A project can suppress a policy with `never`.
Otherwise the first explicit value wins in this order.

1. The individual session setting, then the individual user setting.
2. The session default, then the user default.
3. The built-in default for that action.

`Settings` resolves these values in its effective tree. The raw layers
keep only explicit choices so the pane can show which rows inherit.
Changing the default preserves explicit choices. The three preset
commands remove individual choices and set the default in a single
edit. `:installer inherit` removes only the individual choices. Earlier
files with every policy set keep those explicit overrides.

Lua receives the action on each policy row. The built-in section carries
`batch = "installer"` so its name can change. **Clear overrides** appears
in user scope only when every policy and the default row are visible.
A matching name, choice list or custom section cannot add a write target.

### 3. A row per setting, its control by its kind

A setting is a row: its name, its doc under it (wrapped, muted), and
its control on the right.

| kind | control |
|---|---|
| `Bool` | a switch; `<CR>` or `<Space>` or a click flips it |
| `OneOf` | the words as chips, the one in effect lit (empty shown as *none*); `h` `l` step through them |
| `Int`, `Float` | the number with `−` and `+`; `h` `l` step it (by 1, by 0.1 for a float), `<CR>` types one |
| `Str`, `Size` | the value in mono; `<CR>` or a click edits it in place, `<CR>` keeps and `<Esc>` drops |
| `List`, `Open` | the value summarised (`{ "text", "gitcommit" }`, `9 entries: prettier, biome, …`) and **edit in file**, which opens the file at the key, the key added first when the file has none |

The name is the **path**, as a settings file spells it
(`font.size`), with its last part bold. A title in words
("Font size") was considered and beat: the path is what the user
types in the file, in `:set`, and in a search. Two names for one thing
is one too many.

**Which rows there are.** A leaf of `schema()` is a row. Under an
`Open` table, only a scalar or list directly under it is a row
(`theme.dark`, `lsp.inlay_hints`). The table's entries (`format.prettier`,
`lsp.rust`, `secrets.masks.env`, `language.go`) are summarised in the
table's own row, so the pane does not list `format.prettier.cmd` as a
setting.

A row set by any file or by the session has a **bar** on its left edge
in the accent, and says where its value came from (`user`,
`project · repo/.kawoosh/settings.lua`, `session`). A default says
nothing: silence is the default.

### 4. What is under the value: a row opens to its layers

`<Tab>` (or a click on the origin) opens the cursor's row to show the
value in each layer, from the one that wins down:
`session —`, `project 2 · repo/.kawoosh/settings.lua:4`,
`user 4 · settings.lua:12`, `default 4`. A file's line is a click to
that line. This is the devtools tab's effective table, one setting at
a time, where a user asks it.

A row whose value is set **above the scope** (Decision 5) says so in
the row, not only when open: "project sets `2`, over this". The
session's value gets a **clear** action (`:set PATH!`). Otherwise a
change in the panel would be written and then not seen.

### 5. A scope: which file a change goes to

At the top, two chips: **user** and **project**, each with its file
under it (`~/.config/kawoosh/settings.lua`,
`repo/.kawoosh/settings.lua`, or *not yet: created on the first
change*). A change is written to the scope's file. The default is
**user**.

The project's file is the innermost `.kawoosh/settings.lua` above the
working directory, else one in the working directory, as
`:settings project` chooses. On a host (domains.md) the project chip
is off, since a project's settings stay local.

A change written into the scope's file also **takes the session's
value at that path out**. You changed the setting where you meant to,
and a leftover `:set` or a pick in the themes pane would hide it. A
change is said on the echo line: `font.size = 14 · settings.lua`.

*Beat:* a scope per row. That is more clicks, and the rarer case (one
setting for the project, the rest for you) is served by switching the
chip. *Beat:* a *session* scope. `:set` is that, and it is one `:`
away.

### 6. A change goes into the file, through its syntax tree

`settings_edit.rs` edits a settings file's text. It parses with
tree-sitter-lua, finds the table the chunk returns, and walks it by
the path's parts: a field `name = …` or `["name"] = …`, the last one
when a key is there twice, since Lua keeps the last. The changes are
splices, so the comments, order, spacing and every other line stay as
the user wrote them.

- **Set, key there**: the value's expression is replaced
  (`size = 13` becomes `size = 14`). A computed value
  (`size = base + 1`) is replaced too. The panel's row said it was
  computed, and the new value is what was asked for.
- **Set, key not there**: at the deepest table on the path that
  exists, a field for the rest is added: `size = 14` in `font = { … }`,
  or `font = { size = 14 }` in the returned table. A table written
  across lines gets the field on a line of its own, at its siblings'
  indentation, a comma added to the last one when it has none. A
  one-line table gets `, size = 14` before its `}`.
- **Reset** (Decision 7): the field is taken out with its comma, and
  its line when it had the line alone. A table left empty by it is
  taken out too, if it holds no comment.
- **A value spelled in Lua**: booleans, integers, a float with its
  point (`1.0`), strings in double quotes with escapes, lists
  `{ "a", "b" }`, tables `{ key = v }` (a key that is no identifier as
  `["key"]`).
- **A file that returns something else** (`return M` built across
  statements, a function's result): kawoosh follows one step, a
  `local NAME = { … }` returned by name. Past that it does not guess.
  It says "settings.lua builds its table in code: change it there" and
  opens the file at the `return`.
- **A file not there yet**: written from the template
  (`SETTINGS_STUB`) with the field in it, `.kawoosh/` created for a
  project's.

**Open in a buffer.** When a buffer holds the file, the edit goes to
the buffer, as one undo step. A buffer with no unsaved changes is then
written, so the file on disk and the buffer agree. A buffer with
unsaved changes gets the edit and is left unsaved, and the echo says
`settings.lua has unsaved changes: the change is in it, :w applies
it`. The user's own changes are never written for them.

**Applied at once.** After a write the layer is reloaded in the same
frame, quietly: the echo line, not the corner's reload note. The
watch then sees the write, and a file whose text is what kawoosh
wrote is not reloaded again.

*Beat:* a generated file (`settings.lua` all kawoosh's, the user's
own lines in another). That is two files where there was one, and the
file is the user's; its comments are theirs.
*Beat:* writing the whole table back from the tree. Every comment
gone, and `size = base + 1` turned into `14` for a change to another
key.

### 7. Reset takes the key out of the scope's file

`r` (or the row's ↺, shown where the scope's file sets the key) takes
the field out of the scope's file (Decision 6), and the value falls to
the layer below. `R` does the same for every row the search shows,
after a confirmation that names the count and the file. Neither
touches the other scope's file. A value from there says so, and the
chip changes scope.

### 8. Search first; the keys of a list

The pane opens with its **search** focused, in insert mode. Typing
filters at once, and `<Esc>` hands the keys to the rows (normal mode),
as the launcher's query does. `/`, `i` or `a` go back to the search.

A query's words must **all** match, each anywhere in the row's path,
doc, section name or current value, case aside. A word matching the
path fuzzily also counts (`fsz` finds `font.size`). Rows are ranked
path-matches first, then in section order. A section with no row left
goes, and the head counts `12 of 148`. A word that starts with `@` is
a filter: `@modified` (set by a file or the session), `@user`,
`@project`, `@session` (set there), `@bool`, `@number`, `@text`.
The installer filters are `@installer` for the whole group, `@install`
for missing tools and `@update` for updates. They combine with the
other filters and search terms.

| key | what |
|---|---|
| `j` `k`, `<Down>` `<Up>`, `<C-n>` `<C-p>` | the cursor a row down or up (from the search too) |
| `gg` `G`, `<C-d>` `<C-u>` | the first and last row, half a page |
| `]]` `[[` | the next and the previous section |
| `<CR>`, `<Space>` | flip a switch; edit a text or a number in place; open a list's or a table's file |
| `h` `l`, `-` `+` | step a number or a word |
| `r` | reset: out of the scope's file |
| `x` | clear the session's value |
| `<Tab>` | the row's layers, open or closed |
| `gf` | the scope's file at the key |
| `u` `p` | the scope: user, project |
| `m` | `@modified` on and off |
| `y` | copy the line that sets the row's value (`font = { size = 14 }`) |
| `q` | close |

On a pane wide enough (80 columns of the chrome's text), the sections
are listed down the left, the cursor's section lit, a click the
section's first row.

The pane's foot lists the **files** each layer read (the user's two,
every project file, each a click to open) and a **reload** button,
where the devtools tab had them.

### 9. `kawoosh.settings`, the door

For the pane, and for any pane of a user's own:

- `kawoosh.settings.list()`: every row of Decision 3, in schema order:
  `{ path, kind, choices, doc, default, value, origin = { layer, file },
  set = { default, user, project, session }, entries }`. `kind` is Lua's
  word (`boolean`, `integer`, `number`, `string`, `size`, `list`,
  `table`, `choice`). `entries` is an open table's names.
- `kawoosh.settings.layers(path)`: the value in each layer, with each
  file and line that sets it.
- `kawoosh.settings.files()`: `{ user = { path, exists },
  project = { path, exists, all = { … } }, init = { … } }`.
- `kawoosh.settings.write(path, value, { scope = "user" | "project" })`
  and `kawoosh.settings.reset(path, { scope })`: Decision 6's edit,
  answered on the echo line. `value` is checked against the kind
  first: a word not a choice, a size that does not parse, or a
  string for an integer is refused, with the reason.
- `kawoosh.settings.sections`: Decision 2's list.
- `kawoosh.settings.state()`: what the pane shows, for a test.

## Not now

- **A language's own values** (`language.go.tabstop`): a `@go` filter
  that shows the rows a language can set, and writes into
  `language.go`. The rows and the edit take it without change. Asked
  for when use asks.
- **Editing a list or a table in the pane.** They open the file,
  which is a better editor for them than a form.
- **Undo in the pane.** A reset or the file's own undo covers it. A
  change made with the file closed has only the reset.

## Build order

1. **Docs and sections.** A doc for every default in `Settings::new`
   (the help table's lines, the comments'). `kawoosh.settings.list()`,
   `layers()` and `files()`. Tests: every setting in `schema()` has a
   doc; `list()` over a user file and a session value.
2. **The edit.** `settings_edit.rs` with its unit tests (set, add
   nested, add into one-line and multi-line tables, reset with its
   line and an emptied table, duplicate keys, comments kept, a local
   returned, refused shapes, a new file). Then `write` and `reset`
   through a buffer or the disk, the layer reloaded quietly, the
   watch's echo skipped, the session's value taken out. Tests in
   `kawoosh/tests/settings.rs`.
3. **The pane.** `kawoosh/lua/settings.lua`: search, sections, rows,
   controls, the layers under a row, scope, keys, foot. `:settings`,
   `:settings QUERY`, `<D-,>`. The devtools tab and its click handling
   removed. `kawoosh/lua/tests/settings.lua`.
4. **The words.** `help/settings.md`'s "The Settings tab" becomes the
   pane's section, the roadmap's step 72.

## Built

2026-09-29, the four rounds in order. Where the build departed from the text:

- **Sections.** Files became "Files & tools", since `tools` and
  `run.command` sit there. The Look section names the font's
  settings one by one, so the family and size come first rather than
  `font.chrome_size` by the alphabet. There is one Other section, not
  one per plugin prefix.
- **Ranking.** Within a section, a row scores more for a word in its
  path than in its doc. Words that run together in the path
  (`font size` in `font.size`) score more again, and a shorter path
  wins a tie.
- **The scope keys.** `u` and `p` run `settings scope user` and
  `settings scope project`. `settings user` and `settings project`
  are the commands that open the files, and the pane's own must not
  shadow them.
- **Not built:** `R` (reset every row the search shows) and a click on
  a row's origin to open its layers. `<Tab>` opens them. Both wait for
  use to ask.
- **Found on the way:** a Lua view opened from `init.lua` crashes
  kawoosh at startup (a stale view in the tab strip), `:themes` as well
  as `:settings`. That is not this note's, and was filed on its own.
- **The door** is documented in `help/settings.md`, as `kawoosh.fonts`
  and `kawoosh.themes` are in theirs, and not in the types file.

Tests: `settings_edit.rs`'s seventeen; `kawoosh/tests/settings.rs`
(the door writing, resetting, refusing, through a buffer, into a new
project file, listing with layers; the pane driven by its keys);
`kawoosh/lua/tests/settings.lua` (search, filters, walking, sections, a
project write, the layers).

### From use, 2026-09-29

- **A session scope**, the third chip and `s`, overturning Decision
  5's *beat*: a change there is `:set`'s (checked against the kind as a
  file's is), a reset `:set PATH!`, and the row shows the value in
  effect.
- **A reset keeps its place.** Under `@modified` a reset row stopped
  matching, left the list, and the cursor fell to the first row. Now a
  change the pane made keeps every row it showed, and the list does not
  move, until the query changes.
- **Every layer that sets a row marks it**: the layers named on the
  row, the scope's in the accent, and a muted bar where only another
  layer sets it, so what `@modified` keeps is always marked.
- **Filters by key**: `<A-m>` `<A-u>` `<A-p>` `<A-s>` from the search
  and the rows, the key on each chip. Room and a hairline between the
  chips and the list; a note's value cut at 48 characters.
- **`⌥u` never arrived.** On a Mac a dead key held with Option (⌥u,
  ⌥e, ⌥i, ⌥n, ⌥`) was a composition — kui allows IME on every window
  — so the keymap never heard `<A-u>`, the editor's `<A-i>` `<A-n>`
  included. kui F113 (the Option keys as Alt, winit's
  `set_option_as_alt`) and `keys.option_as_alt`, `left` by default, so
  the right ⌥ still types `ü`; declared every frame. kawoosh builds
  against kui by path (`../kui-f113`) until a release carries F113.
  *Amended 2026-10-27*: the right ⌥'s plain characters reached no
  pane either — ⌥- came as the chord on `-` with no `–` (the em dash
  question, 2026-10-25). kui F195 (alpha.68) gives a composing Option's
  press its character beside the chord: insert mode and the prompt type
  it once no binding takes the chord, and a terminal sends it as a
  terminal whose Option is not Meta does, `–` and not `ESC -`.

### From use, 2026-10-07

- **The input method where text is typed.** kui F125 (alpha.41,
  from kawoosh's wish list) turns a window's input method off:
  no composition, no dead key waiting, and on a Mac no press-and-hold,
  so a held `j` repeats and `j` is no IME's syllable. kawoosh declares
  it every frame where the keys are commands — normal, visual, an
  operator's motion, a pane's keys, the launcher — and leaves it on
  where text is typed: insert mode, the prompt and every field, the
  character `r` `f` `t` wait for (`CharArg::Typed`; `m`'s key is a
  key), a terminal's pty. `keys.input_method`, `text` by default,
  `always` for the old way. The roadmap's "press-and-hold toggle
  (kui's)" is this, and the README needs no `defaults write -g
  ApplePressAndHoldEnabled`.

### From use, 2026-10-19

- **A list's known words are switches.** Asked as "maybe we can add
  toggles inside settings?" for `memory.hosts` (workspaces.md Decision
  15), whose words are the domains — a list nobody wants to spell out in
  a file. `kawoosh.settings.options[path]`, a function giving the words
  a `List` may hold, turns Decision 3's summary into a chip a word, lit
  (`✓`) while the scope's list holds it; the words the list has that
  the function did not give are chips too, so each can be turned off.
  A click turns its own; on the cursor's row `h` `l` move a ring along
  them and `<CR>` turns the ringed one — the `OneOf` row's keys, one
  word at a time. **edit in file** stays beside them. Each turn writes
  the whole list into the scope's file. The function is called as the
  row is drawn, so it is cheap: `memory.hosts`' reads
  `kawoosh.domains()`, which `:settings` fills by `domain publish` (new)
  as the pane opens — the switches a frame later.

  *Beat:* a picker of the words with a multi-select — a second surface
  for one row; the words in the declaration (`Setting` choices for a
  list) — the domains are known to the shell at run time, not to the
  engine's schema.
