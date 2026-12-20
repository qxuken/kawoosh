# Search

Finding things: searching the buffer, replacing with `:s`, the project
search and its live results, the lists of diagnostics and references,
marks, and the symbols picker.

## In the buffer

| keys | what |
|---|---|
| `/` `?` | search forward, backward (`:search`, `:search back`){{mac:; ⌘F opens forward Find}} |
| `n` `N` | the next, previous match, wrapping round the file |
| `*` | search for the word under the caret, as a whole word; in visual mode, for the selected text as it is |
| `<Esc>` | in normal mode, hide the match highlight; `n` still works |

The pattern is a regular expression, and letters match either case;
start it with `(?-i)` to match case exactly. The caret moves to the
first match as you type; `<Esc>` twice cancels and puts it back.
`<Up>` `<Down>` in the prompt walk earlier searches. Every match on
screen is highlighted until you search again or press `<Esc>`.

Each tab keeps its own pattern, highlight visibility and Find history.
Switching tabs restores them, including while the dock has focus.
The project search's query, options, replacement and results also stay
with their tab; `<leader>ss`{{mac: or ⌘⇧F}} opens that tab's project search.

`<Esc>` in normal mode clears one thing at a time: a pending operator
first, then extra cursors, then the search highlight.

`<C-n>` selects the word under the caret and then each next match, and
`<C-S-n>` selects every match at once; see
[editing](editing.md) for working with several selections.

## Replacing: `:s`

`:[range]s/PATTERN/REPLACEMENT/[flags]` replaces in the range, or on
the lines the selections touch when there is no range.

| range | lines |
|---|---|
| none | each line a selection touches |
| `%` | the whole buffer |
| `N,M` | lines N to M; `.` is the current line, `$` the last, `+N` `-N` relative |
| `'<,'>` | the selections: `V`'s lines, `v`'s characters (a match only inside one), a caret's line |

`:` in visual mode starts the line with `'<,'>`, so `vi(:s/a/b/g`
replaces inside the parentheses and nowhere else, and with several
selections (`<C-n>`) only in those. Before any other command the
`'<,'>` is dropped: every command acts on the selections already. A
`:s` from visual mode ends in normal mode, whether it changed anything
or not.

The flag `g` replaces every match on a line, not just the first; `i`
ignores case. In the replacement, `&` is the whole match, `\1`…`\9`
the groups, `\n` a newline and `\t` a tab. The pattern becomes the
search, so `n` walks what was replaced. One `u` undoes the whole
substitution.

As the line is typed the pane shows what it will do: the matches it
would take washed as the pattern is typed, then, once the replacement's
`/` is typed, each struck with its replacement after it. Nothing is
changed until `<CR>`; `<Esc>` leaves the buffer as it was. With no
match in sight the pane is taken to the first in the range, and put
back on `<Esc>`; the end of the command line says how many changes
`<CR>` would make ("10000+" past ten thousand). A row that wraps shows
the strikes but not the replacements.

## Project search

`<leader>ss` (or {{mac:⌘⇧F, }}`:search project`, `:grep`) opens the search
panel: one pane, a column of its own beside the one you were in, with
the bar on top and the results under it. `<leader>sS` (`:search here`) searches from the
current file's directory instead of the workspace's root. From visual
mode, the selection is put in the pattern field.

The bar has four fields on two rows: **find**, with the toggles,
**replace** and the count beside it, and **include** and **exclude**
under them, with `⌥/ keys` at the end for the legend. Include and exclude take
comma-separated globs:

| glob | matches |
|---|---|
| `*.rs` | a name, in any directory |
| `src/*.ts` | anchored at the search's root |
| `src/**/*.ts` | `**` is any depth |
| `src`, `src/` | everything under a directory |
| `*.{ts,tsx}`, `*.[ts,tsx]` | either extension |
| `*__test__*` | any name containing `__test__`, directories included |
| `!vendor` | in include, an exclude |

An exclude always wins. Ignored and hidden files are skipped unless
you turn them on with `<A-g>`, or name them: an include that spells an
ignored path from the root — `node_modules/foo/**`, `target`, a bare
`node_modules` — searches that path anyway, the rest of the project as
git sees it. A glob that starts with one (`**/node_modules`) names no
path. `.git` is never searched. A search reads at most 200 000 files,
and the count says so when it stopped there. A `(stopped: more)` warning
means a stage reached its match or file limit. In a search with multiple
stages, the count names the first stage that stopped. Even zero matches
can be a partial result. Narrow that stage and run the search again.

