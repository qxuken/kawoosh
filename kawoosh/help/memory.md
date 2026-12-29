# Memory, undo and secrets

Kawoosh remembers every text you yank, delete or paste in, every file you attend to, and every state a buffer has been through. This page covers the working memory and its pane, putting and the yank-pop, the system clipboard, the undo tree, and how secrets are kept out of all of it.

## The working memory

Every yank, delete, change and clipboard paste is a *text* the memory keeps, newest first, with where it came from and when. There are no numbered or lettered registers to manage: the register is simply the newest text, and everything before it is still there to put again.

To delete or change without keeping the text, name the black hole first: `"_dw`, `"_cc`, `"_x`, or `"_d` on a selection. What it takes goes nowhere: not into the memory, not onto the clipboard, and the register stays what it was. `"_` lasts one command, and `.` repeats it.

Texts survive a restart, for `memory.text.keep_days` days (7) and up to `memory.text.max_mb` megabytes (8). Set `memory.text.max_mb = 0` to keep them for the session only; nothing you copy is then written to disk. A text over 1 MiB is never written.

## Putting

| keys | what |
|---|---|
| `p` `P` | put the newest text after / before the caret (below / above for whole lines) |
| `p` on a selection | replace the selection; what it replaced becomes the newest text |
| `P` on a selection | replace the selection, keeping the register as it was |
| `]p` `[p` | right after a put: swap what was put for the next newer / older text, COUNT steps |
| {{mac:`⌘v`, }}`<C-S-v>` (insert mode) | put the system clipboard at the caret |

The yank-pop (`[p` `]p`) walks the memory from the put you just made. The text you settle on becomes the register, so `p` puts it again, and one `u` takes the whole put back. Any edit ends the walk.

## The system clipboard

Every yank also goes onto the system clipboard. With `clipboard.system` on (the default), the other direction works too: when the window comes back to the front, or the keys come back to an editor pane from a terminal or another pane, whatever another program (or a terminal selection) put on the clipboard becomes the newest text, so a plain `p` puts it. Set `clipboard.system = false` to keep `p` to kawoosh's own texts; {{mac:`⌘v`}}{{pc:`<C-S-v>`}} still pastes the clipboard.

Text that a password manager marks as concealed or transient is not picked up this way; pasted explicitly, it is treated as a [secret](#secrets).

## The memory pane

`:memory` (`<leader>mm`) opens the memory in a pane beside the buffer. It has views; `<Tab>` and `<S-Tab>` move between them, and `:memory VIEW` opens on one.

| view | rows |
|---|---|
| `texts` | what was yanked, deleted or pasted in, with the text under the rows |
| `files` | files and scratches attended, with visits, time spent, edits, and any unsaved draft (`:oldfiles` and `:browse` open this view) |
| `recent` | everything attended, in order, newest first: "where was I" (`<leader>ml`) |
| `jumps` | this tab's active jumps (`‹` back, `›` forward) and one alternate route. Preview with `j` and `k`, resume with `<CR>`, open an alternate in a new tab with `<C-t>`, drop a saved stop with `x` (`<leader>mj`, `:jumps`, [editing](editing.md#jumps)) |
| `commands`, `searches` | command lines and searches |
| `pins` | pinned files (`<leader>mp`) |
| `marks` | marks |
| `all` | every kind of row |

Dismissals apply across workspaces, so they appear only under **@global**
in the **all** view. Run `:memory dismissed` or choose **Show dismissed**
in **Auto installer** under [Settings](settings.md) to review hidden
grammar, language server, formatter, extension, update and relaunch suggestions. This filter
selects **@global** temporarily. Press `Esc` to return to your previous
scope, or choose **@workspace** to leave the filter and see local rows.

Click **Restore** or press `x` on a row to show that suggestion again.
To restore every dismissed suggestion at once, run `:suggestions reset`.

The views show this workspace's memory (the focused tab's project) or the global one, every workspace's: `<C-a>` in the pane switches between them for the session, as does a click on **@workspace** or **@global** at the left of the pane's strip (the one on is filled), the head says which (`in ~/projects/foo` or `every workspace`), `:memory scope @global` sets one, and `:memory workspace` or `:memory global` opens the pane on one. `memory.scope` (`"workspace"`) is where it starts. `texts` are the same either way, since a yank is a yank anywhere, and `jumps` are always the tab's.

A workspace is the project a directory is in: the outermost folder holding a `.kawoosh`, else the repository's root (`.git`, `.jj`, `.hg`). On a [remote host or a WSL distro](remote.md) there is none unless you name its domain in `memory.hosts` — `memory.hosts = { "wsl" }` gives each project in your default distro its own pins, files and place in the workspaces picker (`<leader>ww`), as a local one has. Each folder above where you are is asked of the host once when you get there, so name a slow ssh host only if you can wait for it.

