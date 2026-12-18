# Compile commands, deduced

The bundled [mise plugin](mise.md) also supplies project tasks through
the compile-kind extension point, with asynchronous discovery on local
and connected domains. Its environment provider supplies tools and
language servers with the project's variables and tool PATH.

Status: written 2026-09-26 from the user's ask — "compile commands
deductions from lsp's, maybe some heuristics like cargo project or
package.json files", and then "makefiles/justfiles as well"; round two
the same day, "let's read the memory" and "i also sometimes make
build.nu files with arguments" (Decisions 2 and 6); round three,
from "propose a way to pass arguments. i often use `yarn pw
...some-project-path`" and "we probably need custom compile commands
that i can call", shaped over three exchanges (Decision 7); the keys
in `*compile*` and `:c` 2026-10-02 (Decision 8); a monorepo's
packages in the picker 2026-10-05 (Decision 9); the buffer named
for its command, then a buffer a command and directory, the same day
(Decisions 10 and 11); the colours, the head and how long it took
2026-10-06 (Decision 12); the end said once, a location's pane and
the session the same day (Decision 13); the note's "Not built"
2026-10-07 (Decisions 14–18); the picker's order and cargo's release
profile 2026-10-09 (Decisions 19 and 20); a compile in an empty
pane and chains of steps 2026-10-16 (Decisions 21 and 22); the
line completed in the command line, carapace for a program's own
arguments, 2026-10-17 (Decision 23), and Decision 16's `nu` asked
on Decision 23's job the same day; the packages walked on a job, a
shell line's program from the PATH, 2026-10-20 (Decisions 9 and 23
amended); every run stopped at quit 2026-10-21 (Decision 24);
`:compile here` 2026-10-23 (Decision 25), its bare form a prompt and
`%` a plugin pane's file 2026-10-29 (Decision 25 amended). The calls
below are taken here, each the user's to overturn. Amends mvp.md
Decision 5c (compile mode), whose `:compile` ran what it was told or
`compile.command`, and said "compile what?" otherwise.

## What there was

- **A bare `:compile` needed `compile.command`.** A project without a
  `.kawoosh/settings.lua` saying it had to have its command typed, every
  time, though its `Cargo.toml` or `package.json` said what it builds
  with.
- **The compile's directory was guessed apart**: the outermost
  `Cargo.toml`, `package.json` or `Makefile` in the repository, the same
  for every command — `make` in a crate under a Makefile'd repository
  ran at the top.
- **Nothing listed what a project can run**: its scripts, its recipes,
  its targets.

## Decisions

### 1. A project's commands are read from its files, ranked by its server

`kawoosh/src/deduce.rs` walks from the caret's file (in `*compile*`,
from where its command ran; with no file, from the working directory)
up to the repository's root — the nearest `.git`; outside one, up to
the home directory, not into it — and reads what it finds, each kind
once. A host's path is not read, each look a round trip there; a
compile on a host is typed or set, as before.

| file | commands | where |
|---|---|---|
| `Cargo.toml` | `cargo check` `build` `test` `clippy`, `run` for a binary; then `build --release`, `run --release` for a binary (Decision 20) | the outermost, the workspace — cargo prints its paths from there |
| `package.json` | `<pm> run SCRIPT` per script; `<pm> exec tsc --noEmit` beside a `tsconfig.json` with no script that runs `tsc` | the nearest; the package manager by its lockfile (`pnpm-lock.yaml`, `yarn.lock`, `bun.lock[b]`) or `packageManager`, else npm |
| `justfile` `Justfile` `.justfile` | `just`, `just RECIPE` per public recipe, its `#` comment as the why | the nearest |
| `build.nu` | `nu build.nu [SUB]` for a script's `main` and `main SUB` (an `alias "main SUB"` too), else `nu -c 'use build.nu; build NAME'` per `export def` of a module; the comment above as the why (Decision 6) | the nearest |
| `Makefile` `makefile` `GNUmakefile` | `make`, `make TARGET` per plain target, a `##` or preceding `#` comment as the why | the nearest |
| `CMakeLists.txt` | `cmake --build build` once `build/CMakeCache.txt` is there, `cmake -B build` | the outermost |
| `go.mod` | `go build ./...` `vet` `test` | the nearest |
| `pyproject.toml` | `pytest`, `mypy .`, `ruff check` as its `[tool.*]` tables configure them, under `uv run` beside a `uv.lock` | the nearest |
| `build.zig` | `zig build`, `zig build test` | the nearest |

**The language server ranks them.** The kinds whose file is among the
caret buffer's server's root markers come first, in the markers' order
— the effective `ServerDef`, `lsp.NAME.roots` included (lsp-rules.md):
a `.rs` file's server roots at `Cargo.toml`, so `cargo check` leads; a
`.ts` file's at `tsconfig.json` / `package.json`, so the package's
scripts do; clangd's at `CMakeLists.txt` and `Makefile`. In a
repository holding a Tauri app, the same `<leader>cc` checks the crate
from a `.rs` buffer and builds the frontend from a `.tsx` one. Then the
task runners (`just`, `make`), which a project keeps as its own front
door; then the rest nearest first. A buffer with no server — or no
file — ranks by nearness alone.

Within a kind, the ones that answer "does it build" come first: a
script named `check`, `typecheck`, `build`, `lint`, `test` in that
order, then the rest by name (`dev` and `start` last — they do not
end); a Makefile's and a justfile's default first, then in the file's
order.

