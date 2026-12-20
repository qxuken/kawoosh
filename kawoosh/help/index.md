# kawoosh help

- **First visit?** Type `:tutor` and press Enter. Change three words in one edit, then learn the basics at your own pace.
- **Know Vim?** Try `:tutor fork` to follow two leads or `:tutor json` to reshape a nested response.
- **In a project?** Read [workflows](workflows.md) for filtering search results, investigating failed builds and checking recovery.

Use `:help TOPIC` for a page, a command (`:help open link`), a key
(`:help gx`) or a heading (`:help search by example`).

## Reading these pages

A page is a markdown file shown rendered and read-only. Put the caret on
a link and press `gx` to follow it, or {{mac:⌘-click}}{{pc:Ctrl-click}} it. `:help` brings you back here; `[b` and `]b` step through the
buffers you have open, the pages among them.

## The pages

| page | what it covers |
|---|---|
| [start](start.md) | opening files, the command line, the leader and the which-key, saving, files changed on disk, undo |
| [editing](editing.md) | modes, motions, several selections, helix's selections, surround and the rest |
| [panes](panes.md) | splits, tabs, the strip of columns, the dock, workspaces |
| [files](files.md) | the file manager, the pickers, directory jumps, links, a file's bytes, pictures, disk usage, SQLite databases |
| [search](search.md) | `/` and `*`, the project search, multibuffers, lists, marks |
| [code](code.md) | syntax, language servers, diagnostics, compile commands, manual pages |
| [diagrams](diagrams.md) | `.kdraw` files: boxes, arrows and groups on a grid, the keys and the mouse, Excalidraw export |
| [vcs](vcs.md) | hunks in the gutter, staging them, reviewing a branch, blame, history, worktrees |
| [terminal](terminal.md) | terminal panes, scrollback, copy mode, tools, `$EDITOR` |
| [memory](memory.md) | everything yanked and deleted, the undo tree, secrets |
| [look](look.md) | themes, fonts, the markdown buffer |
| [settings](settings.md) | where settings live, how they layer, the ones worth knowing |
| [lua](lua.md) | extending kawoosh: commands, keys, hooks, panes of your own, where a frame's time goes |
| [remote](remote.md) | editing on another machine over ssh |
| [commands](commands.md) | every command there is now, with what it does |
| [keys](keys.md) | every key bound now, by mode |

The last two are written from the editor as it runs, so they include
what your `init.lua` and plugins added.

## Where kawoosh keeps things

Your settings are `settings.lua` and `init.lua` in `~/.config/kawoosh/`
(see [settings](settings.md)); your fonts go in its `fonts/` folder.
The memory, the histories and the sessions are in
`~/.local/share/kawoosh/state.db`; pictures of the window (`:screenshot`)
in its `screenshots/`, terminal recordings in its `recordings/`.
