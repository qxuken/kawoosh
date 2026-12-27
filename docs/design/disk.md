# A buffer against its file

The files under the buffers: roadmap step 12 built the watch, the
reload and the questions (2026-09-22); this note holds what came
after. `editor/src/disk.rs`, `kawoosh/src/disk.rs`, `systems/src/watch.rs`.

## What there is

Every open file is on a watch of its own, a thread that stats the set
twice a second locally. The watch checks length and modification time.
On Unix it also checks device, inode and change time to catch replacements
and in-place rewrites with a restored modification time. A stamp that
moved over the same bytes (a `touch`, a checkout of what was there)
is taken as the new stamp and nothing is said. When the text differs,
a clean buffer takes the disk's text as one undo node and a corner
line says so. A modified buffer is asked once per change with a toast
that stays — *Reload*,
*Keep mine*, *Diff*. A deleted file is reported and the buffer keeps its
text. `:w` over a changed file asks, `:w!` writes over, `:file`
(`:checktime`) asks about every buffer now.

## Open, save and recovery

A buffer starts ready or waits for a read. A ready buffer without a
disk stamp can represent a new file. Opening and failed placeholders
cannot be saved, even with `:w!`. Progress, success and failure belong
to the requesting buffer generation, version and path. Both immediate
and worker opens check recovery after attaching the disk text. A file
that grew beyond the draft limit can still have an earlier row.

`Editor::plan_write` stages the source, destination and the version of
the destination the user has agreed to replace. A normal save shares the
saved piece tree. Its bytes remain available even as the user edits. A
mapping can reflect another writer's changes, and a repaired UTF-8 buffer
can display identical text for different inputs. In those cases the
reader freezes a BLAKE3 digest of the original bytes. Following a mapped
file verifies the old prefix and includes the tail in the next digest.

An ordinary save to the buffer's own domain path takes the saved tree
or digest at the command. Even for small files, a worker checks the
host's current stamp and any aliases of concurrent saves before publishing.
A changed stamp can still pass if the original bytes match. A missing
file can only be created exclusively. The conflict preview also runs
on a worker and is shown only for the same buffer version and baseline.

*Write over it* approves only the version shown in the diff. For both
local and remote files, the preview captures the stamp and a digest of
the raw bytes used to render it. Answering checks the buffer again and
the writer verifies that disk version at publication. A second edit on
either side requires a fresh decision. If save-time whitespace cleanup
changes the buffer after the first preview, the cleaned diff needs
approval before publication.

Save As moves a buffer's recovery history to the destination. If another
open buffer already owns that file, even in the background, both `:w PATH`
and `:w! PATH` refuse the write. The editor checks again after formatting.
While a worker writes, opening its destination would create a second
owner, so the open reports the save in progress. Once the write succeeds,
opening that path finds the saved buffer.

Launching with an explicit file can leave other drafts unopened. Save As
checks dirty file keys before formatting and again before writing. A link
in either path can lead to the same destination. For a new file, the
check strips matching missing components and compares the existing
parents, both locally and on a host. A matching draft blocks even a
forced save. The warning names the original path to open for recovery.
If a draft arrives after dispatch, the store preserves it under the
destination path when moving the source history. The disk holds the
completed write, and reopening the file recovers the draft with the
usual changed-on-disk warning.

Each history write assigns a fresh SQLite rowid. A buffer remembers the
key and rowid it read or wrote. If another instance replaces its draft,
the stale buffer can no longer claim or delete that draft using the key
alone. Updating a row's access time preserves its identity.

`:w!`, Save As over an existing file and *Keep mine* bind the decision
to a version of the destination. Above 16 MiB, the command asks for
a copy-on-write clone on Apple and Linux filesystems. The snapshot is
unlinked as soon as it is open. Where cloning is unavailable, an open
file pins the original identity. Windows denies writes while the handle
is open. Unix checks the pinned file's change time, identity, length
and modification time again after hashing. On a volume that reports
coarse change times, an undetectable in-place edit before the worker
reads the pinned file can become part of the accepted version. A host
may have only a seconds clock, so the command still reads its bytes at
the decision. This can block on a slow connection.

For explicit overwrites the worker compares a frozen local clone directly
with the displaced file in 1 MiB windows. A pinned file needs a digest
before the rename can change its change time. The worker caches this
digest and releases the read handle. An in-place save then opens its
writer and verifies the bytes again under the write lock. Keep mine computes a digest in a separate job
and applies it only to the same buffer, version, path and disk baseline.
Only the baseline advances. The saved undo state stays where it was.