| keys (in the bar) | what |
|---|---|
| `<CR>` | run the search |
| `<A-CR>` | replace every match the results show (see below) |
| `<Tab>` `<S-Tab>` | next, previous field |
| `<A-r>` | regex on or off |
| `<A-c>` | match case, or smart case |
| `<A-w>` | whole word on or off |
| `<A-g>` | include ignored and hidden files |
| `<Up>` `<Down>` | earlier searches made in this workspace |
| `<C-S-j>`, `<C-j>`, `<Esc>` in normal mode | move down to the results |
| `<C-c>` | close the panel; the results are kept for next time |
| `<A-/>` | show or hide the legend of these keys, as in every pane (`keys.legend = "full"` to start with them shown) |

`:search project PATTERN` runs PATTERN at once. Running
`:search project` again, from anywhere, puts the keys back in the bar
as you left it, and makes the pane you ran it from the one the
results open files in. From the results, `<C-S-k>` (or `<C-w>k`) goes
back up to the field you were in, and `<C-S-j>` (`<C-w>j`) down again:
inside the panel, the bar and the results are two stops, as two panes
stacked would be. A click on a field moves the keys there too.

Broad project searches open editable excerpts for 16 files at a time.
Use the arrows or `:search page next` and `:search page prev` to turn
pages. Turning a page after editing refreshes the search to follow
moved matches. Wait for the refresh before replacing. **Show all** or
`:search page all` opens the full result. Replace all still acts on every
match. Ctrl-C in a search field returns to the document.

### Replacing

Changing the pattern, flags or filters disables both replace commands.
When the bar says `Filters changed · Enter to refresh`, press `<CR>`
in a field or use `:search run` from the results. The previous results
stay visible while the search runs. If you changed a file on another
page, refresh the results before replacing across pages. Deleting the
results with `:bd` also requires a new search. You can edit **replace**
without rerunning the search.

If a filter fails, you can still browse the preceding results. Correct
the filter and run the search successfully before replacing one match
or all matches.

Type the replacement in **replace** and press `<A-CR>`: every match
the results show is replaced, in every file, as one change. The files
are changed but not saved: `u` in the results undoes the whole
replace in every file, and `:w` there writes them. A line a `drop`
stage took out keeps its match, even when it is shown around another.

In the results, `<A-CR>` replaces just the match under the caret (or
the next one) and moves to the next match; `n` skips one. Each of those
is undone on its own.

With regex on, `$1`, `$2`… in the replacement are the pattern's
groups, `${name}` a named one, `$0` the whole match and `$$` a dollar
sign; write `${1}x` when a letter follows. `\n` and `\t` are a
newline and a tab. With regex off, the replacement is used as typed.

After a replacement the count says `replaced`. Press `<CR>` in the
search bar or run `:search run` from results to rerun all stages
against the updated text, including unsaved edits. A
replacement that found no matches leaves the count as it was.

### Stages: search in search

A search can have several stages, each working on what the one before
found. `<A-a>` adds a stage after the current one, `<A-k>` changes its
kind, `<A-x>` removes it, and `<A-h>` `<A-l>` move between stages.
Once there is more than one, a row under the fields shows them, like
`useState › in useEffect › drop test`; a click on one goes to it, its
`×` takes it out.

| kind | keeps |
|---|---|
| `in` | the matches of its pattern, in the files the stage before found |
| `keep` | the matched lines that also match its pattern |
| `drop` | the matched lines that do not match its pattern |

Include and Exclude filter files the same way in every stage. To omit
tests, enter `*.test.ts` in Exclude. Include keeps only those files.
Leave the pattern blank to filter files alone, even in a `drop` stage.
Pressing `<CR>` runs the current stage and every stage after it. If you
edited an earlier stage, the search starts there. Removing the only
stage clears the results.

### Search by example

In the results, select text on one line in Visual mode. Press
`<leader>s` and look at the key card. For a short, unmasked selection
it shows the example beside Keep and Drop. With the card open, press
`k` to keep matched lines containing that exact text or `d` to drop them. For example, select `approved` and press
`<leader>sk`. Kawoosh adds a case-sensitive literal filter and reruns the
search. `<A-x>` removes that stage. The original query stays intact.

## Multibuffers

The results are `*search*`, a **multibuffer**: each file's matches
with a few lines around them, under a header naming the file. It is
live. What you type in it is in the file at once, and a change to the
file elsewhere shows up in it. The gutter shows each file's own line
numbers, with its colours and diagnostics.

- Edit it like any buffer: several selections, `:%s`, macros. Edits
  that would touch a header or join two excerpts are refused.
- `n` `N` walk the matches, which are the current search.
- `u` undoes in the files the change reached.
- `:w` writes every changed file it shows.

| keys | what |
|---|---|
| `<CR>` `g<Space>` | open the file at the caret in the pane the search was opened from (the panel stays); with carets in several files, open them all |
| `<C-v>` | open the file in a column of its own, beside the panel |
| `<A-CR>` | replace the match at the caret with the bar's replace field, and go to the next |
| `zk` `zj` | show more of the file above, below the excerpt at the caret |
| `zo`, `<S-CR>` | show more both ways; on a `⋯`, fill it from both sides |

