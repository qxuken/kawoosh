# Files

Finding and opening files, and changing them on disk: the file manager
`dir`, the pickers, directory jumps, links, copying paths, a file's
bytes, pictures, the disk-usage pane and a SQLite database.

## The file manager

`dir` shows a directory as a buffer: one line per entry, directories
ending in `/`, with `../` at the top. You change the files on disk by
editing the lines, then writing with `:w`.

- **Rename** an entry by editing its line.
- **Create** a file by adding a line; end it with `/` to make a
  directory.
- **Delete** an entry by deleting its line.
- **Move** an entry by cutting its line (`dd`) and pasting it in
  another listing. **Copy** it by yanking and pasting instead. A pasted
  line keeps track of the entry it came from — also when the listing
  you yanked it in has gone on to another directory since, in the same
  pane.

Every editing feature works here, so several selections, `:s`, macros
and `.` all become bulk file operations. As you edit, each changed line
says what the write would do with it: `← new`, what a renamed entry was
called, `← move from ../b/`. Sizes and modification times are drawn
past the names, in a column past the widest of them, and are not part
of the text.

A directory says no size until you ask: `gS` sizes them, everything
under each counted, hidden and ignored files too. The totals fill in as
they are counted, `…` until then, and nothing waits on them. A listing
sorted by size (`ms`, `mS`) sizes its directories without being asked,
and once the count is done it is listed again in their order — unless
you have edited it. `<C-l>` counts again. For a whole tree to clean up,
see [disk usage](#disk-usage).

`:w` shows every change in a confirm before anything happens. `y` or
`<CR>` on **Apply** applies them, `n` or `<Esc>` cancels. Deleted files
are removed, so read the list first. A deleted entry leaves the listing
at once, even a folder of many gigabytes: it is renamed aside and
removed in the background, and copies are made in the background too,
so the window never waits on the disk. A removal that takes longer than
a moment shows a corner progress line in both `dir` and the disk-usage
pane: selected entries processed and elapsed time. A selected directory
counts as one entry while its contents are removed. The count of changes
appears when the last of it is done. A folder that cannot be removed whole —
a program running from it, a file another program holds — comes back
under its own name with what is left, and an error says how many files
and one of them: free it and delete it again. If two lines claim the same name,
the write refuses and says why rather than guessing.

Edits in a listing are kept if you leave it: come back and they are
still there until `:w` applies them or `<C-l>` drops them.

| keys | what |
|---|---|
| `-` | the current file's directory, the caret on the file; in a listing, up a level (`:dir`) |
| `_` | the working directory's listing, from anywhere (`:dir .`) |
| `<CR>`, double click | open the entry under the caret: a directory is listed, a file opened |
| `<C-c>` | back to the buffer the listing was opened from (`:dir close`) |
| `<C-l>` | read the directory again, asking first if the listing has edits (`:dir refresh`) |
| `<C-p>` | show or hide a preview of the entry beside the listing (`:dir preview`) |
| `ma` `ms` `mm` `me` | sort by name, size, modification time, or type (extension) |
| `mA` `mS` `mM` `mE` | the same, reversed |
| `g.` | show or hide dot files (`:dir hidden`, the `dir.hidden` setting) |
| `gS` | size the directories, or stop (`:dir sizes`, the `dir.sizes` setting) |
| `~` | make the listed directory the working directory (`:dir cd`) |
| `gX` | show the entry under the caret in Finder, Explorer or your desktop's file manager, selected (`:dir reveal`); on `../`, the listed directory itself |
| `<C-w>.` | a terminal in the listed directory (`:terminal here`) |
| `<C-w>/` | the listed directory again, in a pane beside (`:dir here`) — two listings to browse side by side, each moving on alone |
| `<C-w>u` | the disk usage of the listed directory (`:du here`) |
| `gz` | jump to a directory you use often ([directory jumps](#directory-jumps), zoxide's): the pick is listed here |

Directories are always listed before files. The sort you choose is
remembered for that directory, and a directory you have not sorted is
listed in the order you chose last — by name until you choose one.
Both are kept when kawoosh restarts. Because `m` sorts in a listing, it does not set a
[mark](search.md#marks) there.

A listing updates by itself when something else changes the directory,
unless you have edits in it. Entries are coloured by their git status:
untracked and added green, modified in the command colour, a conflict
red, and what git ignores faint — `.git` too, and a directory git
ignores as a whole, not one that merely holds ignored files.
The previous colours appear immediately while Git is asked again in the
background. Local writes inside an open listing's tree, ignore-rule
changes and repository changes refresh its colours without reopening it.
On a remote host, `<C-l>` also rechecks deep external writes that its
named-path polling cannot see.
`dir.vcs_enabled = false` leaves the listings plain.

### Permissions and owners

`:dir chmod MODE` sets the mode of the entry under the caret — or of
every entry under a caret when there are several, or of every line a
visual selection covers. MODE is what `chmod` takes: octal (`755`,
`644`) or symbolic (`u+x`, `go-w`, `a=r`, `u=rwx,g=rx,o=`, `+X`). A
symbolic mode with no `u`, `g` or `o` is for everyone: `+x` is `a+x`,
whatever your umask says. `:dir chown OWNER`, `OWNER:GROUP` or `:GROUP`
sets the owner and the group, by name or by number; taking a file from
another user needs the rights `chown` needs.

A line you renamed but have not written yet still means its file on
disk; a line you typed in is nothing on disk until `:w`. Links are
followed. `:dir chmod!` and `:dir chown!` also change everything under a
directory — a link inside is left alone — and nothing else changes more
than what you picked. An entry that cannot be changed is named in an
error and the rest are changed anyway; `<C-p>` shows an entry's mode
and owner (`rwxr-xr-x  me:staff`).

On a remote host the same commands work over SFTP — an owner by number
only there, since SFTP has no names — and through the host's own
`chmod` and `chown` on a host with no SFTP.

### Several listings at once

`:dir PATH` lists a directory (or a file's directory, the caret on the
file); `:dir %` lists the current file's. Moving around reuses the same
buffer, so browsing leaves no trail of buffers behind. `:dir! PATH`
opens a new listing instead, so you can keep several open side by side
in [panes](panes.md). `<C-w>/` (`:dir here`) is the quick way there:
the directory you are in — listed, or the file's — in a pane beside,
ready to browse on its own. `:w` in any of them plans the changes of all of
them in one confirm, which is how you move files between directories:
cut in one listing, paste in another, `:w`.

## Pickers

A picker is a pane below the current one: a query line on top, the
matching rows, and a preview of the row under the cursor. Typing
filters the rows with fuzzy matching; files you open often and
recently rank higher.

A space splits the query into words, and a row matches when every
word does, each anywhere in it and in any order: `carnet main` finds
`roles/carnet/tasks/main.yml`, and so does `main carnet`. A word spelled
whole ranks first — `main` puts `main.yml` before `maintenance.yml`. A
word with a capital in it matches case, one without matches either;
`\ ` is a space to match. The same goes for the launcher, the commands
and every other list you type into to narrow.

| keys | picker |
|---|---|
| `<leader>f` | files under the working directory (those git does not ignore) |
| `<leader>F` `<leader>sF` | files under the current file's directory, or the listing's (`:picker files here`); in a directory the project ignores, such as `node_modules` or `target`, all of its files |
| `<leader>g` | grep the project as you type (needs `rg`) |
| `<leader>G` `<leader>sG` | grep from the current file's directory (`:picker grep here`) |
| `<leader><leader>` | open buffers, the current one last, so `<CR>` at once goes to the previous one; the query matches a buffer's path too, so a directory finds the buffers under it, a name's match first |
| `<leader>/` | lines of the current buffer |
| `<leader>.` | buffers, then files opened before, then all files |
| `<leader>so` | files opened before in this workspace |
| `<leader>ww` | workspaces worked in before: `<CR>` a new tab on one (or the tab already on it), `<C-o>` this tab moved there |
| `<leader>sd` | directory jumps (below) |
| `<leader>ic` | every command |
| `<leader>t` | tools to run in a terminal: lazygit, top, a shell, and those your settings add |
| `:terminal shell`, `:picker shells` | the shells on the PATH, your default first: `<CR>` a terminal whose shell is the one picked ([terminal](terminal.md)) |
| `grs` `grS` `<leader>'` | symbols, workspace symbols, marks ([search](search.md#marks)) |
| `<leader>cC` `gra` | compile commands, code actions ([code](code.md)) |
| `<leader>sr` | the last picker again, its query and cursor as you left them |

`:picker NAME` opens any of them by name.

In the same workspace, `<leader>sr` keeps the directory and the
`<A-g>` setting for files and grep. The files picker returns to the
same path even if the order changed. If that file is gone, it uses
the old row, or the last row if the list is shorter.

### Keys in a picker

The query starts in insert mode. `<Esc>` puts it in normal mode, where
the usual editing keys work on the query line and `j` `k` move the
cursor; `<Esc>` again closes the picker.

| keys | what |
|---|---|
| `<C-n>` `<C-p>` | next, previous row, wrapping round |
| `<Down>` `<Up>` `<C-j>` `<C-k>` | next, previous row |
| `<PageDown>` `<PageUp>` | a page down, up |
| `j` `k` `gg` `G` `<C-d>` `<C-u>` | in normal mode: move the cursor |
| `<A-j>` `<A-k>` | scroll the preview, from the query too (`J` `K` in normal mode) |
| `<CR>` | take the row: a file at its line, a buffer, a command |
| `<C-v>` `<C-s>` `<C-t>` | open a file or buffer in a split beside, a split below or a new tab |
| `<C-c>` | close, from either mode |
| `<A-p>` | hide or show the preview in this picker, even where it is too small for one or `picker.preview` is `off`; the next picker follows the setting again |
| `<A-w>` | wrap long rows instead of cutting them |
| `<A-g>` | in files and grep: ignored and hidden files too, or not (`⌥g ignored` in the head, lit while on) |
| `<A-h>` `<A-l>` | make the list smaller, bigger against the preview: the divider left, right beside it, up, down under it |
| `<A-S-h>` `<A-S-l>` `<A-S-k>` `<A-S-j>` | the picker's pane narrower, wider, taller, shorter, as in any pane |
| `<A-/>` | the keys' legend under the list, or not |

A click puts the cursor on a row and a second click takes it. The size
and the divider you leave are kept for the next picker.

The preview goes where the picker has room for it, decided again as
the pane or the window is resized: beside the list when the picker is
wide enough for both (about 30 characters of list and 40 of preview)
and tall enough for 4 lines of preview, below the list when it is tall
enough for 4 rows and 4 lines and wide enough for 24 characters of
preview, and nowhere when it is neither — the head then ends in
`⌥p preview`. Once placed, the preview stays until its room falls a
tenth short, so a pane resized near the edge does not flip it back and
forth.
`picker.preview` set to `right`, `below` or `off` puts it there always.
The divider under a list drags too.

A narrow picker's head drops the words of its `⌥g` and `⌥p` chips first,
then shortens the count (`12/4031`), then drops the title, so the query
always has room. A path too long for the list loses its start, not its
file name: `…/kept/apart/the_file_name.rs`.

A file picker lists at most 200 000 files; the count says
`walk stopped at …` when there were more.

Some pickers have keys of their own: in buffers, `<C-x>` closes the
row's buffer (asking first if it has unsaved changes) and `<C-a>`
switches between this tab's buffers and every tab's. In marks, `<C-x>`
deletes the mark.

## Directory jumps

`<leader>sd` (or `<C-S-z>`, which also works from a
[terminal](terminal.md) pane) lists the directories you use most, from
zoxide when it is on your shell's PATH and from kawoosh's own memory
otherwise. The memory counts the directories you go to inside kawoosh
either way, so it is ready if zoxide goes away. In a [listing](#the-file-manager), `gz` opens it too.

| keys | what |
|---|---|
| `<CR>` | make it the working directory; from a listing, list it there; from a terminal pane, type `cd 'PATH'` into the shell when it sits at an empty prompt |
| `<C-o>` | list it in `dir`, the working directory left alone |
| `<C-v>` `<C-s>` | list it in a split |
| `<C-t>` | a new tab on it: its working directory, listed |

From a shell running inside kawoosh, `kawoosh pick dirs [QUERY]` opens
the same picker and prints the directory you pick, so a shell function
can `cd` to it. In nushell:

```nu
def --env zk [...q] { cd (kawoosh pick dirs ...$q) }
```

## Links

`gx` (`:open link`) opens the link under the caret:

- a markdown link's destination, including `file.md#heading`;
- a URL, in the system's browser;
- a path as compilers and tools print it, with its line and column:
  `src/app.rs:42:7`, `a.ts(3,5)`. It is looked for beside the current
  file first, then under the working directory. A directory is listed
  in `dir`.

{{mac:⌘-click}}{{pc:Ctrl-click}} does the same where you click.
In a terminal pane, {{mac:⌘-click}}{{pc:Ctrl-click}} opens paths and URLs in the output.

## Copying paths

These put the path on the clipboard and in the register. In a `dir`
listing they copy the entry under the caret (the listed directory's on
`../`).

| keys | copies |
|---|---|
| `<leader>yp` | the path from the working directory (`:path copy relative`) |
| `<leader>yP` | the absolute path (`:path copy absolute`) |
| `<leader>yd` `<leader>yD` | the directory, from the working directory and absolute |
| `<leader>yn` | the file name |
| `<leader>yN` | the file name without its extension |
| `<leader>yf` | the file itself, to paste into {{mac:Finder}}{{pc:the file manager}}, a mail or a chat as the file (`:path copy file`); its whole path goes in the register. In a listing, every entry the selection covers |

## A file's bytes

`:hex [PATH]` opens a column over a file's bytes as they are on the
disk — PATH's, or the focused buffer's file's: rows of sixteen (eight
or four in a narrow pane, or `hex.columns`), each its offset, its bytes
in hex and what they say as text. A file that is not text — a NUL in
its first eight thousand bytes — opens here by itself, rather than as
a buffer of repaired text (`hex.binary = false` for the buffer; `t` in
the pane opens this one as text). A file of any size costs a screenful,
read again each time it is drawn.

The cursor is one byte, lit in both halves; a click puts it, a drag
selects. The foot says its offset and what starts there: the byte in
binary, the integers and floats of each width, the character.

| keys | what |
|---|---|
| `h` `j` `k` `l`, the arrows | a byte, a row; a count before any |
| `w` `b` | the next group of four bytes, the one before |
| `0` `$`, `gh` `gl` | the row's first byte, its last |
| `gg` `G` | the file's first byte, its last |
| `<C-d>` `<C-u>`, `<C-f>` `<C-b>` | half a screen, a whole one |
| `Ngo` | to byte N |
| `go`, `:hex goto OFFSET` | asks for an offset: `0x1F0`, `496`, `+16` or `-0x10` from the cursor, `50%` |
| `/`, `:hex find BYTES` | finds from the cursor on: text as it is, or `0x` and hex digits (`0xDEADBEEF`, `0x de ad`) |
| `n` `N` | the next one, the one before, round the file's ends |
| `v` | starts a selection the moves stretch; `<Esc>` drops it |
| `y` `Y` | copies the selection, or the byte, as hex, as text |
| `e` | the byte order the foot reads numbers in |
| `t` | opens the file as text after all |
| `q` | closes |

Bytes are written over, never put in or taken out, so the file stays
as long as it is. They are typed into the half the cursor is in: two
hex digits make a byte in the hex half, a character is its bytes in
the text half. A changed byte is drawn in the warning colour until you
write it. A write checks the file's size, modification time and the
original bytes before changing the edited ranges in place.

If a text buffer or undo snapshot in this process still maps the file,
the write stages a full replacement so those snapshots stay intact.
This needs space for a second copy. If replacement would split hard
links or change the owner, Kawoosh refuses the write.

Open the same path with `:hex` to recover unwritten bytes. With a
working store, drafts survive a restart. Edits to different offsets
from separate windows share a draft. A save clears only matching changes.
If another window changed the same byte or the store is unavailable,
the pane warns you. Save or resolve those edits before quitting.

| keys | what |
|---|---|
| `r` | takes one byte over the cursor's |
| `R` | takes bytes from the cursor on until `<Esc>`; `<BS>` takes the last back |
| `<Tab>`, a click | the keys into the other half |
| `u` `<C-r>` | undo, redo |
| `]c` `[c` | the next changed byte, the one before |
| `<C-s>`, `:hex write` | writes the changes; `:hex write!` over a file that changed on disk |
| `:hex revert` | drops every change not written |

## A picture

`:image [PATH]` opens a column over a picture: a still (PNG, JPEG,
WebP, BMP), one that moves (GIF, APNG, animated WebP), or a drawing
(SVG). A file named as a still or a moving one opens here by itself
(`image.open = false` for its bytes); an SVG is text and opens as
text, and `:image` from it draws it beside its source, again at each
save. The picture is fitted to the pane — never larger than it is, but
for a drawing, which is drawn at whatever size it is shown.

| key | |
|---|---|
| `+` `-` | zooms in, out, about the pane's middle |
| `0` | its own size |
| `f` | fits it to the pane again |
| `:image zoom N` | a percent of its own size (`250`, `50%`), or `fit` |
{{mac:| a pinch on the trackpad | zooms in, out, about the pointer |
}}| `h` `j` `k` `l`, the wheel, a drag | move over what does not fit |
| `<C-d>` `<C-u>` | half a pane down, up |
| `p` | holds a picture that moves, and lets it go |
| `.` `,` | a frame on, a frame back |
| `b` | the ground under it: light, dark, the pane's own (`image.backdrop`) |
| `n` `N` | the next picture of the folder, the one before |
| `r` | reads the file again (one that changed is read by itself) |
| `t` | opens it as what it is under the picture: text, or bytes |
| `q` | closes |

Past twice its size a picture's pixels are drawn as squares. A file
past `image.max_mb` (64) is not read; a still past 8192 pixels a side
is shown scaled down, and a moving one keeps the frames that fit in
256 MB. The file manager's preview and the picker's draw the same
pictures.

## Disk usage

`:du [PATH]` (`<leader>wu` for the working directory) opens a column
that sizes every directory under PATH, hidden and ignored files
included, staying on PATH's disk. Totals fill in as they are counted;
one not ready yet shows `…`. It lists one directory at a time, largest
first, each entry with its size, a bar and its share. Each tab's pane is
its own: `:du` in another tab walks there without touching the first.
`:du here` (`<C-w>u`) walks the directory you are in: the file's, the
listed one, a terminal's, or the one this pane is on — the same places
`<C-w>.` opens a terminal in. (A folder named `here` is `:du ./here`.)

| keys | what |
|---|---|
| `j` `k` `gg` `G` `<C-d>` `<C-u>` | move |
| `l` `<CR>` `<Right>` | into a directory, or open a file |
| `h` `-` `<Left>` | up, not past where you started |
| `s` | sort by size, name, or file count |
| `m` | mark an entry, or unmark it; marks stay as you move between directories |
| `d` | delete this directory's marked entries, or the one under the cursor, after the same confirm `dir` uses; marks elsewhere stay |
| `D` | delete every marked entry, in whichever directory it is |
| `o` | list the directory in `dir` |
| `<C-w>.` | a terminal in the directory (`:terminal here`) |
| `<C-w>/` | the directory listed in `dir`, in a pane beside (`:dir here`) |
| `<C-w>u` | walk the directory on show from the top (`:du here`) |
| `r` | count again |
| `q` `<Esc>` | close |

## A database

`:sqlite [PATH]` opens a column over a SQLite file — PATH's, or the
focused buffer's file's: its tables and views on the left, each with
its row count; a query line over a grid of rows on the right. A file
whose first bytes say `SQLite format 3` opens here by itself
(`sqlite.open = false` for its bytes; `t` in the pane opens them).
The first table is browsed at once, a page of rows at a time
(`sqlite.rows`, 1000), the next page read as the cursor reaches the
last. Nothing is held open between frames: `r` reads the file again,
and what is shown is what the file says now.

The grid's cursor is one cell; the foot says its row, its column with
the declared type, and its value whole. A column is as wide as its
widest value, up to `sqlite.cell_width` (40) characters. Numbers sit to
the right, `NULL` is faint, a blob shows its first bytes and its size.

| keys | what |
|---|---|
| `<Tab>` | the keys to the other half: the tables, the grid |
| `j` `k`, the arrows | a row; a count before any |
| `<CR>` `l` in the tables | browse the table under the cursor |
| `h` `l` | a column |
| `0` `$`, `gh` `gl` | the row's first column, its last |
| `gg` `G` | the first row, the last one read |
| `<C-d>` `<C-u>`, `<C-f>` `<C-b>` | half a screen, a whole one |
| `o`, a click on the header | sort the browsed table by the column; again, the other way |
| `y` `Y` | copy the cell; the row, tab-separated |
| `i` | the keys into the query line |
| `r` | read the file again |
| `t` | open the file as bytes after all |
| `q` | close |

The query line is a line of the editor: `<CR>` runs what it says and
hands the keys back to the grid, `<Esc>` is its normal mode and `<Esc>`
again the grid; `<C-p>` `<C-n>` walk the lines run before on this
file, kept across runs. `:sqlite query SQL` runs from the command
line, `:sqlite browse TABLE` browses one. A query's rows replace the
grid's; several statements run in turn, and one without rows says how
many it changed and reads the tables again, counts and all. An error
is SQLite's words, in the foot.

In a browsed table, `c` or `<CR>` puts the cell value in the line.
Press `<CR>` to update the row by its rowid or, for a table
`WITHOUT ROWID`, its primary key. SQLite converts the text to the
column type, so `42` in an INTEGER column is an integer. `x` sets the
cell to NULL. For a blob, use `x` or a query.

`u` restores the last cell you changed, even if you switched tables or
edited the key itself. If the row is missing or the cell value changed
since the edit, Kawoosh skips that undo and tells you. Press `u` again
for the previous edit. Views, query results and rows without a usable
key are read-only in the grid.

If the grid says `select a cell before editing`, move to the cell with
`h` `j` `k` `l` or click it. This can happen when a row moves beyond
the loaded pages or another tab writes to the database.

If a trigger moves the edited row to a new key, undo follows it. If a
trigger deletes or replaces the row during an edit or undo, Kawoosh
rolls back the operation, including the trigger’s writes. It also
rolls back a silent deletion caused by an `ON CONFLICT REPLACE`
constraint in another table.

SQLite cannot track triggers on virtual tables. If a write to another
table causes extra changes, Kawoosh skips earlier virtual table undos
to avoid changing a replacement row. It also skips earlier tracked
undos if a single write exceeds the 4,096-record key change log.

A successful read-only SQL query keeps grid undo. Running SQL that can
write clears it. A failed batch also clears it because earlier statements
may already have committed. A write in another tab on the same database
refreshes this grid and clears its undo history too. If a batch mentions
`ATTACH` and can write or fails, Kawoosh clears grid undo in all open
databases because the batch may have changed any of them.

| keys | what |
|---|---|
| `c`, `<CR>` | the cell's value into the line, to change; `<CR>` writes it |
| `x` | NULL |
| `u` | the last change put back |
| `<Esc>` | an edit not written dropped; the status cleared |