### Publishing a staged save

Every save uses its own staging names. A missing target gets an
exclusive install. A new arrival, even a dangling link, wins.

Above 16 MiB, an ordinary local save whose stamp was unchanged at
planning checks the stamp and read access after staging. Explicit
overwrites check against the stamp at acceptance. In both cases the
writer compares all bytes once it holds the actual displaced entry.
An equal stamp alone never authorizes discarding the displaced file.
A same-stamp conflict can therefore be detected during exchange and
require rollback, even if the other writer finished before staging.

A stamp that already moved before an ordinary save can signal a known
conflict. The worker compares the full contents before exchange as
well. Smaller files, writes in place, mounted domains and remote
backends retain their pre-publication content checks. Text comparisons
use 1 MiB windows. BLAKE3 uses up to 4 MiB at a time.

On Apple and Linux filesystems with atomic exchange, a single operation
swaps the staged and destination names. The writer verifies the actual
displaced entry before discarding it. If that entry changed after the
preflight check, the writer captures the current entry and restores the
displaced one only if the current entry is still its own output. The
restore cannot overwrite a new arrival. Other readers can briefly see
the proposed output during a contested exchange. An interrupted save
can leave a recovery file in the private sibling directory.

Where exchange is unavailable, the writer moves the original into
staging, checks it there, then installs the new file exclusively.
SFTP uses v3 rename, the shell uses a hard link, and mounted domains
use the local implementation. The shell and built-in administrator
helper test hard-link support before moving the original. They check
that the exact destination names the installed file because a late
directory can make `ln` create a child instead. The destination can be absent between
these steps. A lost connection can leave the old file under the
reported recovery name. If another writer creates the destination
during verification, the writer preserves that entry and reports
where to find the previous one. Guarded saves require the backend
to implement this protocol. An unsupported backend refuses the save.

An explicit `:checktime` also compares contents. Idle polling only
samples metadata, so a host with a coarse clock may give no advance
warning. A save still checks the bytes even when all metadata agrees.

`Editor::commit_write` publishes the saved snapshot and any new path.
`Effect::Wrote` lets the shell settle the recovery row, disk watch and
language server together. Edits made during a background write stay
dirty. A failed write leaves the old identity and draft in place.

## Decisions

### 1. A file that grew is followed, not reloaded

Asked 2026-10-08: two Kafka consumers in `:!` panes wrote megabytes
into two log files that were open in buffers, and kawoosh lagged,
then froze for seconds on a tab switch; the consumers killed, it
recovered. Measured with `perf.rs`'s `tail_cost` (a 20 MB log, 64 KB
appended, ten times): the frame after each change was 183 ms, and
the process grew by 20 MB a change. Three things, each on its own
enough:

- the reload read the file into a fresh tree and `restore`d it. The
  journal's edit was the tail alone (`diff_trees` found the common
  prefix), but the undo node kept the old root, over its own 20 MB
  block, and a fresh block came with every reload — 1000 nodes deep.
  Two files, two changes a second: 80 MB a second kept, until the
  machine swapped. A hidden tab hid it, since nothing drew; coming
  back paged it all in;
- the question read the file whole too, a vector never the same size
  twice, so the allocator never reused one: the same 20 MB a change,
  kept;
- `conflicts_in` walked every line of the buffer at every version
  (vcs.md Decision 11), 150 ms for 150,000 lines, from the pane's
  draw — and 150 ms of a 20 MB file's first frame.

Now a file is read against the text through a 1 MB window
(`file_against`): the bytes up to the text's length compared piece
by piece, no tree built, and only what lies past them read. A file
that is the text and then more — a log written to — is **followed**:
the tail goes in as an append (`Buffer::replace` at the end), so the
text before it is the same pieces still, the layers over it stay, and
the undo node shares all of it. A file that differs within the text,
or shrank (a log rotated), is reloaded whole as before. A file that
is not UTF-8 falls back to the whole read, repaired, to compare. The
conflict scan is a byte search for `<<<<<<<` at a line start.

After: 2 ms the question, 2 ms the follow, 1.5 ms the frame; the
footprint flat; the open 25 ms where it was 186.

