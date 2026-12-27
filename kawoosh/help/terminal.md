# Terminals

A terminal pane runs your shell, or any program, inside kawoosh, beside your buffers. This page covers opening one, which keys reach the shell, scrollback and copy mode, tools, opening paths from the output, shell integration, `$EDITOR`, and recording a terminal for a bug report.

## Opening a terminal

| how | what |
|---|---|
| `:terminal`, `:term` | a terminal running your shell, in a column of its own (`terminal.place`) |
| `:terminal CMD` | a terminal running CMD, as a line your shell runs |
| `:terminal shell NAME` | a terminal whose shell is NAME (`zsh`, `pwsh`, a path to one) for this pane only, in place of `terminal.shell`. `<Tab>` completes the shells on the PATH |
| `:terminal shell`, `:picker shells` | the shells on the PATH as a picker, your default first: `<CR>` starts the one picked |
| `<C-w>!` | a terminal, in the working directory (`terminal.place`) |
| `<C-w>.`, `:terminal here [CMD]` | a terminal where the pane in front is: a file's directory, the directory a listing or `:du` is on, a terminal's shell's |
| `<C-w>u`, `:du here` | the disk usage of the same directory ([files](files.md#disk-usage)) |
| `t` in the launcher | a new split (`<C-w>v`, `<C-w>s`) or tab opens on the launcher; `t` there makes it a terminal |
| `:!CMD` | CMD in a terminal below; `%` is the file, `%:h` its directory, `%:t` its name, quoted for the shell. `<Tab>` completes CMD's arguments from carapace and paths, as `:compile`'s ([code](code.md#compile-commands)) |

Kawoosh hides private command arguments from terminal titles and startup errors. A private replay hides the recording path. In both cases, `r` cannot repeat the command. Copying selected output from a private terminal marks the clipboard entry as concealed where the platform supports it. {{pc:Use `<C-S-c>` to copy a private selection outside RAW mode. Plain `<C-c>` reaches the program. }} You can still open links, but Kawoosh hides their destinations on hover and in messages. Programs can still print their arguments, and a recording saves what the terminal displays.

A `:!CMD` pane stays when CMD ends, how it ended printed under its output (`[finished]`, `[exited with 2]`) and `DONE` on the status line. With no program left to hear them its keys are normal mode's: `r` runs the line again in the same pane and directory (`:terminal again`), `q` closes the pane, `<C-S-x>` makes the output a buffer. A shell, or a `:terminal CMD`, that ends takes its pane with it.

A terminal opened from another terminal starts in that shell's directory; otherwise it starts in the working directory. `<C-w>.` starts it where you are instead: beside the file, in the listed directory. A plugin's pane says where it is with `here` in `kawoosh.view`'s options ([lua](lua.md)). Set `layout.new_pane = "terminal"` to make every bare split a terminal without asking.

The shell is `terminal.shell`, or `$SHELL` when that is empty (`/bin/sh` without one, `%ComSpec%` on Windows). `:terminal CMD` and `:!CMD` run CMD through that shell, so `:terminal zsh` with nu as your shell is zsh inside nu: nu's login config runs first and stays as zsh's parent. `:terminal shell zsh` starts zsh itself, with nothing in between, as a shell is started (`zsh -l`, `pwsh -NoLogo`, `cmd`). When a session is restored, each shell pane is started again in the directory it was left in, and as the shell it was; a terminal started with `:terminal CMD` is not, and scrollback is not kept.

A terminal whose directory is on a remote host runs its shell there over ssh, with `$EDITOR` still reaching this window. See [remote](remote.md).

## Which keys are the shell's

Almost every key goes to the program in the terminal, including `<C-w>`, `<C-l>` and `<C-r>`. What kawoosh keeps:

| keys | what |
|---|---|
| `<Esc>` | clear the selection in the focused terminal. With nothing selected, the program gets `<Esc>` |
| `<C-\>` then keys | normal mode's keys, the which-key showing what can follow: `<C-\><C-w>l` a pane move, `<C-\><Space>f` the files, `<C-\>:` the command line, `<C-\><Space>mm` the memory |
| `<C-\><C-n>` | copy mode (below), as in vim |
| `<C-\><Esc>`, `<C-\><C-\>` | nothing: the keys are the program's again. Holding `<C-\>` down is one press: the program never hears it |
| `:terminal send KEYS` | types KEYS, in map notation, into the terminal: `:terminal send <C-\>` is the shell's quit (SIGQUIT), on purpose |
| `<C-\>r` | toggle raw mode for the program in front (`:terminal raw`) |
| `<C-S-h>` `<C-S-j>` `<C-S-k>` `<C-S-l>` | focus the pane left, below, above, right |
| `<A-S-h>` `<A-S-l>` `<A-S-j>` `<A-S-k>` | the pane narrower, wider, shorter, taller |
| {{mac:`⌘1`…`⌘9`, }}`<C-S-1>`…`<C-S-9>` | the Nth column (or pane) |
| `<C-Tab>` `<C-S-Tab>` | the next and previous tab |
| {{mac:`⌘=` `⌘-` `⌘0`}}{{pc:`<C-=>` `<C-->` `<C-0>`}} | this terminal's text bigger, smaller, back to the window's (its grid follows); {{mac:`⌘` or `Ctrl`}}{{pc:`Ctrl`}} and the wheel size it too; with {{mac:`⌥`}}{{pc:`Alt`}} every pane's ([look](look.md#fonts)) |
| {{mac:`⌘v`, }}`<C-S-v>` | paste the clipboard, bracketed when the program asks for it |
| `F12` | the devtools |

Any Ctrl+Shift or Alt+Shift chord{{mac:, and any ⌘ chord,}} runs its normal-mode binding instead of reaching the shell. {{mac:A ⌘ chord bound to nothing does nothing — but for ⌘⌫ ⌘⌦ ⌘← ⌘→, which a shell gets as `<C-u>` `<C-k>` `<C-a>` `<C-e>` (delete to the line's start, its end, go to its start, its end), and unless the program speaks kitty's keyboard protocol (below). ⌥⌫ is Alt+Backspace, every shell's delete-word. }}Your own normal-mode maps on such chords work from terminals too.

In an SSH domain, an empty prompt marked by OSC 133 can accept a paste directly. Otherwise Kawoosh asks before pasting because it cannot tell which remote program is reading. Press `y` to paste or `<Esc>` to cancel. New input or output while the clipboard or confirmation is pending cancels the paste.

Local Windows terminals queue up to 8 MiB of pending input. If a paste and its brackets will not fit, Kawoosh reports the failure and sends none of the paste.

Programs that speak kitty's keyboard protocol — neovim, helix, kakoune, fish 4, nushell, yazi — are sent every key as it is: `<C-i>` apart from Tab, `<C-S-l>` apart from `<C-l>`, Esc on its own, the keypad apart from the main keys, and, when they ask, key releases and a lone Shift. {{mac:A ⌘ chord kawoosh does not bind reaches them as a Super chord (`<D-j>` in neovim). }}The keys kawoosh keeps above are still its own, and so is {{mac:⌘-click}}{{pc:Ctrl-click}} on a link, even in a program that reads the mouse.

**Raw.** In a raw pane kawoosh keeps `<C-\>`{{mac: and the ⌘ chords it binds}}. `<Esc>` still clears a selection. Everything else — `<C-S-h>`, `<C-Tab>`, `<S-PageUp>`, F12 — goes to the program, and the status line says `RAW`. `<C-\>r` turns it on or off for the program in front: raw set at the shell's prompt stays through the commands you run from it, and the next full-screen program starts as `terminal.raw` says. `terminal.raw = { "nvim", "hx" }` makes a pane raw whenever one of those programs is in front. On Windows a program is named in lowercase with no `.exe`: `nvim`, `ping`.

Mouse: the wheel scrolls through history. Dragging selects text (a double click a word, a triple click a line){{mac:, and `⌘c` copies it}}. The middle button pastes the clipboard, as {{mac:`⌘v`}}{{pc:`<C-S-v>`}} does, and the right one opens a menu with Copy, Paste and Select All. When a full-screen program asks for the mouse it gets the clicks and drags of every button, the right one included (tmux's and htop's menus, a file manager's); hold Shift to select anyway.

## Scrollback

A terminal keeps `terminal.scrollback` lines of history (10 000 by default; a smaller number drops the rest at once).

| keys | what |
|---|---|
| `<S-PageUp>` `<S-PageDown>` | a page back into history, a page toward the prompt |
| `<S-Home>` `<S-End>` | the top of history, back at the prompt |
| {{mac:`⌘↑` `⌘↓`, }}`<C-S-Up>` `<C-S-Down>` | the previous prompt, the next one (needs [shell integration](#shell-integration)) |
| `<C-S-o>` | the last command's output onto the clipboard (needs shell integration) |

The `Shift` page keys go to the program instead while it has the whole screen (an editor, `less`, `htop`). Scrolled away from the prompt, the pane shows a scrollbar you can drag and a badge with the lines below it; click the badge to go back. Typing also jumps back to the prompt.

## Copy mode

Scroll up a page and pause. When there is room, **Copy mode to search**
appears beside the return badge. Click it or press `<C-S-x>`, then
use `/` to search and `q` to return to the shell. The hint retires after
you use copy mode in this session. Turning off `whichkey` hides it too.

`<C-S-x>` (or `:scrollback`) turns the terminal's whole scrollback into a buffer in the same pane, in the colours it was printed in, with the caret where the terminal's cursor was. The status line says `COPY`. Every editor motion, search, selection and yank works in it. `<C-\><C-n>` does the same, for vim hands.

To go back to the terminal: `q`, `<C-S-x>` again, or `<Esc>` once there is nothing left for it to clear (extra carets, a search's highlight). The shell keeps running meanwhile. Deleting the copy with `:bd` ends the shell if no other copy or terminal pane still holds it.

A line the program printed wider than the pane, which the terminal wrapped onto more rows, is one line in the buffer, so a yank of it has no line breaks the program did not print.

## Tools

A tool is a program you launch by name into a terminal pane: `:tool NAME`, the tools picker (`<leader>t`), or its letter in the [launcher](panes.md#the-launcher). `:tool NAME` goes to the tool's terminal in this tab, or starts one here: each tab runs its own. Kawoosh has `git` (lazygit, in the working directory), `top` and `shell`, and `compile` while `compile.default` names a command — the same line in a terminal, for a run you type into. Your settings add more, or replace these by name:

```lua
tools = {
  git = { cmd = "gitui" },                                    -- another git
  run = { cmd = "cargo run", cwd = "root" },
  serve = { cmd = "npm run dev", cwd = "root", dock = true, key = "v" },
  logs = "tail -f /var/log/system.log",                       -- a string is its cmd
}
```

| key | what |
|---|---|
| `cmd` | the command line it runs |
| `cwd` | `"root"` for the working directory, or a path; unset, the current file's directory |
| `place` | where it opens: `column` (a column of its own, the default), `under` the focused pane, or `dock` ([panes](panes.md#where-a-pane-opens)) |
| `dock` | `true` is `place = "dock"`: one terminal for every tab, which `:tool NAME` shows and hides |
| `restore` | a session starts it again where it was left, as it does `git`, `top` and `shell` |
| `key` | its letter in the launcher |

A project's `run` goes here too; `run.command` was the setting until 2026-10-07, and a settings file that still says it is told so. Saving the settings reaches the picker at once.

## Opening paths and links

Hold {{mac:`⌘`}}{{pc:Ctrl}} over the terminal: a URL, or a path that exists, is underlined under the pointer. Click it to open it: a URL in the browser, a file in an editor pane at the line and column it names (`src/main.rs:42:7`, `a.ts(3,5)`), a directory as a listing. A relative path is looked for in the terminal's directory first, then in the working directory. `gx` does the same in an editor pane.

Some programs print links on purpose, with text that need not be the address: `ls --hyperlink`, `gcc`, `delta`, `gh`, `rg --hyperlink-format`. Those come first. While one is under the pointer with {{mac:`⌘`}}{{pc:Ctrl}} held, its address shows at the bottom left of the terminal, so you see where a click goes before you click. A `file://` link opens in an editor pane, at the line its `#12` or `#L12` names; over ssh, a link names a file on that host. A link to a file on another machine says so and opens nothing.

## Images

Programs that speak kitty's graphics protocol draw images in a terminal pane: `timg -pk`, `chafa -f kitty`, yazi's previews, `viu`, plotting libraries with a kitty backend. An image sits at the cells it was drawn at and scrolls with them into the scrollback; clearing the screen or scrolling far enough takes it away. Over ssh an image travels in the output, so it works there too; a program that sends a file's name instead falls back to sending the image. Animation and tmux's way of passing images through are not supported yet.

## Shell integration

The shell reports its directory with OSC 7. On Windows, kawoosh also reads OSC 9;9, which Nushell sends by default for local drive paths. Either report lets `:terminal here`, `:dir here` and `:du here` follow `cd`. OSC 133 marks where each prompt, command and output begins. `:terminal integration` opens the lines to add for zsh, bash and nushell.

OSC 9;9 carries no hostname. If you start `ssh` inside a local terminal and a remote shell sends a Windows drive path, kawoosh can mistake it for the same directory on your PC. Terminals opened on a remote domain ignore OSC 9;9.

Without a directory report, kawoosh asks the local shell process on macOS and Linux. On Windows it uses the directory the shell started in. Without OSC 133, prompt jumps and `<C-S-o>` say so and do nothing.

`<C-S-z>` in a terminal opens the directory jumps picker (zoxide's directories, or kawoosh's own memory of them without zoxide). Picking one types `cd 'PATH'` and Enter, when the shell sits at an empty prompt; that needs the OSC 133 marks. From a shell, `kawoosh pick dirs` prints the pick instead; the integration lines define a `zk` function around it.

## $EDITOR inside kawoosh

Every kawoosh terminal gets these environment variables:

| variable | value |
|---|---|
| `EDITOR`, `VISUAL`, `GIT_EDITOR` | `kawoosh-edit` |
| `KAWOOSH_SOCKET` | how the command-line tools reach this window |
| `KAWOOSH_BIN` | the kawoosh binary (on Windows `kawoosh.com`, below) |
| `TERM_PROGRAM` | `kawoosh` (and `TERM_PROGRAM_VERSION`) |
| `TERM_APPEARANCE` | `dark` or `light`, as the window was when the shell started |
| `LANG` | from the system's language and region, in UTF-8 (`en_US.UTF-8`), when kawoosh was opened from the Dock or Finder and nothing names a locale (`LANG`, `LC_ALL`, `LC_CTYPE`). Without it `less`, and so `git log`, shows letters outside ASCII as `<D0><97>` |

So `git commit`, `lazygit`'s `e`, `crontab -e` or anything else that runs `$EDITOR` opens the file in a real kawoosh pane, not a second editor nested in the terminal. `kawoosh-edit [+LINE] PATH…` waits until the buffer is closed: `:wq` (or `ZZ`) hands it back, `:q!` discards. A file opened this way from the temp directory is private (see [secrets](memory.md#secrets)). With no path, `kawoosh-edit` reads piped or redirected standard input into a `*stdin*` scratch buffer; use `:w PATH` to save it to a file.

The same socket serves the `kawoosh` command inside a terminal:

| command | what |
|---|---|
| `kawoosh edit [--wait] [+LINE] PATH…` | open the paths here; `--wait` (`-w`) returns when the buffer is closed |
| `kawoosh ex LINE` | run LINE as a `:` command |
| `kawoosh theme` | print `dark` or `light`, for a prompt hook to follow the theme |
| `kawoosh pick SOURCE [QUERY]` | the picker on SOURCE (`dirs`, `files`…); prints the pick, or exits 1 |

On Windows the window is `kawoosh.exe`, a program cmd and PowerShell neither wait for nor read the output of. Beside it is `kawoosh.com`, a console program that runs it and waits, and cmd, PowerShell and nushell take it for `kawoosh` before the `.exe`. So `$d = kawoosh pick dirs`, `for /f %d in ('kawoosh pick dirs') do cd %d` and nushell's `cd (kawoosh pick dirs)` get the pick, in order and with its exit code. Typing `kawoosh.exe` by its full name skips it: the prompt comes back before the answer, and an answer captured or redirected comes back empty. Git bash and WSL wait for either.

## $EDITOR outside kawoosh

`kawoosh-edit` and the commands above work from a terminal that is not kawoosh's too — Windows Terminal, another editor's — where there is no `KAWOOSH_SOCKET`: they reach the kawoosh started last, and `kawoosh-edit`, `kawoosh edit` and `kawoosh pick` bring its window to the front. With none running, `kawoosh-edit` and `kawoosh edit` start one — on your last session, the file joining it — and the other commands say so and exit 1. To have `git commit` open in kawoosh from anywhere, set the editor to it, with kawoosh's folder on the `PATH`:

```
git config --global core.editor kawoosh-edit
```

## kawoosh with no window

`kawoosh --headless [PATH]` runs the editor with no window: the same startup, its frames drawn for nobody, for a script or an agent to drive and photograph without taking your screen or keyboard. Its first line out is `KAWOOSH_SOCKET=…`; with that set, `kawoosh ex LINE` runs a line in it, `kawoosh keys NOTATION` presses keys there (`'<C-w>v'`, `':w<CR>'`) and answers after the frame they reach, `kawoosh wait` answers once nothing it started is still out, and `kawoosh ex ':screenshot FILE.png'` answers once the picture is written. It never opens your last session, keeps a state db of its own (unless `KAWOOSH_STATE` names one), never asks to run a project's `.kawoosh/init.lua` (`:trust` runs it), and is not the kawoosh `kawoosh-edit` from another terminal finds. `--no-config` reads none of kawoosh's config — your `init.lua` and `settings.lua`, the project's `.kawoosh/settings.lua` and `.kawoosh/init.lua` — so it draws what kawoosh ships (a file's `.editorconfig` still applies); `--size 1100x760` and `--scale 2` are the frame's; `--dark` or `--light` picks the system's base; motion is reduced unless `--motion`. It ends on `:qa`, on Ctrl-C or `kill`, or when the pipe on its stdin closes.

## Bells

`terminal.bell` says what a program's bell does: `sound` (the default) plays a short chime, at most one every quarter second; `visual` plays nothing; `off` ignores it. Unless it is `off`, a terminal that rings while its tab is not in front marks that tab until you visit it. `editor.bell` (off by default) makes the editor ring for its own failures, such as a search with no match.

## Password prompts

When a program in the terminal turns echo off to ask for a password (`sudo`, `ssh`, `gpg`), the pane's title starts with `password ·`, and while that pane has the keys kawoosh turns on macOS's secure keyboard entry, so no other program can read what you type. It goes off by itself when the prompt is answered. A paste into a terminal is never remembered in the [memory](memory.md).

## Recording a terminal

To show a bug in how a terminal draws — the wrong letters, a line in the wrong place, a key a program did not hear — record it. Inspect the file before attaching it to a report. Even a private recording is a plaintext file.

| how | what |
|---|---|
| `:terminal record [CMD]` | a new terminal running CMD or your shell, recorded from its first byte. Its title ends in `· recording` |
| `:terminal record into FILE` | the same, into FILE |
| `:terminal record mark [LABEL]` | a marker in the recording: where the bug is |
| `:terminal record stop` | the recording finished; the shell keeps running. The shell ending finishes it too, and the message shows the path unless private |
| `:terminal replay [FILE]` | FILE played in a pane, at its pace; without FILE, the last recording if public |

A recording is a `.cast` file (asciicast version 2, as `wezterm record` and asciinema write) in `recordings` under the data directory (`~/.local/share/kawoosh/recordings`), named for when it began. It holds what the program printed, the sizes the pane was, and what you typed, except at detected password prompts. Some programs can still record hidden input. It also notes `TERM`, the shell and the locale (`LANG`) the shell was given.

A replay draws the recording again with kawoosh's own terminal: in a pane with no program behind it, at the recording's size, the status line saying `REPLAY` and the title how far it has played. A wait longer than two seconds is cut to two. Its keys are normal mode's: `r` plays it again from the start, `q` closes it, `<C-S-x>` makes what it drew a buffer. It plays asciinema's and WezTerm's recordings too, version 2 and 3.

New private recordings require an explicit FILE. When the recording or the replay command is private, the title and message hide the path and `r` is disabled. The replay still shows the program's output.

The format keeps text, so a byte that is not UTF-8 is recorded as `�`.

## Settings

| setting | default | what |
|---|---|---|
| `terminal.shell` | `""` | the program a terminal runs (`nu`, `pwsh`, a path); empty for `$SHELL` or the account's login shell |
| `terminal.scrollback` | `10000` | lines of history each terminal keeps |
| `terminal.bell` | `"sound"` | `sound`, `visual` or `off` |
| `terminal.escape` | `"<C-\\>"` | the key before normal mode's keys in a terminal; `""` for none, every key the program's |
| `terminal.place` | `"column"` | where `:terminal` and `:!` open: `column`, a column of its own, or `under` the focused pane in its column; `<C-w>s` then `t` is under either way |
| `terminal.raw` | `{}` | programs a pane is raw for while one is in front, such as `{ "nvim", "hx" }` |
| `editor.bell` | `false` | whether the editor rings for its own failures |
| `env.shell` | `""` | the shell whose `PATH` kawoosh borrows when started outside a terminal (from the Dock, Finder); empty for `$SHELL` or the account's login shell; read from `settings.lua` at startup, before `init.lua` runs |

See [settings](settings.md) for how to set them.