| keys in the pane | what |
|---|---|
| `<CR>`, `p`, a click | put the text in the pane you came from; open a file at its line; put a command on the command line |
| `y` | make the text the register, without putting it |
| `o` | go to where the row came from (a text's origin follows the edits since) |
| `x` | forget the row (a file's draft with it) |
| `m` | pin or unpin |
| `<C-a>` | this workspace's memory or every workspace's |
| `/` | filter the rows as you type; `<CR>` takes the row, `<Esc>` twice returns to the list with the filter kept, `<Esc>` in the list clears it |
| `j` `k` `gg` `G` `<C-d>` `<C-u>` | move |
| `q` | close; `<Esc>` hands the keys back to the editor pane |

From the command line: `:memory forget SUBJECT`, `:memory filter QUERY`, and `:memory clear` to forget everything (`:memory clear!` reverts the buffers holding drafts too). Pins: `<leader>ma` pins the buffer's file, `<A-1>`…`<A-9>` open a pin. `<leader>mf` lists the files attended, with their drafts.

How long the memory keeps things: `memory.keep_days` (90) for files and their histories, `memory.max_mb` (64) for the whole store, `memory.idle_secs` (60) for when time spent stops counting. `.` and macros are not part of the memory.

Unsaved drafts survive both limits, even for files you haven't reopened. If drafts alone exceed `memory.max_mb`, Kawoosh warns you and keeps them. Use `:memory files` to review them.

## Rehearse crash recovery

Run `:recovery` to open a read-only report beside your work. Each row
compares an open buffer with its stored draft. Without a draft the
comparison uses the last saved text in memory, or an empty scratch.
The report does not reread files from disk or force a draft write.

A `+` line is live text missing from the stored copy. A `-` line is
what would come back instead. A changed revision belongs to another
writer. Save your work separately in that case. Buffers sharing a name
are numbered separately. Private buffers show status only. A masked
comparison hides both sides. After a plugin has masked explicit ranges,
the report hides diffs for that buffer until it closes, because older
drafts may still contain a value that was deleted or unmasked.

From the report, `:recovery retry 2` retries just draft 2 and refreshes
the report. This leaves the file on disk alone. Run `:recovery` again
to refresh without retrying. The report limits detailed comparisons to
256 KiB of source text in total.

## Undo

Undo is a tree: an edit after an undo starts a branch, and the old branch is kept.

| keys | what |
|---|---|
| `u` | back one state |
| `<C-r>`, `U` | forward again, along the branch last taken |
| `g-` `g+` | the state made before / after this one in time, across branches |
| `<leader>u` | the undo pane (`:undo history`) |

The undo pane lists every state newest first, drawn as a graph, with the saved state named and the change each row made shown under the list. `<CR>` or a click puts that state back, whichever branch it is on. In the pane, `u` `<C-r>` `g-` `g+` step the buffer as they do in it, `q` closes, and `<Esc>` hands the keys back. The pane follows the editor pane that last had the keys.

A buffer's undo tree is kept across restarts, and so is unsaved text: `:q` keeps what is unsaved for next time, `:q!` discards it. If a draft cannot be stored, including buffers over 8 MiB, ordinary quit keeps the editor open. Write the file with `:w` or explicitly discard it. The `files` view of the memory pane lists every draft.

## Secrets

Some text must not be remembered. A *private* buffer has no history or draft on disk, no row in the memory, is not restored with a session, is never sent to a language server, and marks explicit clipboard copies as concealed (below).

These buffers are private:

- a file named by a mask rule's `files` (`.env`, `*.key`, `vault.yml`…, see below);
- a `:secret` scratch and a decrypted Ansible vault;
- a file opened through `$EDITOR` from the temp directory, while `secrets.private_temp` is on;
- any buffer after `:mask private on` (`:mask private` says whether it is; `off` undoes it).

**Copying a secret.** A plain `y` copies a secret to the system clipboard, as do {{mac:`⌘c`}}{{pc:`<C-S-c>`}} and `:yank clipboard`. Kawoosh marks the copy concealed and transient where supported. Other applications can still read the clipboard. The register's timer does not clear the system clipboard.

**Inside kawoosh.** Secret deletes and changes stay inside the editor. A yank or deletion from a private buffer stays out of disk memory and plugins. You can put the secret into any buffer. Text put into a private buffer becomes a secret too. The memory pane masks secret text and `[p` and `]p` skip it. After `secrets.forget_secs` seconds (120 by default) since the last yank or put, `p` reports that the secret is gone.

**Masks.** In any buffer a rule applies to, the secret part of each line is drawn as eight `•`, whatever its length. `zv` shows the mask under the caret for `secrets.reveal_secs` seconds (10), until the caret leaves it. Masks also apply to the picker's previews and search results.

The rules are `secrets.masks`, named tables you can add to or switch off:

```lua
secrets = {
  masks = {
    token = { files = { "*.token" }, pattern = [[^(.+)$]] },
    env = false, -- switch off a shipped rule
  },
}
```

A rule applies by `files` (globs on the name, or the whole path when the glob has a `/`), by `language`, or everywhere. `pattern` is a regex whose first group is masked; `from` and `to` mask every line between two matches; `quoted` is a regex that matches up to where a value starts, and the value is masked to its end — to the closing quote over lines when it opens with `"` (escapes counted), `'` or `` ` ``, else to the line's end. A rule can have several. Shipped rules: `env`, `vault`, `key`, `vault_pass`, `json` (`*.secret.json`, `*.secrets.json`, `secrets.json`: every value, the keys kept), `pem` (private keys, anywhere) and `secret`. `env` masks a value quoted over several lines on every line of it. `env`, `vault` and `secret` mask a key commented out (`# password: …`) as they mask it uncommented. A buffer larger than `secrets.scan_max_kb` is not scanned.

**`:secret NAME`** opens `*secret NAME*`, a private scratch of `key: value` lines with the values masked. It is never on disk and is gone when the window closes. `:secret` alone lists the open ones.

**Ansible vaults.** A file starting with `$ANSIBLE_VAULT;` opens decrypted in a private scratch, and `:w` encrypts it back. `ansible-vault` runs from the nearest directory with an `ansible.cfg`; the password file comes from there, `ANSIBLE_VAULT_PASSWORD_FILE`, or `secrets.vault_password_file`, and `secrets.vault_command` replaces the tool. `-` in the scratch lists the vault's directory. If it cannot decrypt, the file opens as it is and a notice offers *Retry*; `:!ansible-vault view %` runs it in a [terminal](terminal.md), where it can ask for the password.

Kawoosh clears the text of closed buffers and forgotten secrets from memory, but cannot promise that no copy remains anywhere (a string made along the way, swap).