A 750 MiB log exceeded that budget. The 2026-12-01 capture had a
median 99 ms main-thread disk check on the slow frames, even with another
buffer focused. When either the file or its clean buffer exceeds 64 MiB,
the watcher now verifies the shared text snapshot and prepares any
replacement on a worker. At most one read runs per buffer. The frame
checks the path, buffer version and disk baseline before applying the edit.
A concurrent 1 GiB save can make even `stat` on a live log wait for
hundreds of milliseconds. For buffers over 64 MiB, automatic checks
and their retries obtain the stamp on a worker. When a prepared read
reaches the frame, a worker checks the current path against the held
file handle. The frame rechecks the buffer version and disk baseline on
each delivery. Watch notifications received in flight schedule another
check, including when the external writer stops before the next poll.
For local files, the worker samples the opened file's size and reads to
that offset. If the same file has grown further when the frame receives
the result, the buffer accepts the bytes through the sampled offset and
keeps that offset's stamp. The next check compares the prefix again and
picks up the rest. Rotation, shrinkage and same-size writes invalidate
a pending read. A domain file uses its stamp for validation. A local
edit goes through the usual conflict prompt. A visible log also reuses
the unchanged prefix already searched for merge markers.

### 2. A follow soon after the last is the log's

The corner line a reload earns, twice a second for two files, held
the corner for as long as the consumers ran. A follow within
`FOLLOW_QUIET` (10 s) of the buffer's last is logged and not shown
(`Show::Log`); the first, and the first after a quiet spell, says
`consumer.log: grew by 64.0 KB on disk, followed (u takes it back)`
in the corner. A whole reload says `reloaded, changed on disk` as it
did. (quiet-eviction's rule: housekeeping goes to the log and its
pane, not the corner.)

### 3. A sync the file system does not keep does not fail the save

Asked 2026-10-14: two files on a NAS (`/Volumes/appdata`,
`/Volumes/Media`, both `smbfs`) would not save — `Operation not
supported (os error 45)` — where vim wrote them. A regression of
2026-09-16 (b09e757): the save through a sibling renamed over came
with `sync_all()` on the sibling, before it a plain `std::fs::write`
that asked for no sync. On macOS the standard library's `sync_all`
(and `sync_data`) is `fcntl(F_FULLFSYNC)`, and smbfs refuses it:
measured read-only on both mounts, `F_FULLFSYNC` → `ENOTSUP` (45),
`fsync` → 0. vim's `vim_fsync` takes `F_FULLFSYNC` and falls back to
`fsync` when it fails.

A sync is a promise about bytes already written, not the write, so
it steps down as far as the file system goes (`kawoosh_doc::durable`):
`F_FULLFSYNC`, then `fsync`, then none, each step taken only when the
last answered *not supported* (`ENOTSUP`, `EOPNOTSUPP`, `EINVAL`,
`ENOSYS`). A sync that was tried and failed — `EIO`, a full disk, a
quota, which NFS may report only at the sync — still fails the save:
the bytes may not be there, and the rename over the file is not made.
Copying the file's mode onto the sibling is held to the same rule: a
mode the file system cannot hold does not stop the save. The bytes
pane's write in place (`kawoosh_systems::fs::write_runs`) syncs the
same way.