`search.context` sets how many lines are shown around each match.

### More lines around an excerpt

Every multibuffer — the search's results, the lists below — shows a
few lines around each place. `zk` shows more of the file above the
excerpt the caret is in, `zj` more below, and `zo` (or `<S-CR>`, as in
Zed) both; on a `⋯` line they show what it hides, from either side. A
click on a `⋯` does the same. Each shows `multi.expand` lines (5), or
as many as a count says: `20zj`. When an excerpt reaches the next one
of the same file the two become one and the `⋯` goes (a note between
them, a diagnostic's message, stays); a growth stops at
the file's start and end. The new lines are live like the rest: what
you type there is in the file. Running the search again, or a list
being made again, lays the excerpts out afresh.

A file the search opened stays out of `:ls` and the buffers picker
until you open it from the results or edit it. A multibuffer holds the
files it shows, as a pane does: `:bd` on one of them takes it out of
the pane and `:ls`, and its excerpts stay live. It closes when the last
multibuffer showing it does, unless it has unsaved changes.

A session brings the search panel back where it was, with the last
search made in the workspace in the bar, run again: the results are
the files as they are now.

## Lists

Diagnostics and references are multibuffers too, opened beside the
code with the caret in them.

| keys | what |
|---|---|
| `<leader>d` | the workspace's diagnostics (`:diagnostics`) |
| `<leader>D` | the current file's diagnostics (`:diagnostics buffer`) |
| `grr` | references to the symbol under the caret (`*references*`) |
| `gri` `gD` | implementations, declarations: one is jumped to, several are a list |
| `]q` `[q` | the next, previous place of the last list (`:cnext`, `:cprev`) |
| `<CR>` | open the place in the pane the list came from |
| `q` | close the list |

In the diagnostics list each message is written in full under its
line, files with errors first. It updates as diagnostics change, but
not while you are in it, so a fix you type does not shift lines under
you. `]q` `[q` walk the last list made, which may also be a
[compile](code.md#compile-commands) output, from the list or from the
file. `places.context` sets the lines shown around each place.

## Marks

A mark remembers a place: the line, its text, the word and the symbol
around it. If the file changes, the mark is found again by its text
or its symbol, and kawoosh tells you when it had to look ("found 12
lines down") or when the line is gone.

| keys | what |
|---|---|
| `m{a-z}` | mark the caret's place in this file |
| `m{A-Z}` | mark it for the workspace: `'A` opens its file from anywhere |
| `'{x}` | go to the mark's line, at its first non-blank |
| `` `{x} `` | go to the mark's line and column |
| `]'` `['` | the next, previous marked line in this file |
| `<leader>'` | the marks in a picker (`:marks`); `<C-x>` deletes the row's |

`:delmarks x` deletes a mark, `:delmarks!` every mark in this file. A
mark's letter is drawn in the gutter. Marks are kept in the
[memory](memory.md), so they last across restarts. In a `dir` listing,
`m` sorts instead.

## Symbols and the outline

`grs` lists the buffer's symbols. With an empty query it is a
tree in the file's order; type to filter, and each match shows the
symbols it is inside. A row reads as its line does, in the syntax's
colours: `pub fn window_icon`, `impl Marks`, `struct S`, `## Heading`
— what stands before the name on its line, then the name. A name with
nothing before it (a method with no keyword, a key) shows its kind
faintly instead, and a server's detail — a signature, a trait — rides
after. The cursor starts on the symbol the caret is in, and the pane
follows the cursor as you move, so the file itself is the preview.
`<CR>` stays there; `<Esc>` or `<C-c>` puts the caret back.

Symbols come from the language server and from the syntax tree, which
adds locals and markdown headings. Files with no server still have an
outline. The `symbols.source` setting chooses: `auto`, `lsp`, or
`syntax`.

In a test file the outline has the test runner's blocks — `describe`,
`it`, `test` and their kin by their titles, go's `t.Run` — so `grs`
lists a spec's tests.

`grS` searches the workspace's symbols through the language
server, and `<leader>/` does the same following for the buffer's lines.

### Breadcrumbs

An editor pane's title bar shows the symbols the caret is inside after
the file's name: `parser.test.ts › parser › with a table › skips`.
Click one to go to it. A narrow pane keeps the innermost and shows `…`
for the rest. `:breadcrumbs` (`<leader>ob`) turns them off or on for
the pane you are in, until you quit (that pane's own
`editor.breadcrumbs`, as `:setlocal` sets it); `editor.breadcrumbs = false` turns
them off everywhere. They come from the syntax tree, so a file with no
grammar has none.