Beaten: a language → toolchain table in the shell (the server's markers
already say it, and a user's `lsp.NAME.roots` moves it with them);
asking a server — rust-analyzer's `experimental/runnables` is the one
that answers, and only for Rust, asynchronously; it can join as a kind
later (it joined the picker, Decision 18). A plugin API of deducers: the list reaches Lua as data
(`kawoosh.compile_offer()` while the picker is open) and `kawoosh.compile`
runs anything; a deducer registry waits for a second use (Decision 17
since).

### 2. A bare `:compile` runs the project's word, else again, else the first

1. `compile.default`, when the settings say one — the project's word
   (`compile.command` before round three; Decision 7).
2. Else the command last compiled in this workspace — typed, picked or
   deduced: `:compile cargo test`, then `<leader>cc`, tests again;
   emacs's `recompile`. **Read from the memory** (round two): the
   `tool` row every compile already made (memory.md round four, its
   meta the command and its directory), under the memory's workspace —
   what is pending of it, else the store's. So it holds across
   launches, and forgetting the row in `:memory` forgets it here: one
   record, not a second map beside it.
3. Else the first deduced that runs as it is (Decision 1; one wanting
   arguments is the picker's), the message saying what and why:
   `cargo check (Cargo.toml)`.

`:compile?` says which of the three it would be.

### 3. `:compile pick` (`<leader>cC`) lists them

A picker of `compile.default`, the named `compile.commands`, the lines
run here (newest first; Decision 7), and every deduced one, a command
listed once, in the tiers of Decision 19: the command, what said so (`Cargo.toml`,
`web/package.json`) muted beside it, the preview its directory, its
why (the script's body, the recipe's comment) and how it is declared
(a `def`'s signature, a recipe's line). `<CR>` runs it (`:compile pick
N`); `<C-e>` puts it in the prompt to add arguments first (`:compile
edit N`).

### 4. A direct line runs in the tab's working directory

A deduced command carries its directory (Decision 1's "where"). A typed
or set line instead runs in the tab's working directory: `:compile cargo
test` and `:compile make foo` do not move to a workspace, Makefile or
package the caret's file suggests. A named command's explicit `cwd` and
a chain's scope still win; `:compile here` (Decision 25) is the way to
run relative to the pane in front. The locations in a run's output
resolve against the directory it actually ran in.

*Amended 2026-10-31*, the user: direct lines had moved to the deduced
program kind's directory; the predictable base is the tab's, with the
pane-relative form explicit.

### 5. tsc's locations are locations

`src/a.ts(3,5): error TS2322` — how `tsc` prints when it is not on a
terminal — reads as `src/a.ts:3:5` wherever a location is read
(`location_at`): `]q` walks a `tsc --noEmit` the way it walks cargo.

### 6. `build.nu`, and commands that want arguments

A `build.nu` is read two ways, as nushell runs it. With a `main` it is
a script: `def main` is `nu build.nu`, `def "main binary"` is `nu
build.nu binary`, and `export alias "main test" = test` is `nu build.nu
test`; its other defs are helpers. Without one it is a module, as
`use build.nu` takes it: each `export def NAME` is `nu -c 'use build.nu;
build NAME'` (`build` is the module's name, the file's), a plain `def`
a helper, an alias a second name for a row already there. The comment
above a def is its why; its signature, from `def` to the `]`, the
preview's detail — each flag with its type, default and comment, as
the file wrote it.

The signature is read for one thing more: a **positional parameter
with no default** (not `name?`, not `name = …`, not a `--flag`, not
`...rest`). A command with one cannot run as it is, so a bare
`:compile` passes over it and the picker's `<CR>` does not run it: it
opens the prompt on `:compile CMD ` with the caret where the arguments
go — inside the quote of a `nu -c '…'`, since after it they would be
nu's. A justfile's recipe with a parameter without a default is the
same (offered now, where round one hid it). Flags are never required,
so no row is made per flag: `<C-e>` opens any row in the prompt the
same way, and the preview lists what there is to add.

Beaten: running `nu` to ask for the signatures (`scope commands`) — a
process per `:compile`, and a module's top level evaluated to answer;
the file's text says it. A row per flag or per completion of a
parameter (`entry: string@examples`) — too many rows, and the
completer is code.

### 7. Commands by name, `%`, and the lines run

**The settings name commands.** `compile` is a closed table of options
and one open table of the user's commands:

```lua
compile = {
  default = "pw",                   -- a :compile line: a name, or a command
  commands = {
    pw = "yarn pw %",               -- a string is its command
    e2e = { cmd = "yarn pw", args = true, doc = "a path to finish" },
    web = { cmd = "yarn build", cwd = "apps/web" },
  },
  deduce = true,                    -- Decision 1's files read; on unless false
}
```

- **`:compile NAME [ARGS]`** runs `NAME`'s command with the words after
  it appended — `:compile e2e e2e/login.spec.ts` is `yarn pw
  e2e/login.spec.ts`. Names first: a name hides a program of the same
  name, since the user wrote it; `pick`, `edit` and `kill` are the
  command's own. `kawoosh.compile(line)` reads a line the same way.
- **`compile.default`** is a line, not a command: `"pw"` is `:compile
  pw`, `"cargo build --workspace"` itself. It sits beside `commands`,
  not in it — a setting of compile mode, not one of the commands.
- **`args = true`**: called with nothing after it, the command is not
  run but put in the prompt, `:compile e2e ` with the caret at its end.
- **`cwd`**: a relative one is the project's whose `.kawoosh/settings.lua`
  said it, joined in Rust; from the user's file or `:set`, the caret's
  project's (its `.kawoosh`, else its repository). Without one, the tab's
  working directory (Decision 4).
- **Why a table inside the table**: step 34's declared settings flag a
  misspelt key (`compile = { comand = … }`) and give the language
  server its types. A table of the user's names has to be open — any
  key goes — so commands straight in `compile` would open it all, and
  a command named `deduce` would be an option. `compile` stays closed;
  `commands` is the one open table (`table<string, any>` to LuaLS).
- **`compile.command` is gone**, not aliased: a file still setting it is
  told `compile.command is now compile.default` (the undeclared-key
  toast, worded as a move). This repository's `.kawoosh/settings.lua`,
  the `compile` tool (`tools.lua`, `kawoosh.compile_default()`: the
  default made a command line; none when it has a `%`, which a terminal
  has no file for) and the tests moved with it.

**`%` is the file, from where the command runs.** As `:!` has it
(`%`, `%:h`, `%:t`, `%%` a `%`, each quoted), but a path under the
command's directory is written from there: in `apps/web`, `%` from
`apps/web/e2e/login.spec.ts` is `'e2e/login.spec.ts'` — what a test
runner filters by and what reads in the header. Put in when the line
runs, so `pw = "yarn pw %"` is always *the file I'm in*; a `%` with no
file (in `*compile*`) says so and runs nothing.

**The lines run are kept, exactly.** The memory's `tool` row for the
compile (Decision 2) holds the last ten lines run in the workspace with
their directories, newest first, as they ran — `%` put in, the name's
command spelled out. A bare `:compile` runs the first again: after
`:compile pw` from a spec, `<leader>cc` from the code under test runs
*that spec*, not `yarn pw src/Button.tsx`. The two meanings stay apart
without a switch: the setting is a template, the memory a record. The
picker lists the lines after the named commands, `last run here` then
`recent`; a line that is a named command's is listed once. (Decision 19
puts the lines run here above the named commands, and the ones run
elsewhere below everything.)

**npm's `--`**: `npm run pw path` gives `path` to npm, not the script,
so arguments after an `npm run X` go past a `--` — appended to a name,
and in the prompt `<C-e>` opens; yarn, pnpm and bun pass them on.

**`<Tab>` after `:compile `** completes the names, then paths from the
directory the line will run in — `:compile pw e2e/lo` in `apps/web`
from anywhere. (Decision 23 adds the picker's lines and a program's
own arguments.)

**A trusted `init.lua` says where in code.** `settings.lua` is data (no
`kawoosh` in its sandbox); a project's `init.lua`, once trusted, has the
API and writes the same project layer with `kawoosh.opt`. It is told
where it lives — `kawoosh.project` is `{ root, dir }` while it runs,
nil after, so it is captured at the top — and `kawoosh.fs.join` takes
any number of parts:

```lua
local root = kawoosh.project.root
kawoosh.opt("compile.commands.web", {
  cmd = "yarn build",
  cwd = kawoosh.fs.join(root, "apps", "web"),
})
```

**And on which system.** A settings file cannot ask, being data; code
can: `kawoosh.os` is `"mac"`, `"linux"` or `"windows"` — the names a
server's install lines are keyed with — so one name runs this system's
line. This repository's `.kawoosh/init.lua` names `install` so
(`scripts/windows-app.nu --install`, `scripts/macos-app.nu
/Applications`, `scripts/linux-app.nu --install`):

```lua
local install = { mac = "nu scripts/macos-app.nu /Applications",
                  windows = "nu scripts/windows-app.nu --install",
                  linux = "nu scripts/linux-app.nu --install" }
kawoosh.opt("compile.commands.install", install[kawoosh.os])
```

Beaten there: an `os` in the settings sandbox (the builtin servers'
table is read in it too, and a file of data that branches is code); a
fact, `kawoosh.holds("windows")` (a `when` is about where the keys are,
and a table keyed by system wants the name).

Beaten: `compile.commands.default` (the default is compile mode's, not
a command's); commands straight in `compile` (above); `@name` to call
one (names first reads better; a hidden program is the user's own
doing); a row per argument set in the settings (the recent lines are
that, unwritten); a second picker for the path (completion and `%`
are fewer keys).

### 8. The keys go to `*compile*`, and `:c` is `:compile`

*Added 2026-10-02, asked:* "compile should focus the panel it's
created" and "compile should have fast alias maybe something like
`:c`". Every compile ends in `compile_in`, so every door — `:compile`,
`<leader>cc`, the picker's `<CR>`, `r`, `kawoosh.compile` — gives the
keys to `*compile*`: to the pane it opens (a column of its own, as
pane-placement.md Decision 2 has it), and, when one shows it already,
to that one, the run there. The second is the call taken: a rerun
from the file with the output beside it is the same act as the first
run, and keys that went to the pane one time and stayed the next
would make the user look before each `<C-c>`. `q` there closes it, the
keys going back to the pane they were in last (pane-placement.md
Decision 5).

Two things follow from the keys being there. **The caret follows the
output only while it is at the end** — the views start there, and one
moved up to read an error, or put on a location by `]q`, stays as more
lines come, where before every line pulled every view down. **`%` in a
line asked from `*compile*` is the file its run was asked from**
(`Compile::file`), not "no file for %": with `compile.default = "pw"`
and `pw = "yarn pw %"`, `<leader>cc` from the spec and `<leader>cc`
again from its output test the same spec. `r` keeps it too. The
project is read from where the run ran, as before (Decision 1).

**`:c`** is the alias, beside `:make`. Nothing had it: kawoosh resolves
a name, an alias or nothing — no prefix matching — and vim's `:c`
(`:change`) has no kawoosh counterpart. vim's quickfix family is here
already as `:cn` `:cp`, so `:c` reads as one of them. `:c pick`, `:c?`
and `<Tab>` after `:c ` work as for `:compile`, the alias resolved
before anything reads the line.

Beaten: focusing only a pane just made (what `show_in_pane` alone
would say for a text pane), for the inconsistency above; and `:cc`,
which is vim's "go to error N" and would be the natural spelling of a
`]q` with a count.

### 9. The picker reads every package of a monorepo

*Added 2026-10-05, asked:* "I want `:compile pick` to look inside all
package.jsons in a workspace or at least relative to open buffers. It
relevant to monorepos". Decision 1 reads one `package.json`, the
nearest above the caret: from `apps/web` the picker had nothing of
`apps/api`, nor the root's scripts.

After the caret's project's rows, the picker lists each other
package's — `deduce::packages`: the `package.json` nearest each open
buffer first (they are what is being worked on, and may sit outside
the caret's repository), then every one in the caret's repository, as
the file picker's walk sees it — nothing git ignores, so no
`node_modules`. Each is read as Decision 1 reads the nearest: its
scripts, its `tsc`, the package manager by the lockfile at or above
it, run in its own directory; what said so (`apps/api/package.json`)
is beside the row and matched as it is typed, so `api build` finds it.

A command is listed once *where it runs* now: `yarn run build` in two
packages is two rows, where the picker went by the command alone.

Only the picker: a bare `:compile` and Decision 4's directory stay the
caret's project's — a build picked for me from a package I am not in
would be a guess. The walk is made as the picker opens, stopped at 500
packages or 200 000 entries seen; outside a repository only the open
buffers' packages are read, and `compile.deduce = false` turns it off
with the rest.

*Amended 2026-10-20*, the user: "`:c ` lags … make it async so it
would not stutter ui". The walk was made on the frame as the picker
opened and as the `:` prompt first completed `:compile` (Decision 23's
lines are the picker's rows): 16 ms in a repository of 18 packages, up
to the 200 000 entries in a big one. It is a job now
(`ask_packages`): the rows are the last walk's from the same place —
the caret's directory and the open buffers' — and nothing before the
first; as it lands the prompt's lines are read again and the rows new
to an open picker added (`offer_more`, a row's index never moving,
as Decision 18's are). One walk a prompt, one out at a time from one
place; the picker asks again each time it opens, so a script added
since is there by the walk's end. The answer is the app's own type
(`Deduced`), so it comes back as `IoMsg::App`, downcast here — the
systems crate need not know it.

Beaten: the workspace globs (`workspaces`, `pnpm-workspace.yaml`) — a
reader per package manager, and a repository of packages that is no
workspace would list nothing; `<pm> --filter` rows from the root — the
same commands spelled three ways. The other kinds (a crate's, a
directory's Makefile) the same way waits for the ask: cargo's are the
workspace's already.

### 10. The buffer is named for its command

*Added 2026-10-05, asked:* "Let's name compile mode with command that
it points to so i could find it more easily. Something like `*compile:
cargo build*`". The buffer a run is shown in is named `*compile: CMD*`
(`compile::buffer_name`): the command on one line, cut at 60
characters. One buffer then, the next command renaming it — Decision
11 gives each its own.

Its maps and every `when` knew it as `buffer:*compile*`, a user's
`buffer = "*compile*"` too, and a name that changes with each run
would lose them. So a fact `buffer:*KIND*` holds of a buffer named
`*KIND: SUBJECT*` as of one named `*KIND*` (`command::named`): the
name's kind is what a place is, its subject what it shows. Beaten: a
`compile` fact of its own beside the name — every map written against
the name would have to move to it — and a title apart from the name,
which the buffer picker and `:b` would then not match on.

### 11. A run is its command and its directory

*Added 2026-10-05, asked:* "We already give compile different names.
let's separate them by directory and command. Now new command just
replaces previous one". There was one buffer and one process: `:compile
cargo test` over a `cargo build` stopped the build if it still ran and
wrote over its output either way.

`Compile` holds runs now (`compile::Run`), a run its command, the
directory it runs in, its buffer and its process. **The same command in
the same directory is the same run**: it goes into its buffer again,
its last process stopped if it has not ended — `r`, a bare `:compile`
again. **Another command, or the same one somewhere else, is another
run**: a buffer of its own, the others' output and processes as they
were. Two builds run side by side; `yarn build` in `apps/web` and in
`apps/api` are two.

- **The name says where when it has to.** `*compile: CMD*` in the
  working directory, `*compile: CMD in DIR*` elsewhere — `DIR` from the
  working directory, else from home. A buffer is found by its run, not
  its name, so a `:cd` between two runs cannot make two one.
- **The pane.** A run on show already is run there. Else a pane showing
  a run that has *ended* gives its place: one pane of output across
  commands, as before, the older buffers a `:b` away. A run still going
  is left on show and the new one takes a column of its own. The keys
  go to the run started, by every door (Decision 8).
- **`r`, `<C-c>`, `%` and the project are the pane's run's**: in a
  compile buffer they mean the run it shows; from anywhere else `:compile
  again` and `:compile kill` mean the run started last. `compiling` (the
  fact `<C-c>` is bound under) is that run still going.
- **`]q` `[q` walk the run started last**, as they walked the one
  buffer; a location's path is read from its own run's directory.
- **A run ends with its buffer.** `q` closes the pane and keeps the
  buffer, as it did; `:bd` on it stops the command if it runs and
  forgets the run (`Compile::forget`, from `drop_buffer`). Nothing is
  swept: there are as many buffers as commands run, not as times run.
- The corner's `finished` names its command while another still runs;
  the title bar says `compiling…` while any does.

The memory is as it was (Decision 7): the lines run, by workspace — a
record of what was asked, not of what is open.

Beaten: a buffer per *time* run (history piling up for a `r`); the
directory always in the name (most runs are the workspace's, and the
name is what is read in a list); a pane per command (a row of columns
after a morning's commands); closing the buffer on `q` (the output of
a build just read is what `]q` walks next).

### 12. The output in its colours, under where and when, over how long

*Added 2026-10-06, asked:* "I don't like that it doesn't have colors,
error highlighting is convenient. And we probably should print some
info at first line like the directory and time it was run on. At the
end would be cool to see time it took to complete a task."

```
~/projects/kawoosh · 2026-10-06 14:03:22
$ cargo build
   Compiling kawoosh v0.0.1
error[E0308]: mismatched types
…

[exited with 101 in 8.2s]
```

- **The head.** The first line is the directory the command runs in
  (from home) and the local date and time it was started, dim; the
  command's echo is the second, where it was the first. Neither is a
  location (`location_on`).
- **The last line** says how it ended and how long it took, in the
  colour of how: `[finished in 8.2s]` green, `[exited with 1 in
  0.34s]` red, `[killed after 2m 03s]` yellow (`compile::took`: `0.34s`
  under a second, `8.2s` under a minute, `2m 03s`, `1h 02m`). The
  corner's note says the same words.
- **The colours are asked for.** The command still runs on a pipe, so
  its programs would print plain; it is given `FORCE_COLOR=1`,
  `CLICOLOR=1`, `CLICOLOR_FORCE=1` and `CARGO_TERM_COLOR=always`
  (`ProcSpec::env`; exported on a host), each only where the editor's
  environment has no word of its own. `compile.color = false` gives
  none, as does a `NO_COLOR` in the environment.
- **And kept as paints.** Each line goes through vte — the parser the
  terminal reads with, already in the graph under alacritty
  (`kawoosh_term::plain`; a hand-written reader was the first build:
  "maybe we will use some libs we have?"). The buffer's text has no
  escape sequence in it — what `/`, a yank and `]q` read — and the
  foregrounds they set are the buffer's `compile` paint set. One of
  the sixteen is the paint `ansi:N`, resolved as it is drawn, so the
  output follows the theme as a terminal's does; the 256 and true
  colours are `#rrggbb`; dim is `dim`. Bold, backgrounds and underlines
  are read past: a paint is a colour. A carriage return drops what it
  wrote over, so a progress line is its last state. The state runs on
  from line to line.
- **A line printed plain** has its `error` and `warning` painted where
  it says one as compilers do — before a `:` or a code (`error:`,
  `error[E0308]`, `error TS2322`) — in the diagnostics' colours. A line
  its program coloured is left as printed.
- **A frame resolves the paints of the lines it draws.** A compile has
  a paint a word, hundreds of thousands in a long build, and
  `paints_of` resolved every one of a buffer's a frame: 45 ms a frame
  on 200 000 coloured lines. It is two now — `settle_paints` carries
  the sets through edits, `paints_in` resolves what reaches into the
  drawn lines — and the same output is 0.4 ms. An append leaves the
  set at the buffer's version, nothing to carry.

Beaten: a pty for the command — every program would colour unasked,
but a pty also means a width to wrap at, pagers, progress bars
redrawing, and a prompt on `/dev/tty` waiting where today it fails at
once (`run_command`'s own session); `:!` is that door. Colours resolved
to RGB as they arrive — a theme switched after would leave the old
ones. A grammar for compiler output — each tool's format a guess, where
its own colours are exact.

### 13. The end said once, a location in the pane showing its file, no output across a restart

*Added 2026-10-06, asked:* "It should not throw toast about completed
task when it's in focused", "I don't like that it opens buffer in-place
when i have it open in the editor besides", and "i don't like it opens
scratch on restart. Either restore output or close it".

- **How a run ended is said once.** Its last line says it, in its
  colour (Decision 12); while the pane showing the run has the keys,
  that is under the eyes, and the note goes to the log alone
  (`Show::Log`). Away from it — in the file, the keys moved after
  `<leader>cc` — the corner or a toast says it as before. The
  pane with the keys at the *end* is what counts, not where the run
  was asked from: `<leader>cc` gives the keys to the run (Decision 8),
  so a toast comes exactly when the user left.
- **A location opens in the pane showing its file.** `<CR>` and `]q`
  looked first to the pane the list was opened from, then to the first
  other editor pane, and opened the file there — over what that pane
  showed, though the file was on show a pane further (asked from
  `b.rs`, the error in `a.rs` open beside: `b.rs` lost its place).
  Now a visible pane showing the location's file is the first choice
  (`open_location`), the two rules after it as they were. The lists
  (`gr`, `:diagnostics`) go through the same door.
- **A session keeps no compile pane.** It kept the pane as an editor
  on a nameless buffer, and a restart filled it with a blank scratch
  beside the file. Its process is gone, and what it printed was of
  the files as they were; the memory keeps the line run for
  `<leader>cc` to run again (Decision 7). So the pane goes as a `:term
  CMD` pane does (`PaneData::Gone`), a tab holding only it with it;
  `:session restore` from inside leaves the output hidden, as it did.

Beaten: a note quieted whenever the run is *visible* — the user asked
for focus, and a line at the end of a pane beside is easy to miss
while typing; `Show::Corner` instead of the log — the corner is still
a word appearing where the eyes are not. Restoring the output: the
text and its paints in the session (a long build's are megabytes
written at every quit), with a run to make for `r`, or a stub saying
the output was not kept — a scratch by another name.

### 14. `run` is a tool like the rest

*Added 2026-10-07*, from this note's "Not built" ("let's do the compile
ones"). `run.command` was a setting of its own that made a `run` tool
(`tools.lua`), beside a `tools` table that makes tools by name: two
spellings of one thing, as `compile.command` and `compile.commands`
were. `tools.run` is the one now — `run = { cmd = "cargo run", cwd =
"root" }` — and `run.command` is gone, not aliased: a file still setting
it is told `run.command is now tools.run`, as Decision 7 moved
`compile.command`. A string is its `cmd`, as for every tool, so it runs
in the file's directory unless it says `cwd = "root"`, where
`run.command` always ran at the root: the one tool that did not read
like the others. `compile` stays made from `compile.default`: it is
compile mode's line in a terminal, not a tool the user names.

Beaten: `run.command` kept as an alias (two ways to say it, one of them
undocumented); a `run` beside `compile`'s default (`compile.run`) —
running a program is not compile mode's, which reads its output.

### 15. A plain line painted as the compilers paint theirs

*Added 2026-10-07*, from "Not built": "a program that colours only on a
terminal and reads none of the variables (gcc and clang without
`-fdiagnostics-color`, `go`)". Tried first: Apple clang 21 (and the
`gcc` that is it) on a pipe with `CLICOLOR_FORCE`, `FORCE_COLOR` and
`GCC_COLORS` set prints plain — nothing in the environment turns it on,
and go has no colours at all. So the line is painted for them, as they
would have (`plain_paints`), where Decision 12 painted only `error` and
`warning`:

- the **location heading the line** (`b.c:3:22`, `./main.go:3:30`,
  tsc's `src/a.ts(3,5)`) bold — clang's and gcc's locus, and what `]q`
  goes to;
- **`error` and `warning`** in the diagnostics' colours, bold, and the
  **message** after them bold;
- **`note`, `help` and `remark`** before a `:` bold cyan (`ansi:6`, the
  theme's, as clang prints a note);
- the **caret line** under a quoted source line — `^~~~` after a `  3 |
  ` gutter, or alone — bold green, from its first mark to its last; a
  gutter line with no `^` or `~` (a table's `-----`) is not one;
- a **test runner's verdict** heading a line — go's `--- FAIL`, `FAIL`,
  `--- PASS`, `PASS`, `ok`, `--- SKIP` — red, green or yellow; the
  bare words only as go prints them, alone or before a tab, so prose
  (`ok, so…`) is not one.

A line its program coloured is left as printed, as before.

Beaten: a pty for the command (Decision 12's beaten still holds);
`CCC_OVERRIDE_OPTIONS=+-fcolor-diagnostics` for clang — it works, and
prints a `### Adding argument` line into the output each time; adding
`-fdiagnostics-color` to `CFLAGS` — a Makefile that sets its own wins,
and a build that does not read the variable never sees it; a grammar
per tool (Decision 12's beaten).

### 16. The nushell files a project names, and its parameters' completions

*Added 2026-10-07*, from "Not built": "other nushell files than
`build.nu` (a `toolkit.nu`, nushell's own habit), and a parameter's
completer offered in the prompt".

**Which files.** `compile.nushell` lists them — names, or paths from a
directory — each read at its nearest above the caret, as the other
kinds' files are; `{ "build.nu", "toolkit.nu" }` unless it is set. Two
found are two sets of rows, `build.nu`'s and `toolkit.nu`'s, ranked
together as the task runners they are. A path is spelled from the
directory it was found in: `compile.nushell = { "scripts/verify.nu" }`
offers `nu scripts/verify.nu`, run there.

**Script or module, as nushell reads it.** Decision 6 took a file with
any `main` for a script. nushell's own `toolkit.nu` has an `export def
main` beside its other exports, and is used as a module — `use
toolkit.nu`, then `toolkit` and `toolkit fmt` — so a script now is a
file with a `def "main SUB"` (or an `alias "main SUB"`), a `main` that
is not exported, or a `main` and nothing else exported; anything else a
module, its exported `main` the module's own name (`nu -c 'use
toolkit.nu; toolkit'`). A `def` inside another's body is not the
file's: bodies are passed over, brace to brace, outside strings.

**A parameter's completions in the prompt.** The signature already read
for `needs` (Decision 6) is read for each parameter whole now — its
type, its default, and a completion: `string@[debug release]` is those
values; `string@targets` is what `targets` answers. `<Tab>` after a
nushell row's command, at a positional parameter with one, offers them
before the paths, a flag with a type (`--jobs (-j): int`) passing over
its value as it is counted. Answers come in order of cost:

1. **From the file**, when the completer's body is a list of plain
   values (`def targets [] { ["debug", "release"] }`): no process.
2. **Else nu**: `nu --no-config-file -c "source FILE; NAME | to json
   -r"` in the file's directory — `source` defines the file's commands
   and does not run its `main` — read from the last line (the file's
   own top level may print before it), as a list of values, of `{
   value }` records, or a record of `completions`. Kept by file and
   completer while the file's stamp holds, so it is once per change.
   The prompt's candidates are made on every key, so a process per key
   was not an option.

   *Amended 2026-10-17*, from "Not built" once Decision 23 had its job:
   nu is **asked on a job, never waited for at a key** — before, the
   frame waited for it, a second at most, once per change, the last
   process a key of the prompt waited on. The ask goes out on a thread
   of its own (`Io::try_run`: no thread, no ask — never run on the
   frame instead), counted in `pending_jobs`; until nu answers the parameter
   offers nothing of its own (the paths after it still come), and the
   line is completed again as it lands. It is bounded as Decision 23's
   completer is, one rule for both (`shell_complete::bounded`): two
   seconds, then stopped, past 1 MiB stopped and dropped; a failure is
   kept as no values, so a completer that hangs costs its patience once
   per change, and off the frame. The answer is kept by file, completer
   and the file's stamp across prompts, as before — and so is an ask
   still out when its prompt closes: the answer is the file's, not the
   prompt's, kept as it lands for the next prompt, which does not start
   nu again while it runs. One asked at a stamp the file has since left
   is dropped as it lands (each ask has a serial). nu counts with
   Decision 23's completers against one bound, four running at once.
   Values from the file (1.) still need no process and no wait.

   *Amended 2026-10-17 after a review*: **nu runs only for a trusted
   file.** `source` runs the file's whole top level, so asking a
   completer is running the file — and the file is the nearest
   `build.nu` above the caret (a file opened from a fresh clone is
   enough), or any `.nu` a project's `.kawoosh/settings.lua` names in
   `compile.nushell`, at a space typed after the command. So it is
   gated as a project's `init.lua` is, by the same record: the file's
   text, trusted by `:trust allow FILE` (or a bare `:trust`, which now
   allows the project's nushell files beside its `init.lua`), its hash
   kept under its path; a pull that changes the text is untrusted
   again. `:trust?` lists them, `:trust revoke` forgets them. An
   untrusted file still offers what needs no process — an inline
   `@[a b]`, a completer whose body is a list — and nothing else,
   quietly (a line in the log). The completer's name is spliced into
   the script as code, so it must be a name — words of letters,
   digits, `-` and `_`, one space between (`nu-complete git
   branches`) — or nothing is asked; a file whose name holds a `'`
   is not `source`d. Beaten: trusting by directory, as `:format
   allow` does (a formatter is a program the user installed; this is
   the repository's own code, which a pull can change); asking the
   trust question in the prompt (a confirm at a key of `:compile` is
   in the way; `:trust?` says where the file stands).

A value with a space or a shell's character is double-quoted — inside
a `nu -c '…'` too, where a single quote would end the line's — and one
asked before a `nu -c` row's closing quote keeps the quote.

Beaten: every `*.nu` in the project (a deploy script is a `.nu` too,
and a bare `:compile` would run the first that runs as it is); nu's
own `scope commands` to read the signatures (Decision 6's beaten); the
completer asked as the prompt opens, ahead of the key (it is asked
rarely, and the cache makes a second `<Tab>` free); a nushell grammar
for the file (the signature's shape is small and the text says it).

### 17. A plugin's kind of build, found as the builtin ones are

*Added 2026-10-07*, from "Not built": "a deducer registry for plugins
(Decision 1's beaten)". Decision 1 waited for a second use; the ask is
the use.

A kind was an enum with its facts in `match`es — its files, nearest or
outermost, a task runner or not, its programs — and its commands read
from its file in Rust. The facts are data now (`deduce::Spec`), so a
plugin says them as data:

```lua
kawoosh.compile_kind("mix", {
  markers = { "mix.exs" },      -- the files that say a directory is its
  outermost = false,            -- nearest (the default), or outermost
  runner = false,               -- ranked with just and make
  programs = { "mix" },         -- `:compile mix test` runs where mix.exs is
  commands = { "mix compile", { cmd = "mix test", why = "the tests" } },
})
```

`commands` is a list — strings, or `{ cmd, why, needs, detail }` as a
row has them — or a function of `{ file, dir, text }` answering one,
for a kind whose commands are in its file (a `mix.exs`'s aliases).
The walk finds a plugin's kind as it finds a builtin one, and Decision
1's ranking holds for it — the language server's markers, then the
runners, then nearness, then the order the kinds were said in — so a
bare `:compile`, the picker and Decision 4's directory read it with
the rest. A function's error is said in the log and its kind offers
nothing; it is called each time the project is read (a picker opened,
a bare `:compile`, the prompt's `<Tab>`), so it reads `text` rather
than the disk.

**A builtin's name puts it in that kind's place**: `cargo`, `node`,
`just`, `nu`, `make`, `cmake`, `go`, `python`, `zig`.
`kawoosh.compile_kind("make", { markers = { "Makefile" }, commands = {
"make -j8" } })` is the user's make; `kawoosh.compile_kind("make",
false)` no make at all. A `node` of a plugin's also takes the monorepo's
walk (Decision 9) with it: that walk reads `package.json`s the builtin
way.

Beaten: a function per kind that does the finding too (`deduce(dir)`)
— every plugin would walk the directories again and rank itself
outside the ranking; the builtin kinds rewritten in Lua (their readers
are tested Rust, and a reader is not where a user's change is: the
commands are); a kind only adding commands to a builtin one (a
replacement whose function calls nothing back is simpler, and the
builtin's commands are a picker away).

### 18. What the language server says can run, in the picker

*Added 2026-10-07*, from "Not built": "rust-analyzer's runnables as a
kind (the test at the caret)". Decision 1 beat it for being one
server's and asynchronous; both stay true, so it is the picker's alone,
and the picker takes rows that come late.

**Who is asked.** A server that says it answers — `experimental.
runnables` in its `initialize` capabilities, as rust-analyzer's does
(`{ "kinds": ["cargo"] }`; `Caps::runnables`) — for a file here (not a
host's), while `compile.deduce` is on. A server not up yet is not
asked: an answer that may never come is nothing to wait for. Asked as
`compile pick` opens, with the caret (`Cmd::Runnables`), and answered as
`Event::Runnables` with the token the picker holds; an answer for a
picker since closed or opened again is dropped.

**What it answers.** At a position rust-analyzer lists what holds it —
the test at the caret (`test tests::adds`), its module (`test-mod
tests`), a binary's `run` — and the package's `cargo check -p NAME
--all-targets` and `cargo test -p NAME`. Each is a row: a `cargo` kind
as `cargo` (or its `overrideCargo`), its `cargoArgs`, then `--` and its
`executableArgs` when there are any — `cargo test --package rap --lib
-- tests::adds --exact --nocapture --include-ignored` — run in its
`workspaceRoot`, where cargo prints its paths from, so `]q` reads them;
a `shell` kind its `program` and `args`; another kind left out. Words
quoted for the shell (`shell_quote`). The row says the server's name
beside it, and its label as the why when the label is not the command.
The `environment` (rust-analyzer sends `RUSTC_TOOLCHAIN`) is left out:
a run is its command and directory (Decision 11), and `r` and the
memory's lines would lose it.

**Where it shows.** After the settings' rows and the lines run, before
the files' (`publish_offer`): the test at the caret is the most
particular thing on offer, and a named command or the line just run is
still the user's. (Decision 19 keeps them so among the project's
rows: after its settings', before its files'.) The rows go to the end
of `Compile::offer`, so a row's
index — what `compile pick N` and `<CR>` take — never moves under a key
pressed as the answer lands; only the order shown changes, and the
picker reads its rows again (`picker.reload()`), query and cursor kept.
A row the files gave already, where it runs, is not made twice.

Not a bare `:compile`'s (Decision 2's order holds): it runs at once, and
waiting on a server would make it slow exactly when the server is busy.

Beaten: waiting for the answer before the picker opens (rust-analyzer
indexing answers late, and the files' rows are already known); a kind
in `deduce` (the walk is synchronous and the server is not); the
environment as `VAR=value` before the command (a shell's spelling,
`cmd.exe` has none, and `RUSTC_TOOLCHAIN` is what the rustup proxy finds
anyway).

### 19. The picker by who said a command, and where it ran

*Added 2026-10-09, asked:* "order for compile commands picker should be
like that: recently user specified, recently from this workspace, user
specified, rest from workspace, recent from others. now it looks like
recently used elsewhere can superceed repos commands."

The picker listed the settings' rows, then the lines run, then a
server's, then the files'. The lines are the memory's for the working
directory's workspace (Decision 2), each kept where it ran — so a file
of another repository opened and compiled from here, or a launch from
home (the workspace `""`: one list for every repository), put that
repository's command at the head of this one's picker, over its own
`cargo check`. A row did not say two things: who said it, and whether
it ran here.

- **Who said it** (`compile::By`). The user: a line typed (`:compile
  LINE`, `kawoosh.compile`), a name or a default in the user's settings,
  `init.lua` or `:set`. The project: its files, its server, a name or a
  default in its settings layer (a `.kawoosh/settings.lua`, a trusted
  `.kawoosh/init.lua`). A named command's line is the name's, arguments
  typed after it or not — the template is what runs. **The memory keeps
  it**, `by` beside each line's `cmd` and `cwd` (`"user"`,
  `"project"`); a line run again — `r`, a bare `:compile`, the memory's
  `<CR>` — keeps what it had. A line kept before there was a `by` is
  read as the project's when the project offers it where it ran, else as
  the user's, and stays unsaid until it runs again.
- **Here.** A line ran here when its directory is under the caret's
  workspace, as the memory reads one (the outermost `.kawoosh`, else the
  repository; `workspace_of`) — with neither, under where a command no
  file claims runs — or when the project offers it where it ran (an open
  buffer's package outside the repository, Decision 9).

Then four tiers, a command listed once, in the first it falls in:

1. the lines run here, the most run lately first, whoever said them —
   a named or deduced command run is its own row moved up, under its
   name;
2. the user's commands, `compile.default` and `compile.commands` from
   the user's settings, in the settings' order;
3. the project's: its default and names, a server's runnables (Decision
   18), its files' and its packages', in that order as before;
4. the lines run outside the workspace, the same way, `recent
   elsewhere` beside them.

**The most run lately**: the memory keeps, beside each line, how many
times it ran (`runs`) and when last (`at`, unix seconds); each run
counts half after a week, as the memory's own scores do (`HALF_LIFE`).
A run adds one to what the line's runs come to by then. The picker
ranks by what they come to now, the newer of two equal first, so a
line kept before there was a count (one run, no `at`) keeps its place
until the lines around it run again; it is dated the next time the
list is written. Over the memory's ten the line worth least goes, the
older of two equal, never the one just run — a command run every day
outlasts a burst of one-offs. The list stays newest first: a bare
`:compile` and `r` run the last line, not the most run.

`last run here` marks the newest of the first tier, a named row moved
up too — under the most run when it is not that. Who said a line ranks
the commands not yet run, not the ones run: running the project's
`install` is as much the user's choice as a line typed, and the user's
lines over the project's put a `scoop install` typed once above the
`install` run every day. The rows keep
their index in `Compile::offer` (Decision 18's reason); `Compile::shown`
is the order, a tier and a place in it on each row. **A query ranks as
in every picker**, by the match, equal matches in the list's order: the
tiers are the order of an empty prompt, and which of two equal matches
comes first. A bare `:compile` is as it was (Decision 2): the line last
run, wherever it ran.

Beaten: telling the user's lines from the project's by matching them
against what the project offers, with nothing kept — a named command's
line with its `%` put in matches nothing, and a server's rows come
after the picker opens, so both would read as typed; a memory row per
repository, by where a line ran — the row is the workspace's, forgotten
in `:memory` as one, and a launch from home would make one list still;
leaving out the lines run elsewhere — a command just run in a sibling
checkout is a fair one to want again, only not first; the tiers as a
`boost` on the match (`picker.rank`) — big enough to keep them apart, a
poor match here would outrank the exact one typed for.

### 20. cargo's release profile

*Added 2026-10-09, asked:* "can deduction for cargo also include
release build/run options? if cargo does not suggest that, we can skip
this one". cargo does: `release` is one of its two built-in profiles,
`--release` the flag that picks it. A `Cargo.toml` offers `cargo build
--release`, and beside a binary `cargo run --release`, after every
dev-profile row: the quick ones stay at the top, and a bare `:compile`
still checks. Their output is cargo's, read as the rest is — no matcher
of their own, `]q` walking it the same. kawoosh offers no per-binary or
per-example row (`--bin NAME`, `--example NAME`; rust-analyzer's
runnables have them, Decision 18), so there is none to pair.

Beaten: each release row beside its dev one (the top would be two
builds before a test); `--release` on every row (a `check` or `clippy`
under it reads the same code bar `cfg(debug_assertions)`, and a `test
--release` is rare enough to type, or to name).

### 21. A compile asked from an empty pane takes it

*Added 2026-10-16, from the todo:* "compile in a empty scratch should
replace it's content". From the launcher's `s`, or `:enew`, the pane
holds an empty `*scratch*`; a `:compile` there opened a column beside
it, leaving a pane of nothing next to the output.

**A pane that holds nothing is the place asked for.** When the run is
not on show already, `compile_show` puts it in the focused pane if that
pane is the launcher (filled as every opener fills it, `fill_or_open`)
or shows an empty scratch — before an ended run's pane gives its place
(Decision 11), and before a column of its own. The scratch, left by its
view, goes with the next sweep, as one a file replaced does.

- **Empty** is what the sweep already calls one (`is_empty_scratch`,
  shared with `sweep_scratches`): named `*scratch*`, no path, no hook,
  no text, not a field's buffer. A scratch with a word in it keeps its
  pane; so does one a plugin made (its hook), and a file, however
  short.
- **Only the focused pane**: an empty scratch elsewhere on screen is not
  taken. The keys say where the user is; another pane's emptiness says
  nothing about where the output should go.

Beaten: the ended run's pane first (Decision 11's one pane of output) —
from a launcher split off a compile pane, the run went back into the old
pane and left the launcher asking, which is the column-beside problem
again; replacing any unmodified scratch (an `*scratch*` with text
pasted and not saved is still something).

### 22. Chains of steps: a list runs in turn, stopping at the first that fails

*Added 2026-10-16, from the user's project settings:*

```lua
compile = {
  default = {"commands:build", "commands:run"},
  commands = {
    run = { cmd = "./a.out", cwd = "root" },
    build = { cmd = "cc -std=c23 ./main.c …", cwd = "root" },
  },
}
```

— what `make && ./a.out` is, written as data. A list where a line was
is a **chain**: its steps run in turn, each started only once the one
before exited 0.

**Where a list goes.** `compile.default` may be one (declared
`string|string[]`, a new `SettingKind::Strings`, so the settings file
neither warns nor fails its types), and so may a named command:
`commands.NAME = { "build", "run" }`, or a table whose `cmd` is a list,
keeping `cwd` and `doc`. A list default needs no name of its own; a
named chain is called as any name (`:compile check`) and can be a step
of another.

**A step is a `:compile` line**, as the default always was: a name of
`compile.commands` — a chain's name puts its steps there, flattened —
else a command run where its program's kind runs (Decision 4), `%` the
file. So a step can be an inline line: `{ "build", "./a.out --test" }`.

- **`commands:NAME`, as the user wrote it, and plain `NAME` both
  work.** The plain name is the rule a line already had (names first,
  Decision 7) and the one recommended; `commands:NAME` is the strict
  form: a name and only a name, so a typo is `no compile.commands.NAME`
  rather than a shell saying `command not found` one step in. It works
  on any `:compile` line, not only in a chain.
- **A chain's `cwd`** is where its steps run that do not say their own
  — inline lines and names without a `cwd` alike. A named step with its
  own keeps it.
- **`cwd = "root"`** is the project's root — the base a relative `cwd`
  is joined to — as a tool's `"root"` is. The user's settings used it,
  borrowed from `tools`, and it would have been the folder `root`
  under the project. A directory really called `root` is `"./root"`.
- **Refused before anything runs**: a chain naming itself, however far
  round (`a → b → a`, said so); arguments after a chain's name (to which
  step?); a step naming a command with `args = true` and nothing after
  it (there is no prompt between two steps); an empty list.

**One run, one buffer.** A chain is one run (Decision 11) whose
identity is its steps — the same chain again goes into its buffer
again — named for its steps joined with ` && ` (`*compile: cc … &&
./a.out*`), the head's directory the first step's. Each step is set
out as a lone run is: a blank line, its directory when it differs from
the step before's, `$ CMD`, its output, its own `[finished in …]`.
Locations read their paths from the directory of the step whose output
they are in (`Run::begun`). A failing step's last line says how; the
steps after it are listed `not run: CMD`, dim, and not started.

- **kawoosh runs the steps**, not a shell given `a && b`: the user's
  shell is nushell, where `&&` is not an operator, and Windows' is not
  sh either; and a step at a time is what gives each its head, its time
  and its directory.
- **`<C-c>` mid-chain** stops the step running — killed, so the chain
  stops there, as a shell's `&&` would on a signal.
- **`r`, a bare `:compile` again, the picker's row** run the chain from
  its first step; one mid-chain is stopped first, as any run is. A
  late exit of the stopped step is not the new run's (its process id
  is not the run's now), so it cannot start a step.
- **Said once, at the end**: the corner's note is the chain's — finished
  in the whole chain's time, or the failing step's end naming that step.

**The memory keeps a chain as one line**, with its steps (`steps` in
the row's JSON): run again it is the whole chain as it ran, not its
last step. The picker lists it as one row — the default's, or the
name's, which the line run merges into (Decision 19) — its command the
steps joined, each step on a line of the preview (`1. cc …  in
~/proj`); a chain that would be refused is listed as written with the
refusal for its why. `<C-e>` on a named chain's row puts `compile
NAME ` in the prompt, which then refuses arguments; on the default's or
a remembered chain's, it says there is nothing to finish — the joined
line is for reading, and run as one shell line it would not be the
chain. The `compile` tool (Decision 14) is not offered for a chain:
there is no one shell line to put in a terminal.

Beaten: one buffer per step, shown in turn (the build's warnings gone
from view the moment `./a.out` starts — the opposite of `make &&
./a.out` in a terminal); a step stopping only on a "hard" failure, or a
`continue_on_error` per step (not asked, and `;` inside a step's own
line says it when wanted); joining the steps into one shell line (see
above); `commands:NAME` required for a name in a list (then `"build"`
would be a name in `default = "build"` and a shell command in `default
= { "build" }`).

### 23. The line completes in the command line, a program's arguments from carapace

*Added 2026-10-17, the user's call:* complete `:compile` from the
names, the picker's lines and paths, and the command's own arguments
through carapace (installed here, with nu and fish). Decision 7 had
the names, then paths; Decision 16 a nushell parameter's values.

**The first word** is, in order: the names of `compile.commands`
(sorted, as before), then the lines the picker lists — the same rows,
not a second list (`compile_rows`, which `offer_compile` opens the
picker with; `compile_lines` keeps a row that is a line `:compile`
runs as it is: not a name's, which completes as the name, nor a
chain's, whose steps joined are no one line) in the picker's order
(Decision 19's tiers, `Compile::shown`), narrowed as a setting's value
is — the ones the word starts, then the ones that have it, so `clippy`
offers `cargo clippy`; then `commands:NAME` (Decision 22's strict
spelling) once a letter is typed, so a bare `<Tab>` is not doubled;
then paths, for a word that reads as one (a `/` in it, or from `.`,
`~`, `%`). The lines are read once while the prompt is open: the
picker's rows read files and the memory, not to be done at every key.
A server's runnables (Decision 18) are not among them: they are asked
of the server as the picker opens, and the prompt asks nothing of it.

**A picker's line completes whole.** Past the first word, a line the
picker lists that goes on from what is typed (`cargo b`) is offered
whole, first — `cargo build`, `cargo build --release` — and the word's
other candidates are then written whole too, one token for all of
them, which is what the prompt's completion has (`CmdCompletion` keeps
one start).

**After the first word**: a nushell parameter's values (Decision 16),
then the program's completer's answer, then paths from where the line
runs (Decision 7), each once. `%`, `%:h` and `%:t` complete as
themselves with the path each names as the candidate's detail, and
`%:h/` lists the file's directory — in every path argument (`:e
%:h/`), the file `%` is the caret's, `:compile`'s the one its run
would put in (`compile_file`).

**The completer: carapace's `export`.** For a line that is not a
named command's, `COMPLETER PROG export PROG WORDS… CURRENT` is run in
the directory the line will run in, and its JSON's `values` are the
candidates, their `description` the details. The words are the shell's
(`shell_words`, in the graph through portable-pty), from after the
last `|`, `;`, `&&` or `||`; a quote open, or an environment
assignment for a first word, asks nothing. carapace knows some 700
programs, and a program it does not know prints nothing: nothing is
offered, nothing said. The program is given by its file name.

- **Off the frame.** Asked on a job (`Io::run`); the line is completed
  again when it answers. The completion keeps its candidate when one
  was cycled to and is still there, so an answer landing mid-cycle does
  not move it; uncycled, the new first is current.
- **In a session of its own** (*amended 2026-10-17 after a review*):
  started by `spawn::session`, so it has no terminal to ask on, and
  when it is done or given up on its whole group is stopped with it —
  what it started (`kubectl` against a cluster that does not answer,
  `cargo metadata` waiting on the package cache's lock) no longer
  outlives it holding the pipe. Its stderr is drained and dropped. On
  a thread of its own or not at all (`Io::try_run`): a job that waits
  is never run on the frame when the system gives no thread.
- **Bounded.** Two seconds (`PATIENCE`), then stopped; output read on a
  thread of its own with a channel's timeout, so a child that keeps the
  pipe open cannot hold it; past 1 MiB (`CAP`) it is stopped and the
  answer dropped — carapace's longest, git's every flag, is some 10 KiB;
  2000 values at most. Four completers running at once, counted across
  prompts and with Decision 16's nu (`ShellComplete::running`): past
  them the next waits for a key, or for one to end, which completes the
  line again.
- **Asked once a question.** An answer is kept, for the prompt's life,
  by its question: completer, directory, the words before, and the
  current word's stem — up to its last `/` or `=` (a directory's
  entries, a flag's values come from there), else `-` for a flag
  (carapace offers flags only to a word starting with one), else
  nothing. The rest of the word is narrowed here, so typing through a
  word asks once. A failure is kept as an empty answer: a completer
  that hangs costs its two seconds once a prompt, not at every key.
- **A late answer.** One for a question the line no longer asks is kept
  under its question and not shown — back at that line, it is there
  without asking again. One landing after its prompt closed finds its
  question gone (the prompt's close clears them; each ask has a serial)
  and is dropped, never taken for the next prompt's same question.

**`cmdline.complete_with`**: `"carapace"` by default, another program
(a name on the PATH or a path) that speaks the same `export`, or
`false` — a new kind, `string|false`, as `completion.docs` is
`integer|false`. Found on the PATH the children get (`io::on_path`,
the shell's when kawoosh asked one), looked up once a prompt; none is
nothing, quietly. **A project may only turn it off**: a
`.kawoosh/settings.lua` is data and runs nothing unasked (formatters.md
Decision 5), and a program it named would run at every key of a
`:compile` — so a string in the project layer is passed over for the
user's, as `grammars.sources` is. **An app that loaded no config runs
none** (`Config::completer`, set by `load_config`, as `Config::dir`
is): every test types `:compile` lines, and none may run the machine's
carapace; a test of it turns it on with a fake on a PATH of its own.

**`:!`, `:shell`, `:terminal [here] CMD`** take the same completer for
CMD's arguments, from the working directory: their argument is a shell
line too, and wiring them was a match arm (`:!` is read as `:shell`,
the engine's way). `:terminal`'s first word stays its subcommands'.

*Amended 2026-10-20*, the user: "maybe we can enhance `:!` as well".
**Its program completes**: the line's first word, the first after a
`|`, `;`, `&&` or `||`, past assignments (`at_program`), is one of the
executables on the PATH the children get (`io::programs`: each
directory's, followed through links, once, sorted), or a path to one
when the word reads as a path. Listed on a job once a prompt and kept
across them, so the next prompt has the last list at its first key and
a program installed since by a later one; an empty word offers none of
the thousands, and a host's directory none of this machine's. **The
prompt's directories are listed on a job** — every directory, as a
host's were: `:!ls ` in a directory of 100 000 entries held the frame
674 ms reading it (`fs::list` stats each); the candidates are there a
frame later, as it lands (`prompt_listed`).

**The detail** — a description, the path a `%` names — is drawn dim
at the strip's end for the current candidate, cut to a third of the
window with an ellipsis. The strip had no details before; one line of
the current one's keeps the row of candidates as it was.

**What carapace reads is the trusted project's only** (*decided
2026-10-18 by the user*, after the review asked and the first call
left it ungated). carapace runs in a directory, and a few of its
completers read the project there in ways that run its code — make's
evaluates the Makefile, `$(shell …)` and all; a build tool's may load
its build file — and it is asked as a word starts, not at a `<Tab>`.
So where it runs follows trust: in a directory trusted — by `:trust
allow DIR`, a record by path covering everything under it (as
`:format allow` is), or by the project's `.kawoosh/init.lua` trusted
as it stands — it runs in the directory the line will run in; in one
not trusted, in an empty directory of kawoosh's own
(`kawoosh-neutral` under the temp directory), where it still offers
every program's flags and subcommands but reads nothing of the
project (`git checkout`'s branches wait for the trust). `:trust?` says
when the directory is trusted; a bare `:trust revoke` forgets the
working directory's records with the files'. `cmdline.complete_with =
false` turns carapace off altogether.

*Beat:* no gate (the first call: carapace is a program the user
installed and named, run as a shell's `<Tab>` would) — the eagerness
makes it run at every word in every fresh clone; *a gate that switches
it off* until trusted — `git`'s subcommands are worth having anywhere,
and nothing of them reads the project.

Beaten: carapace's `_carapace` bridge or a shell's own completion
(fish's `complete -C`, nu's external completer) — carapace's `export`
is one JSON shape for every program and needs no shell started; the
whole token given to the completer at every key (a process a key);
the answer dropped outright when the line moved on (it is right for
its question, and backspacing is common); a project's own completer
allowed through `:trust` (no ask for it yet); the server's runnables in
the first word (a request per prompt for rows the picker has).

### 24. Every run stops as the app quits

*Added 2026-10-21, asked:* "all compiles should be close when app
quits". A command runs in a session of its own (`spawn::session`, so
a tool asking on `/dev/tty` fails at once), and nothing of the window
going reached it: a `sleep`, a watcher, a dev server, a quiet `cargo`
kept running past `:q` — or past ⌘Q, the window's button, `:relaunch`
— until it next wrote to a pipe no one read. Now the app's teardown
kills every run still going, and what each started, as `<C-c>` kills
one (`Compile::stop_all`): its group on unix, its job on Windows. A
chain's next step is not started; no exit is reported, the window
being gone.

Beaten: asking before a quit while a run goes — a build is cheap to
start again from the memory's line (Decision 7), and `:q` asks nothing
of a terminal pane's program either; letting a run finish in the
background — no one is left to read where it ended.

### 25. `:compile here` runs where the pane in front is

*Added 2026-10-23, asked:* "Let's add `:compile here` command and
shortcut to it". A direct line now uses the tab's working directory
(Decision 4); this form names the other useful base explicitly, the
pane's, rather than requiring a `cd` in the line.

`:compile here [LINE]` (`:ch`, `<leader>c.`) is `:compile [LINE]` run in
the directory of the pane in front, as `<C-w>.` reads it (`here_dir`): the
file's, the listing's, the shell's, `:du`'s, one that is gone its
closest parent; in a `*compile*` buffer, where its run ran, as
`compile_start` has it. That directory wins over everything else that
says where — a name's `cwd`, a chain's, every step's — and `%` is written
from it. Bare, it is what a bare `:compile`
runs (Decision 2) moved there: `compile.default`'s lines resolved
there, the last line's steps run there as they were, the files' first
run there. A name wanting arguments opens the prompt on `:compile here
NAME `. The run is a run like any (Decision 11): its buffer
`*compile: cargo test in crates/foo*`, the memory's line its
command and that directory, so `r` and a bare `:compile` run it there
again.

*Amended 2026-10-29, asked:* "`<Leader>c.` should open command line
with prefilled `:compile here`", and "I don't understand what is
`:compile here`… it feels like something completely different". The
bare form was the confusing part: the default, or the last line, moved
to the file's directory — `cargo check` there checks the workspace all
the same, a `nu scripts/verify.nu` there fails — so it read as a
second `:compile` that sometimes broke. **Bare, `:compile here` opens
the prompt on `:compile here `** (as a bare `:rename` opens it on the
name), and `<leader>c.` is that: the line is always the user's, the
directory always the pane's. The prompt's paths complete from there
too, as `:ch`'s do.

Asked with it: "`:c %` in hex said no file". **`%` is the file a
plugin's pane says it shows** (`opts.path`: `:hex`'s, `:image`'s,
`:sqlite`'s, `:du`'s entry under the cursor) when no editor pane is in
front — at the prompt, in `:compile` and `:!` — and a `:compile`
started there reads its project from that file's directory. `:!` in a
terminal or a plugin pane named the file of whichever editor view was
left over; it is no file now, as in a listing. And **`%` as the
command's program is `./NAME`** when it is written as a name alone
(from its own directory): `:compile here %` on an executable runs the
file, where the shell looked the name up on the PATH. As an argument,
or under a directory (`sub/tool.sh`), it is written as before.

`.` is `<C-w>.`'s: where the pane in front is. `here` is a word of
`:compile` now, as `pick`, `edit`, `again` and `kill` are: a
`compile.commands.here` is `:compile commands:here` (Decision 22).

Beaten (2026-10-29): a key of its own for the prompt, the bare
command kept — two spellings of "here" that run different lines.

Beaten: deducing again from the pane's directory and running what its
files offer first — the nearest `Cargo.toml` above a file is the
crate's, and `cargo test` there already means the crate, but a
`package.json` script, a Makefile target or a typed line would still
run where its kind says; the "Not built" bare `:compile` by Decision
19's here — another question (which line, not where), still open;
`:compile` in a `cd DIR &&` — the buffer would be named for the `cd`,
and `%` written from the wrong directory.

### 26. Since last pass

`:since-pass` asks what changed in the open project files since this
command passed. The focused compile buffer or review chooses the run.
Elsewhere the last run started chooses it. The key includes the
project root and all resolved steps, their directories
and argument vectors. The root is the workspace around the first step,
falling back to its directory, which is also what a remote run uses.

At launch, share the piece trees of saved, loaded, writable files open
under that root. Skip private files and sources borrowed solely for
other multibuffers. The entire chain must finish successfully for this
candidate to replace the last pass. A retry gets a fresh candidate.
An obsolete process id cannot finish it. Cancellation, launch failure
and a failed step discard the candidate. Making a file private removes
it from both generations.

Only an explicit review computes line diffs against live buffers. Join
touching excerpts with two lines of context and report both line counts
so a deletion has a visible location. Rank by overlap with a location
in the failed step's output, then by other changes in the same files.
Locations are hints and can drift after edits. The review never opens
paths from output. Labels describe the moment the command ran while
edits, undo and writes use the usual multibuffer source mapping.
Each key owns a separate review and undo stack. Refreshing a review
keeps that association across tab switches. Hidden source files stay
open when the review changes or closes.

Keep ten project and command pairs in memory. Limit each snapshot
and comparison to 128 files, 512 KiB each and 2 MiB total. Read up to
256 KiB of the failed step's output and display at most 100 excerpts
and 128 names outside the checkpoint. No source text is persisted.

## Not built

- ~~A program that colours only on a terminal and reads none of the
  variables (gcc and clang without `-fdiagnostics-color`, `go`): plain,
  but for `error:` and `warning:`.~~ Decision 15.

- ~~rust-analyzer's runnables as a kind (the test at the caret).~~
  Decision 18.
- ~~A deducer registry for plugins (Decision 1's beaten).~~ Decision 17.
- ~~Other nushell files than `build.nu` (a `toolkit.nu`, nushell's own
  habit), and a parameter's completer offered in the prompt.~~ Decision
  16.
- ~~`run.command` as a `tools` entry: the same shape question as
  `compile.command`, left for its own round.~~ Decision 14.
- A bare `:compile` again by Decision 19's "here": the last line run in
  the caret's workspace, not the last run anywhere (Decision 2 as it
  stands).
- ~~Decision 16's `nu` completer is still asked on the frame (a second at
  most, once per file change); Decision 23's job would take it off.~~
  Decision 16, amended.