Nothing is said: what a save gets is what the mount gives every
program writing there, and the step down would be said again at every
`:w` (quiet-eviction's rule). *Beat:* the step down in the log — a
line a save on that mount would add each time, and nothing to do
about it.

### 4. A save the rename cannot make is written in place

Asked 2026-10-16: `/Volumes/appdata/prometheus/etc/prometheus.yml`
(the same `smbfs` NAS as Decision 3) would not save — `Permission
denied (os error 13)` — where neovim wrote it without a word. Measured
by its metadata alone (the file holds tokens): the file is
`-rwx------` this user's, `access(W_OK)` yes; its directory is
`drwx------` this user's too, yet `access(W_OK)` no — the share's ACL,
which the server answers for, lets the file be written and nothing be
made in the directory. The save's sibling (`.prometheus.yml.kawoosh~`)
is a new name there: refused. vim with `backupcopy=auto` copies the
file aside when it can and writes the file itself either way, so it
never needed one.

A save normally stages a complete file. It steps down to a write
through a pinned handle (`kawoosh_doc::durable::write_open`) when

- creating the staging directory is refused for permission (`EACCES`,
  `EPERM`) and the file is there — the NAS's case, and a directory a
  user may not write in holding a file they may;
- the rename would not keep the file as it was
  (`durable::kept_in_place`): one owned by someone else would become
  this user's, one with hard links would leave them the old text. vim's
  `backupcopy=auto` asks the same two. On Windows (std's link count is
  unstable) both are read through a handle: `nNumberOfLinks`, and an
  owner other than the token's default owner — what a file this
  process makes is owned by. An elevated process's is Administrators,
  so there the user's own files are written in place too; a share
  whose owners this machine does not know reads every file as
  another's. A file whose permissions may not be read is another's.

The writer opens the file before validation, takes a nonblocking lock
on Unix or denies other writers on Windows, and checks that the path
still names that handle before and after writing. It never reopens a
new arrival for writing. A Unix writer ignoring the advisory lock can
still race writes to the same inode. No protocol here can revoke a
file descriptor another process already holds.

In place is the file opened for writing as it stands (never made, so a
name that is not there stays the caller's error), the text written
over from its start, the file cut to what was written, and synced as
Decision 3 does — never empty between, and its mode, owner, links and
extended attributes untouched. What it gives up is the rename's
atomicity: a write that fails part way leaves the new bytes over the
start of the old. The buffer still has the text whole, and `:w` again
writes it; vim takes the same risk where it cannot back up. A buffer
read from the file's mapping (`Buffer::mapped`, a file past 64 MB
opened on the io thread) is never written in place: its text and its
undo states would read the bytes being written — that save fails with
the reason, and `:w PATH` writes elsewhere.

The bytes pane also checks the open handle's file identity against
live mappings in this process. The registry holds weak references so
it covers undo roots and worker snapshots after a buffer closes.
Registration and in-place patches share a lock. A patch of a mapped
file builds a piece tree sharing the mapped pages and publishes it as
a guarded replacement, checking the original stamp and digest. Where
replacement would split hard links or change the owner, the edit
stays in the pane as a draft.

*Beat:* a backup copy elsewhere first (vim's `backupdir`, `~/tmp`) —
the buffer is the copy that matters, and a second copy of a file of
tokens in the home is a leak of its own. *Beat:* in place always — the
rename's guarantee is worth keeping wherever it can be had.

### 5. A file the user may not write is offered as an administrator

When the file itself refuses the write too — `0400`, root's, a share's
ACL saying no — the save fails as permission and `:w` puts up a
confirm (`Effect::WriteRefused`): *Write as administrator* or *Cancel*.
Never done unasked: a password dialog that appears on a save is a
surprise, and an elevated write is a decision about that file, not a
setting. Answered, `:file admin PATH` runs `save.as_admin` on a
thread, the frame not waiting on the dialog:

- the program receives `{text}` (the staged text), `{file}` (the destination)
  and `{before}` (a verified copy of the accepted bytes in the private
  staging directory, absent for a new file). The built-in helpers run
  the comparison after the system dialog. macOS uses `osascript` and
  Linux uses `pkexec`. The shell gets paths as positional arguments.
  Windows has no default. An empty list switches the offer off.
- for an existing file, the built-in helper stages the output, moves
  the destination aside and compares the claimed bytes using `cmp`.
  Both publication and rollback use exclusive links. A custom helper
  controls its own publication. Commands omitting `{before}` only get
  the editor's validation before launch.
- the text goes through a file in a directory made `0700` under the
  temp directory, the file `0600`, removed when the program is done;
  the copy in memory is zeroed (a private buffer's text, secrets.md
  Decision 6). The file system may keep its blocks — the same promise
  as the file being written.
- the answer saves the buffer if it is still the version written, and
  takes the file's stamp either way, so the write is not asked about
  as a change on disk. A refusal — a cancelled dialog says `User
  canceled.` — is a warning with what the program said.

Not for a host's file (its domain has its own permissions, and an
administrator here is not one there), nor for a mapped buffer, nor
from `:wa`, which lists what it could not write as before.

*Beat:* vim's `:w !sudo tee %` — `sudo` wants a terminal to ask on,
and kawoosh's spawns have none (secrets.md, a session of their own);
`sudo -A` needs an askpass program the user would have to have.
*Beat:* the text on the program's stdin — `do shell script` gives its
command none of osascript's.

## Not built

- **Following the tail in the view**: a buffer followed keeps its
  scroll; a `tail -f` that keeps the end in sight when the caret is
  on the last line is a view's choice, not a buffer's, and is not
  made. `G` after a follow lands on the new end.
- **A modified buffer whose file keeps growing** is asked again at
  every change — one toast at a time, each replacing the last — as
  roadmap step 12 built it; a log a user edits while it is written to
  has not come up.
- **A Windows file's own ACL through a rename** (Decision 4): the
  renamed sibling has the entries its directory hands down, so entries
  given to the file itself, or carried from a directory it was moved
  out of, are lost, and so are its alternate data streams and its
  hidden and system attributes (the read-only one is kept, as the mode
  is). Copying them onto the sibling first (what `ReplaceFileW` does)
  has not come up.
