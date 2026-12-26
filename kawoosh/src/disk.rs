//! The files under the buffers (roadmap step 12). Every open buffer's
//! file is on a watch of its own — the settings files' `Watcher`, a
//! second one — and the window coming back to the front checks them all
//! again, since a watch can miss what a checkout does in a blink. When
//! a file moved and its text is not the buffer's saved text
//! (`Editor::disk_state`):
//!
//! - a clean buffer takes the disk's text as one journaled edit, `u`
//!   bringing its own back, and a corner line says so — a file that
//!   only grew is followed as an append, and one followed again within
//!   [`FOLLOW_QUIET`] of the last is said in the log alone, so a log
//!   written under its buffer does not hold the corner;
//! - a modified one is asked, once per change, with a toast that stays:
//!   *Reload* (the disk's text; `u` still has yours), *Keep mine* (the
//!   change acknowledged — `:w` then writes over it without asking),
//!   *Diff* (the buffer against the disk, as a `diff` buffer beside);
//! - a file deleted is said, and the buffer left as it is: `:w` writes
//!   it again.
//!
//! `:w` over a changed file asks the same question as a confirm; `:w!`
//! writes over it. `:file` checks every buffer now (vim's `:checktime`).
//!
//! A save refused for permission — neither the file nor anything beside
//! it may be written — is offered to be written as an administrator, a
//! confirm first (docs/design/disk.md Decision 5): `save.as_admin` runs
//! off the frame, the system asking for the password itself.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use kawoosh_doc::{BufferId, DiskBaseline, Stamp, Version};
use kawoosh_editor::disk::{COMPARE_MAX, Disk, DiskCheck, DiskText, Reloaded, WriteTarget};
use kawoosh_editor::masks::{STAND_IN, masked_lines};
use kawoosh_editor::{ArgKind, Args, Ctx, Spec};
use kawoosh_systems::watch::{Beat, Watcher};
use kawoosh_systems::{Alarm, WakeHandle};

use same_file::Handle;

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::confirm::Confirm;
use crate::notify::{Level, Note, Show};

/// A buffer followed again this soon after the last time is said in the
/// log, not the corner.
pub const FOLLOW_QUIET: Duration = Duration::from_secs(10);

/// The watch on the buffers' files and what has been said about them.
pub struct DiskWatch {
    watch: Watcher,
    /// When each buffer last followed its file's growth.
    followed: HashMap<BufferId, Instant>,
    /// The set last handed to the watch.
    watched: HashSet<PathBuf>,
    /// The toast asking about a modified buffer, while it is up.
    toasts: HashMap<BufferId, u64>,
    /// Only the current confirmation can authorize this overwrite.
    pub(crate) overwrite: Option<PendingOverwrite>,
    /// Unresolved changes and reload failures we have already reported.
    /// A successful reload instead updates the buffer's disk baseline.
    told: HashMap<BufferId, DiskNotice>,
    reading: HashSet<BufferId>,
    /// A writer changed the file during verification. Retry at watcher cadence.
    retry: HashMap<BufferId, (Instant, bool)>,
    retry_alarm: Alarm,
    read_tx: Sender<DiskEvent>,
    read_rx: Receiver<DiskEvent>,
    /// Writes as an administrator on their way, by buffer, and their
    /// answers.
    admin: HashSet<BufferId>,
    admin_tx: Sender<AdminWrote>,
    admin_rx: Receiver<AdminWrote>,
    wake: WakeHandle,
}

#[derive(Debug, PartialEq, Eq)]
enum DiskNotice {
    Change(Option<Stamp>),
    ReloadFailed(Stamp),
}

enum DiskEvent {
    Observed(DiskTarget, io::Result<Option<Stamp>>, bool),
    Compared(DiskTarget, Stamp, Disk),
    Read(DiskRead),
    Verified(DiskRead, Option<Stamp>),
}

/// Which in-memory version was current when a disk operation was queued.
struct DiskTarget {
    id: BufferId,
    path: PathBuf,
    version: Version,
    saved: DiskBaseline,
}

impl DiskTarget {
    fn new(id: BufferId, buf: &kawoosh_doc::Buffer, path: PathBuf) -> Self {
        Self {
            id,
            path,
            version: buf.version(),
            saved: buf.disk_baseline(),
        }
    }

    fn matches(&self, buf: &kawoosh_doc::Buffer) -> bool {
        buf.path.as_ref() == Some(&self.path)
            && buf.version() == self.version
            && buf.disk_baseline() == self.saved
    }
}

pub(crate) struct Comparison {
    id: BufferId,
    version: Version,
    path: PathBuf,
    canonical: Option<PathBuf>,
    owners: Vec<BufferId>,
    result: io::Result<String>,
}

struct DiskRead {
    target: DiskTarget,
    file: WatchedFile,
    result: Result<DiskText, String>,
}

/// The disk version covered by one result. Retain the local handle so a
/// replacement at the same path can never be mistaken for further growth.
struct WatchedFile {
    stamp: Stamp,
    local: Option<Handle>,
}

impl WatchedFile {
    fn read(
        &mut self,
        path: &Path,
        root: &text_buffer::Buffer,
        mapped_hash: Option<kawoosh_doc::DiskHash>,
    ) -> Result<DiskText, String> {
        if kawoosh_doc::fs::remote(path).is_some() {
            return DiskText::read(path, root, false, None);
        }
        self.read_local(path, root, mapped_hash)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))
    }

    fn read_local(
        &mut self,
        path: &Path,
        root: &text_buffer::Buffer,
        mapped_hash: Option<kawoosh_doc::DiskHash>,
    ) -> io::Result<DiskText> {
        let handle = Handle::from_file(File::open(path)?)?;
        self.stamp = Stamp::from_metadata(&handle.as_file().metadata()?)
            .ok_or_else(|| io::Error::other("not a regular file"))?;
        let result = DiskText::read_prefix(
            path,
            handle.as_file(),
            self.stamp.len,
            root,
            false,
            mapped_hash,
        );
        self.local = Some(handle);
        result
    }

    fn current_stamp(&self, path: &Path) -> Option<Stamp> {
        let Some(source) = &self.local else {
            return Stamp::of(path);
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata(path).ok()?;
            if (m.dev(), m.ino()) != (source.dev(), source.ino()) {
                return None;
            }
            Stamp::from_metadata(&m)
        }
        #[cfg(not(unix))]
        {
            let current = Handle::from_path(path).ok()?;
            if current != *source {
                return None;
            }
            Stamp::from_metadata(&current.as_file().metadata().ok()?)
        }
    }
}

pub(crate) struct ConflictPreview {
    target: DiskTarget,
    // A standalone diff opens beside the pane that requested it.
    pane: Option<crate::layout::PaneId>,
    result: io::Result<DiskDiff>,
}

struct DiskDiff {
    expected: Option<(Stamp, kawoosh_doc::DiskHash)>,
    disk: String,
    text: String,
    ops: Vec<Op>,
}

impl ConflictPreview {
    fn read(target: DiskTarget, pane: Option<crate::layout::PaneId>, text: String) -> Self {
        let result = Stamp::probe(&target.path).and_then(|stamp| {
            let bytes = match stamp {
                Some(_) => kawoosh_systems::fs::read_bytes(&target.path)?,
                None => Vec::new(),
            };
            let expected = stamp.map(|s| (s, kawoosh_doc::disk_hash(&bytes)));
            let disk = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            let ops = diff_ops(&disk, &text);
            Ok(DiskDiff {
                expected,
                disk,
                text,
                ops,
            })
        });
        Self {
            target,
            pane,
            result,
        }
    }
}

pub(crate) struct PendingOverwrite {
    target: DiskTarget,
    write: WriteTarget,
}

pub(crate) struct Accepted {
    target: DiskTarget,
    result: io::Result<DiskBaseline>,
}

/// Administrator writes use the same snapshot and commit as file I/O.
struct AdminWrote {
    target: kawoosh_editor::disk::WriteTarget,
    text: text_buffer::Buffer,
    result: Result<Option<Stamp>, String>,
}

impl DiskWatch {
    pub fn new(wake: WakeHandle, beat: Beat) -> Self {
        let (admin_tx, admin_rx) = channel();
        let (read_tx, read_rx) = channel();
        Self {
            watch: Watcher::spawn(wake.clone(), beat),
            followed: HashMap::new(),
            watched: HashSet::new(),
            toasts: HashMap::new(),
            overwrite: None,
            told: HashMap::new(),
            reading: HashSet::new(),
            retry: HashMap::new(),
            retry_alarm: Alarm::soonest(wake.clone()),
            read_tx,
            read_rx,
            admin: HashSet::new(),
            admin_tx,
            admin_rx,
            wake,
        }
    }

    fn run(
        &mut self,
        id: BufferId,
        job: impl FnOnce() -> DiskEvent + Send + 'static,
    ) -> io::Result<()> {
        let tx = self.read_tx.clone();
        let wake = self.wake.clone();
        std::thread::Builder::new()
            .name("disk reload".into())
            .spawn(move || {
                if tx.send(job()).is_ok() {
                    wake.wake();
                }
            })?;
        self.reading.insert(id);
        Ok(())
    }

    fn retry_later(&mut self, id: BufferId, explicit: bool) {
        let at = Instant::now() + kawoosh_systems::watch::INTERVAL;
        self.retry
            .entry(id)
            .and_modify(|(_, force)| *force |= explicit)
            .or_insert((at, explicit));
        self.retry_alarm.set(at);
    }
}

impl Kawoosh {
    /// Once a frame: the watch's set kept to the open files and what it
    /// saw acted on — and, `back`, everything checked, for the window
    /// has come back to the front (its `focused` event).
    pub(crate) fn sync_disk(&mut self, back: bool) {
        self.admin_answered();
        self.finish_disk_reads();
        // The files the buffers stand on; handed to the watch only when
        // the set moved, which a frame checks without allocating.
        let files = || {
            self.ed
                .buffers
                .values()
                .filter(|b| b.ensure_loaded().is_ok() && b.hook.is_none())
                .filter_map(|b| b.path.as_ref())
        };
        let moved = files().any(|p| !self.disk.watched.contains(p))
            || files().collect::<HashSet<_>>().len() != self.disk.watched.len();
        if moved {
            let set: HashSet<PathBuf> = files().cloned().collect();
            self.disk.watch.watch(set.iter().cloned().collect());
            self.disk.watched = set;
        }
        let changed: HashSet<PathBuf> = self.disk.watch.drain().into_iter().collect();
        if !back && changed.is_empty() {
            return;
        }
        // A file gone may have gone with its directory: a tab's, moved,
        // takes the buffers under it along before any is said deleted.
        self.check_dirs(&[]);
        let ids: Vec<BufferId> = self
            .ed
            .buffers
            .iter()
            .filter(|(_, b)| back || b.path.as_ref().is_some_and(|p| changed.contains(p)))
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            self.check_disk(id, false);
        }
    }

    /// Buffer `id` against its file, and what follows: nothing, a
    /// reload, a question, a word that it is gone. True when something
    /// was said or done.
    fn check_disk(&mut self, id: BufferId, explicit: bool) -> bool {
        let explicit = self.disk.retry.remove(&id).is_some_and(|(_, force)| force) || explicit;
        let Some(buf) = self.ed.buffers.get(id) else {
            return false;
        };
        let Some(path) = buf.path.clone() else {
            return false;
        };
        if buf.ensure_loaded().is_err() || buf.hook.is_some() {
            return false;
        }
        if self.ed.writing.contains_key(&id) {
            if explicit {
                self.disk.retry_later(id, true);
            }
            return true;
        }
        if self.disk.reading.contains(&id) {
            // Coalesce notifications received after a worker sampled the file.
            self.disk.retry_later(id, explicit);
            return true;
        }
        // Even a stat of a large log can block the frame during a write.
        if buf.len() as u64 > COMPARE_MAX {
            let target = DiskTarget::new(id, buf, path);
            let job = self.disk.run(id, move || {
                let stamp = Stamp::probe(&target.path);
                DiskEvent::Observed(target, stamp, explicit)
            });
            if let Err(e) = job {
                self.notify(Level::Warn, format!("cannot start disk check: {e}"));
            }
            return true;
        }
        let now = Stamp::probe(&path);
        self.check_disk_at(id, path, now, explicit)
    }

    fn check_disk_at(
        &mut self,
        id: BufferId,
        path: PathBuf,
        now: io::Result<Option<Stamp>>,
        explicit: bool,
    ) -> bool {
        let buf = &self.ed.buffers[id];
        let now = match now {
            Ok(now) => now,
            Err(e) => return self.report_disk_state(id, path, None, Disk::Unavailable(e.kind())),
        };
        // Matching metadata alone cannot retire a proven conflict.
        let told = self.disk.told.get(&id);
        if !explicit && now == buf.disk_stamp() && told.is_none() {
            return false;
        }
        // Do not repeat a failed read on each focus event. An explicit
        // check retries even if the file system's stamp did not advance.
        if !explicit
            && !buf.modified
            && let Some(stamp) = now
            && told == Some(&DiskNotice::ReloadFailed(stamp))
        {
            return false;
        }
        if let Some(stamp) = now
            && (stamp.len > COMPARE_MAX || buf.len() as u64 > COMPARE_MAX)
        {
            if !explicit && buf.modified && told == Some(&DiskNotice::Change(now)) {
                return false;
            }
            let target = DiskTarget::new(id, buf, path);
            if buf.modified {
                let check = DiskCheck::new(buf);
                if let Err(e) = self.disk.run(id, move || {
                    let state = check.compare(&target.path, now);
                    DiskEvent::Compared(target, stamp, state)
                }) {
                    self.notify(Level::Warn, format!("cannot start disk comparison: {e}"));
                }
                return true;
            }
            // Raw bytes can differ from the displayed, repaired UTF-8.
            let repaired = (buf.disk_hash().is_some() && !buf.mapped).then(|| DiskCheck::new(buf));
            let root = buf.text_root();
            let mapped_hash = buf.mapped_hash();
            if let Err(e) = self.disk.run(id, move || {
                if let Some(check) = repaired {
                    let state = check.compare(&target.path, now);
                    if state != Disk::Changed {
                        return DiskEvent::Compared(target, stamp, state);
                    }
                }
                let mut file = WatchedFile { stamp, local: None };
                let result = file.read(&target.path, &root, mapped_hash);
                DiskEvent::Read(DiskRead {
                    target,
                    file,
                    result,
                })
            }) {
                self.notify(Level::Warn, format!("cannot start disk reload: {e}"));
            }
            return true;
        }
        let state = self.ed.disk_state_at(id, now);
        self.report_disk_state(id, path, now, state)
    }

    fn report_disk_state(
        &mut self,
        id: BufferId,
        path: PathBuf,
        now: Option<Stamp>,
        state: Disk,
    ) -> bool {
        match state {
            Disk::Unavailable(kind) => {
                let message = format!("cannot check {}: {kind}", path.display());
                self.ed.message = message.clone();
                self.notify(Level::Warn, message);
            }
            Disk::Same => {
                self.disk_settled(id);
                return false;
            }
            // An undo can leave a clean buffer under the same warning.
            // Only suppress duplicate warnings, never a reload.
            Disk::Changed if !self.ed.buffers[id].modified => {
                let result = self.ed.reload_from_disk(id);
                self.report_reload(id, now, result);
            }
            _ if self.disk.told.get(&id) == Some(&DiskNotice::Change(now)) => {}
            Disk::Gone => {
                self.disk.told.insert(id, DiskNotice::Change(now));
                let name = &self.ed.buffers[id].name;
                self.notify(
                    Level::Warn,
                    format!(
                        "{name}: deleted on disk; the buffer keeps its text, :w writes it again"
                    ),
                );
            }
            Disk::Changed => {
                self.disk.told.insert(id, DiskNotice::Change(now));
                self.ask_disk(id, &path);
            }
        }
        true
    }

    fn finish_disk_reads(&mut self) {
        if !self.disk.retry.is_empty()
            && self
                .disk
                .retry_alarm
                .due()
                .is_none_or(|at| at <= Instant::now())
        {
            let now = Instant::now();
            for (id, (at, explicit)) in std::mem::take(&mut self.disk.retry) {
                if at <= now {
                    self.check_disk(id, explicit);
                } else {
                    self.disk.retry.insert(id, (at, explicit));
                    self.disk.retry_alarm.set(at);
                }
            }
        }
        while let Ok(event) = self.disk.read_rx.try_recv() {
            let target = match &event {
                DiskEvent::Observed(target, _, _) | DiskEvent::Compared(target, _, _) => target,
                DiskEvent::Read(read) | DiskEvent::Verified(read, _) => &read.target,
            };
            let id = target.id;
            self.disk.reading.remove(&id);
            let Some(buf) = self.ed.buffers.get(id) else {
                continue;
            };
            if self.ed.writing.contains_key(&id) || !target.matches(buf) {
                self.disk.retry_later(id, true);
                continue;
            }
            let (read, current) = match event {
                DiskEvent::Compared(target, stamp, state) => {
                    if state == Disk::Same {
                        self.ed.buffers[id].set_disk_stamp(Some(stamp));
                    }
                    self.report_disk_state(id, target.path, Some(stamp), state);
                    continue;
                }
                DiskEvent::Observed(target, now, explicit) => {
                    self.check_disk_at(id, target.path, now, explicit);
                    continue;
                }
                DiskEvent::Read(read) => {
                    // The result may have waited in the queue while the file rotated.
                    // Validate the held handle against the name after delivery. Even a
                    // metadata lookup can wait for other writes on the same volume.
                    if let Err(e) = self.disk.run(id, move || {
                        let current = read.file.current_stamp(&read.target.path);
                        DiskEvent::Verified(read, current)
                    }) {
                        self.notify(Level::Warn, format!("cannot verify disk reload: {e}"));
                    }
                    continue;
                }
                DiskEvent::Verified(read, current) => (read, current),
            };
            if buf.modified || buf.ensure_loaded().is_err() || buf.hook.is_some() {
                self.disk.retry_later(id, true);
                continue;
            }
            if current != Some(read.file.stamp) {
                // A watch event may have been drained while the worker ran.
                // Recheck even if the writer stops before the next poll.
                self.disk.retry_later(id, true);
                // Publish only the length read from this same open file.
                // Its newer suffix and any intervening rewrite will be
                // compared on the next pass. Keep the earlier saved stamp.
                let grew = read.file.local.is_some()
                    && read.result.is_ok()
                    && current.is_some_and(|s| s.len > read.file.stamp.len);
                if !grew {
                    continue;
                }
            }
            if let Ok(DiskText::Same(hash)) = read.result {
                self.ed.buffers[id].set_disk_baseline(DiskBaseline {
                    stamp: Some(read.file.stamp),
                    hash,
                });
                self.disk_settled(id);
                continue;
            }
            let result = read
                .result
                .map(|text| self.ed.apply_disk_text(id, Some(read.file.stamp), text));
            self.report_reload(id, Some(read.file.stamp), result);
        }
    }

    fn report_reload(
        &mut self,
        id: BufferId,
        stamp: Option<Stamp>,
        result: Result<Reloaded, String>,
    ) {
        self.disk_settled(id);
        if result.is_err()
            && let Some(stamp) = stamp
        {
            self.disk.told.insert(id, DiskNotice::ReloadFailed(stamp));
        }
        let name = &self.ed.buffers[id].name;
        match result {
            Ok(r) => {
                let now = Instant::now();
                let again = r.appended.is_some()
                    && self
                        .disk
                        .followed
                        .insert(id, now)
                        .is_some_and(|last| now.duration_since(last) < FOLLOW_QUIET);
                let text = match r.appended {
                    Some(n) => format!(
                        "{name}: grew by {} on disk, followed (u takes it back)",
                        crate::perf::bytes(n as u64)
                    ),
                    None => {
                        format!("{name}: reloaded, changed on disk (u brings yours back)")
                    }
                };
                let mut note = Note::new(Level::Info, text).source("file");
                if again {
                    note = note.show(Show::Log);
                }
                self.notify_with(note);
            }
            Err(e) => {
                self.notify(Level::Warn, format!("{name}: {e}"));
            }
        };
    }

    /// The toast that asks about a modified buffer whose file changed.
    fn ask_disk(&mut self, id: BufferId, path: &Path) {
        if let Some(old) = self.disk.toasts.remove(&id) {
            self.notes.dismiss(old);
        }
        let name = self.ed.buffers[id].name.clone();
        let p = path.display();
        let toast = self.notify_with(
            Note::new(
                Level::Warn,
                format!("{name}: changed on disk while it has unsaved changes"),
            )
            .source("file")
            .action("Reload", format!("file reload {p}"))
            .action("Keep mine", format!("file keep {p}"))
            .action("Diff", format!("file diff {p}")),
        );
        self.disk.toasts.insert(id, toast);
    }

    /// Buffer `id` and its file agree again — written, reloaded, or the
    /// change acknowledged: the question goes.
    pub(crate) fn disk_settled(&mut self, id: BufferId) {
        self.disk.told.remove(&id);
        if let Some(t) = self.disk.toasts.remove(&id) {
            self.notes.dismiss(t);
        }
    }

    /// `:w` refused over a changed file (`Effect::DiskConflict`): the
    /// question as a confirm, the diff in it.
    pub(crate) fn confirm_disk_write(&mut self, id: BufferId) {
        self.preview_disk(id, None);
    }

    fn preview_disk(&mut self, id: BufferId, pane: Option<crate::layout::PaneId>) {
        let Some(path) = self.ed.buffers.get(id).and_then(|b| b.path.clone()) else {
            return;
        };
        let buf = &self.ed.buffers[id];
        let target = DiskTarget::new(id, buf, path);
        let text = buf.snapshot();
        if kawoosh_doc::paths::domain_of(&target.path).is_some() {
            // Preparing the confirmation must not put the same host read
            // back on the frame after the worker refused a save.
            if self.io.try_run("save conflict", move || {
                kawoosh_systems::io::IoMsg::App(Box::new(ConflictPreview::read(
                    target,
                    pane,
                    text.text(),
                )))
            }) {
                self.pending_jobs += 1;
            }
            return;
        }
        self.confirm_conflict(ConflictPreview::read(target, pane, text.text()));
    }

    pub(crate) fn confirm_conflict(&mut self, preview: ConflictPreview) {
        let target = preview.target;
        let Some(buf) = self.ed.buffers.get(target.id).filter(|b| target.matches(b)) else {
            return;
        };
        if let Some(pane) = preview.pane {
            if self.layout.focused() != pane {
                return;
            }
        } else if self.ed.writing.contains_key(&target.id) {
            return;
        }
        let name = buf.name.clone();
        let path = &target.path;
        let DiskDiff {
            expected,
            disk,
            text,
            ops,
        } = match preview.result {
            Ok(result) => result,
            Err(e) => {
                self.ed.message = format!("cannot preview {}: {e}", path.display());
                return;
            }
        };
        let before = self.shown_lines_of(target.id, &disk);
        let after = self.shown_buffer_lines(target.id, &text);
        let hunks = render_hunks(&ops, &before, &after, 3);
        if preview.pane.is_some() {
            // Use the same read for the toast. Rechecking a remote file here
            // would put a second host round trip on the frame.
            let changed = expected.is_some_and(|(_, hash)| match target.saved.hash {
                Some(saved) => saved != hash,
                None => {
                    target.saved.stamp.is_none()
                        || !self.ed.buffers[target.id]
                            .saved_text()
                            .eq_bytes(disk.as_bytes())
                }
            });
            self.show_disk_diff(target.id, &hunks, changed);
            return;
        }
        let write = WriteTarget::reviewed(target.id, path, expected);
        let lines = hunks.lines().map(str::to_owned).collect();
        let p = path.display();
        self.confirm_with(Confirm {
            title: format!("{name} changed on disk since it was read. Write over it?"),
            lines,
            actions: vec![
                ("Write over it".into(), String::new()),
                ("Load the disk".into(), format!("file reload {p}")),
                ("Diff".into(), format!("file diff {p}")),
                ("Cancel".into(), String::new()),
            ],
            chosen: 0,
        });
        self.disk.overwrite = Some(PendingOverwrite { target, write });
    }

    pub(crate) fn write_reviewed(&mut self, pending: PendingOverwrite) {
        let PendingOverwrite { target, write } = pending;
        let Some(buf) = self.ed.buffers.get(target.id) else {
            return;
        };
        if !target.matches(buf) {
            if buf.path.as_ref() == Some(&target.path) && buf.modified {
                self.confirm_disk_write(target.id);
            } else {
                self.ed.message = "overwrite cancelled: buffer changed".into();
            }
            return;
        }
        // A conflict detected while planning the save can precede the
        // usual whitespace cleanup. Confirm the changed bytes too.
        if self.ed.tidy(target.id) {
            self.confirm_disk_write(target.id);
            return;
        }
        self.format_then_write(write.into(), kawoosh_editor::AfterWrite::Nothing, false);
    }

    fn shown_buffer_lines(&mut self, id: BufferId, text: &str) -> Vec<String> {
        masked_lines(text, &self.masks_of(id))
            .into_iter()
            .map(|(line, _)| line)
            .collect()
    }

    fn compare_file(&mut self, ctx: &Ctx) {
        let arg = ctx.args.join(" ");
        if arg.is_empty() {
            self.ed.message = "usage: file compare PATH".into();
            return;
        }
        let Some(view) = self.focused_view() else {
            return;
        };
        let id = self.ed.views[view].buffer;
        let version = self.ed.buffers[id].version();
        let path = self.resolve(Path::new(&arg));
        let open: Vec<_> = self
            .ed
            .buffers
            .iter()
            .filter_map(|(id, b)| Some((id, b.path.clone()?)))
            .collect();
        if self.io.try_run("compare file", move || {
            // A different spelling must not drop a buffer's plugin masks.
            // Resolve host links here, off the frame.
            let canonical = kawoosh_systems::fs::canonicalize(&path).ok();
            let owners = open
                .into_iter()
                .filter_map(|(id, p)| {
                    kawoosh_editor::disk::same_destination(&p, &path).then_some(id)
                })
                .collect();
            let result = kawoosh_systems::fs::read(&path);
            kawoosh_systems::io::IoMsg::App(Box::new(Comparison {
                id,
                version,
                path,
                canonical,
                owners,
                result,
            }))
        }) {
            self.pending_jobs += 1;
        } else {
            self.ed.message = "no thread for file comparison".into();
        }
    }

    pub(crate) fn compared_file(&mut self, comparison: Comparison) {
        let Comparison {
            id,
            version,
            path,
            canonical,
            owners,
            result,
        } = comparison;
        // A slow read must never steal focus from another buffer.
        if self.focused_view().map(|v| self.ed.views[v].buffer) != Some(id) {
            return;
        }
        let buf = &self.ed.buffers[id];
        if buf.version() != version {
            self.ed.message = "buffer changed during comparison, run file compare again".into();
            return;
        }
        let disk = match result {
            Ok(text) => text,
            Err(err) => {
                self.ed.message = format!("cannot compare {}: {err}", path.display());
                return;
            }
        };
        let left = buf
            .path
            .as_deref()
            .map_or_else(|| buf.name.clone(), |p| p.display().to_string());
        let right = path.display();
        let text = buf.text();
        let ops = diff_ops(&text, &disk);
        let source = self.shown_buffer_lines(id, &text);
        let mut masks = Vec::new();
        for name in std::iter::once(&path).chain(canonical.as_ref().filter(|p| **p != path)) {
            let language = self.language_of(name, disk.lines().next().unwrap_or_default());
            masks.extend(
                self.secrets
                    .rules
                    .scan_for(Some(name), "", &language, &[], &disk),
            );
        }
        for owner in owners {
            if !self.ed.buffers.contains_key(owner) {
                self.ed.message = "comparison file closed, run file compare again".into();
                return;
            }
            masks.extend(self.snapshot_masks(owner, &disk));
        }
        let masks = kawoosh_editor::masks::Rules::merge_masks(masks);
        let target: Vec<_> = masked_lines(&disk, &masks)
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        let hunks = render_hunks(&ops, &source, &target, 3);
        if hunks.is_empty() {
            self.ed.message = format!("{left} and {right} have the same visible lines");
            return;
        }
        let title = self.diff_title(&format!("{left} ↔ {right}"));
        let text = format!("--- {left} (buffer)\n+++ {right} (disk)\n{hunks}");
        self.show_in_pane_as(
            &title,
            &text,
            Some("diff"),
            true,
            crate::layout::Place::Column,
        );
    }

    /// Scratch names also participate in file globs. Keep a title like
    /// "*diff prod.env*" from treating the already masked hunks as dotenv.
    fn diff_title(&mut self, name: &str) -> String {
        let title = format!("*diff {name}*");
        if self.private_by_rules(None, &title) {
            format!("*diff [{name}]*")
        } else {
            title
        }
    }

    /// `file diff PATH`: the diff in a `*diff NAME*` buffer beside, and
    /// the question put again, since looking is not answering.
    fn show_disk_diff(&mut self, id: BufferId, hunks: &str, changed: bool) {
        let name = self.ed.buffers[id].name.clone();
        let Some(path) = self.ed.buffers[id].path.clone() else {
            return;
        };
        if hunks.is_empty() {
            self.ed.message = format!("{name}: the buffer and the disk agree");
            return;
        }
        let p = path.display();
        let text = format!("--- {p} (disk)\n+++ {p} (buffer)\n{hunks}");
        let title = self.diff_title(&name);
        self.show_in_pane_as(
            &title,
            &text,
            Some("diff"),
            true,
            crate::layout::Place::Column,
        );
        if self.ed.buffers[id].modified && !self.disk.toasts.contains_key(&id) && changed {
            self.ask_disk(id, &path);
        }
    }

    /// `:w` refused for permission (`Effect::WriteRefused`): writing it
    /// as an administrator offered, never done unasked — when
    /// `save.as_admin` names a program.
    pub(crate) fn offer_admin_write(&mut self, id: BufferId) {
        let Some(path) = self.ed.buffers.get(id).and_then(|b| b.path.clone()) else {
            return;
        };
        if self.admin_command().is_empty() || self.disk.admin.contains(&id) {
            return;
        }
        let name = self.ed.buffers[id].name.clone();
        let p = path.display();
        self.confirm_with(Confirm {
            title: format!("Write {name} as an administrator?"),
            lines: vec![
                p.to_string(),
                "You may not write it, nor make a file beside it. The system asks".into(),
                "for an administrator's password, and the text is written over".into(),
                "the file where it stands, its owner and mode kept.".into(),
            ],
            actions: vec![
                ("Write as administrator".into(), format!("file admin {p}")),
                ("Cancel".into(), String::new()),
            ],
            chosen: 0,
        });
    }

    /// `save.as_admin` as a list of words; empty when it names nothing.
    fn admin_command(&self) -> Vec<String> {
        match self.ed.settings.get("save.as_admin") {
            Some(kawoosh_editor::Setting::List(l)) => l
                .iter()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `file admin PATH`: the buffer written over its file by
    /// `save.as_admin`, on a thread — the program waits on a password
    /// dialog. The text goes through a file of its own in a directory
    /// only this user reads, removed when the program is done; the
    /// buffer is saved by the answer if it is still what was written.
    fn admin_write(&mut self, id: BufferId) {
        let argv = self.admin_command();
        let Some(b) = self.ed.buffers.get(id) else {
            return;
        };
        let Some(path) = b.path.clone() else {
            return;
        };
        if let Err(why) = b.ensure_loaded() {
            self.ed.message = why.into();
            return;
        }
        if argv.is_empty() {
            self.ed.message = "save.as_admin names no program".into();
            return;
        }
        if b.mapped {
            self.ed.message = format!(
                "{}: read from the file's mapping, so it cannot be written in place",
                b.name
            );
            return;
        }
        if let Err(e) = self.ed.check_write_available(id, &path) {
            self.ed.message = format!("write failed: {e}");
            return;
        }
        let mut text = Vec::with_capacity(b.len());
        if let Err(e) = b.write_to(&mut text) {
            self.ed.message = format!("write as administrator failed: {e}");
            return;
        }
        let snapshot = b.text_root();
        let target = match self.ed.plan_write(id, path.clone(), false) {
            Ok(target) => target,
            Err(e) => {
                if kawoosh_editor::disk::is_conflict(&e) {
                    self.confirm_disk_write(id);
                } else {
                    self.ed.message = format!("write as administrator failed: {e}");
                }
                return;
            }
        };
        self.ed.writing.insert(id, path.clone());
        self.disk.admin.insert(id);
        self.ed.message = format!("writing \"{}\" as an administrator…", path.display());
        let (tx, wake) = (self.disk.admin_tx.clone(), self.disk.wake.clone());
        let spawned = std::thread::Builder::new()
            .name("admin write".into())
            .spawn(move || {
                let result = write_as_admin(&argv, &target, &mut text).map(|()| Stamp::of(&path));
                let _ = tx.send(AdminWrote {
                    target,
                    text: snapshot,
                    result,
                });
                wake.wake();
            });
        if spawned.is_err() {
            self.disk.admin.remove(&id);
            self.ed.writing.remove(&id);
            self.ed.message = "write as administrator failed: no thread".into();
        }
    }

    fn admin_answered(&mut self) {
        while let Ok(w) = self.disk.admin_rx.try_recv() {
            let id = w.target.buffer;
            self.disk.admin.remove(&id);
            self.ed.writing.remove(&id);
            let p = w.target.path.display();
            match w.result {
                Ok(stamp) => {
                    let result = self.ed.commit_write(&w.target, w.text, stamp);
                    if self.ed.report_write(&w.target, result) {
                        self.ed.message = format!("\"{p}\" written as an administrator");
                    }
                    self.drain_effects();
                }
                Err(e) => {
                    self.notify(
                        Level::Warn,
                        format!("{p}: not written as an administrator: {e}"),
                    );
                }
            }
        }
    }

    // Explicit file write and Keep mine share the same acceptance point
    // as :w!, including the background threshold and the busy guard.
    fn accept_disk(&mut self, id: BufferId, keep: bool) -> io::Result<()> {
        let buf = &self.ed.buffers[id];
        let path = buf
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file name"))?;
        self.ed.check_write_available(id, &path)?;
        let target = DiskTarget::new(id, buf, path.clone());
        let write = self.ed.plan_write(id, path.clone(), true)?;
        if !keep {
            self.format_then_write(write.into(), kawoosh_editor::AfterWrite::Nothing, false);
        } else if self.ed.background_write(&write) {
            if !self.io.try_run("keep mine", move || {
                let result = write.accepted_baseline();
                kawoosh_systems::io::IoMsg::App(Box::new(Accepted { target, result }))
            }) {
                return Err(io::Error::other("no thread for disk comparison"));
            }
            self.pending_jobs += 1;
            self.ed.writing.insert(id, path);
            self.ed.message = "checking the disk version…".into();
        } else {
            self.accepted_disk(Accepted {
                target,
                result: write.accepted_baseline(),
            });
        }
        Ok(())
    }

    pub(crate) fn accepted_disk(&mut self, answer: Accepted) {
        let id = answer.target.id;
        self.ed.writing.remove(&id);
        let Some(buf) = self
            .ed
            .buffers
            .get_mut(id)
            .filter(|b| answer.target.matches(b))
        else {
            self.ed.message = "disk acceptance cancelled: buffer changed".into();
            return;
        };
        match answer.result {
            Ok(baseline) => {
                buf.set_disk_baseline(baseline);
                self.ed.message =
                    format!("{}: keeping yours; :w writes it over the disk", buf.name);
                self.disk_settled(id);
            }
            Err(e) => self.ed.message = format!("cannot accept disk contents: {e}"),
        }
    }

    /// `:file`: every buffer against its file now.
    fn check_all_disk(&mut self) {
        let ids: Vec<BufferId> = self.ed.buffers.keys().collect();
        let mut said = 0;
        for id in ids {
            if self.check_disk(id, true) {
                said += 1;
            }
        }
        if said == 0 {
            self.ed.message = "every file is as its buffer read it".into();
        }
    }

    /// The buffer a `file` subcommand names: its file, or the focused
    /// one's.
    fn disk_buffer(&mut self, ctx: &Ctx) -> Option<BufferId> {
        let arg = ctx.args.join(" ");
        let id = if arg.is_empty() {
            self.focused_view().map(|v| self.ed.views[v].buffer)
        } else {
            self.ed.buffer_at(&self.resolve(Path::new(&arg)))
        };
        if id.is_none() {
            self.ed.message = format!("no buffer on {arg}");
        }
        id
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    let path = || Args::new(&[ArgKind::Path]);
    vec![
        cmd(
            Spec::new("file")
                .alias(&["checktime"])
                .doc("check every buffer against its file now: a clean one reloads, a modified one asks"),
            |k, _| k.check_all_disk(),
        ),
        cmd(
            Spec::new("file reload")
                .args(path())
                .doc("load PATH's text from disk into its buffer, as one undoable change"),
            |k, ctx| {
                let Some(id) = k.disk_buffer(ctx) else { return };
                k.ed.message = match k.ed.reload_from_disk(id) {
                    Ok(r) => {
                        k.disk_settled(id);
                        r.message
                    }
                    Err(m) => m,
                };
            },
        ),
        cmd(
            Spec::new("file keep")
                .args(path())
                .doc("keep the buffer's text over PATH's change on disk; :w then writes it without asking"),
            |k, ctx| {
                let Some(id) = k.disk_buffer(ctx) else { return };
                if let Err(e) = k.accept_disk(id, true) {
                    k.ed.message = format!("cannot accept disk contents: {e}");
                }
            },
        ),
        cmd(
            Spec::new("file write")
                .args(path())
                .doc("write the buffer over PATH, changed on disk or not"),
            |k, ctx| {
                let Some(id) = k.disk_buffer(ctx) else { return };
                if let Err(e) = k.accept_disk(id, false) {
                    k.ed.message = format!("write failed: {e}");
                }
            },
        ),
        cmd(
            Spec::new("file admin")
                .args(path())
                .doc("write the buffer over PATH as an administrator, the system asking for the password (save.as_admin)"),
            |k, ctx| {
                let Some(id) = k.disk_buffer(ctx) else { return };
                k.admin_write(id);
            },
        ),
        cmd(
            Spec::new("file compare")
                .args(path())
                .doc("compare the current buffer, including unsaved edits, with another file PATH on disk"),
            Kawoosh::compare_file,
        ),
        cmd(
            Spec::new("file diff")
                .args(path())
                .doc("compare the current buffer with its own file on disk, or give PATH to select another open buffer for the same check"),
            |k, ctx| {
                let Some(id) = k.disk_buffer(ctx) else { return };
                k.preview_disk(id, Some(k.layout.focused()));
            },
        ),
    ]
}

// ------------------------------------------- written as an administrator

/// Runs `argv` — `save.as_admin`, `{text}` a file holding `text`, `{file}`
/// the file — and answers what it said when it failed. The text's file
/// is made in a directory of its own only this user may enter, removed
/// with it after; `text` is zeroed, since it may be a private buffer's.
fn write_as_admin(
    argv: &[String],
    target: &kawoosh_editor::disk::WriteTarget,
    text: &mut [u8],
) -> Result<(), String> {
    let file = std::fs::canonicalize(&target.path).unwrap_or_else(|_| target.path.clone());
    use std::io::Write;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kawoosh-admin-{}-{n}", std::process::id()));
    let held = dir.join("text");
    let result = (|| {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| e.to_string())?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut f = options.open(&held).map_err(|e| e.to_string())?;
        f.write_all(text).map_err(|e| e.to_string())?;
        drop(f);
        let before = dir.join("before");
        if argv.iter().any(|a| a.contains("{before}")) {
            target.stage_comparison(&before)
        } else {
            target.validate()
        }
        .map_err(|e| e.to_string())?;
        let words: Vec<String> = argv
            .iter()
            .map(|a| {
                a.replace("{before}", &before.to_string_lossy())
                    .replace("{text}", &held.to_string_lossy())
                    .replace("{file}", &file.to_string_lossy())
            })
            .collect();
        let mut command = kawoosh_systems::io::command(&words[0]);
        command.args(&words[1..]);
        let out = kawoosh_systems::spawn::output(&mut command)
            .map_err(|e| format!("{}: {e}", words[0]))?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        Err(said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| out.status.to_string()))
    })();
    text.fill(0);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// ------------------------------------------------------------ the diff

/// A line diff of `a` and `b` as unified hunks with `context` lines
/// around each; empty when they agree. The common head and tail are
/// cut first, and the middle is an LCS table while it is small enough —
/// past that the middle is shown as all of `a` out and all of `b` in,
/// which is honest if not minimal.
pub fn unified(a: &str, b: &str, context: usize) -> String {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let ops = line_ops(&a, &b);
    render_hunks(&ops, &a, &b, context)
}

fn diff_ops(a: &str, b: &str) -> Vec<Op> {
    line_ops(
        &a.lines().collect::<Vec<_>>(),
        &b.lines().collect::<Vec<_>>(),
    )
}

/// Align the real texts before redaction. Replacing only a masked value
/// must still show a deletion and an insertion, even if they look alike.
fn render_hunks(
    ops: &[Op],
    a: &[impl AsRef<str>],
    b: &[impl AsRef<str>],
    context: usize,
) -> String {
    if ops.iter().all(|o| matches!(o, Op::Same(..))) {
        return String::new();
    }
    let mut out = String::new();
    let mut i = 0;
    while i < ops.len() {
        // The next change, and the hunk around it: changes closer than
        // twice the context are one hunk.
        let Some(first) = (i..ops.len()).find(|&j| !matches!(ops[j], Op::Same(..))) else {
            break;
        };
        let start = first.saturating_sub(context).max(i);
        let mut end = first;
        let mut j = first;
        while j < ops.len() {
            if !matches!(ops[j], Op::Same(..)) {
                end = j;
                j += 1;
                continue;
            }
            let gap = (j..ops.len())
                .take_while(|&k| matches!(ops[k], Op::Same(..)))
                .count();
            if j + gap < ops.len() && gap <= 2 * context {
                j += gap;
                continue;
            }
            break;
        }
        let stop = (end + 1 + context).min(ops.len());
        let (a0, b0) = ops[start].at();
        let (mut an, mut bn) = (0, 0);
        let mut body = String::new();
        for op in &ops[start..stop] {
            match op {
                Op::Same(x, y) => {
                    an += 1;
                    bn += 1;
                    // A context line can be masked on only one side.
                    let left = a[*x].as_ref();
                    let shown = if left == b[*y].as_ref() {
                        left
                    } else {
                        STAND_IN
                    };
                    body += &format!(" {shown}\n");
                }
                Op::Out(x, _) => {
                    an += 1;
                    body += &format!("-{}\n", a[*x].as_ref());
                }
                Op::In(_, y) => {
                    bn += 1;
                    body += &format!("+{}\n", b[*y].as_ref());
                }
            }
        }
        // An empty side names the line before it, as diff(1) does.
        let from = |at: usize, n: usize| if n == 0 { at } else { at + 1 };
        out += &format!("@@ -{},{an} +{},{bn} @@\n", from(a0, an), from(b0, bn));
        out += &body;
        i = stop;
    }
    out
}

/// One line of a diff, with where it stands on each side.
#[derive(Clone, Copy, Debug)]
enum Op {
    Same(usize, usize),
    Out(usize, usize),
    In(usize, usize),
}

impl Op {
    fn at(self) -> (usize, usize) {
        match self {
            Op::Same(a, b) | Op::Out(a, b) | Op::In(a, b) => (a, b),
        }
    }
}

/// The largest middle the LCS table is built for, in cells.
const TABLE_MAX: usize = 4_000_000;

fn line_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut ops: Vec<Op> = (0..head).map(|i| Op::Same(i, i)).collect();
    if am.len() * bm.len() <= TABLE_MAX {
        // lcs[i][j]: the common lines of am[i..] and bm[j..].
        let w = bm.len() + 1;
        let mut lcs = vec![0u32; (am.len() + 1) * w];
        for i in (0..am.len()).rev() {
            for j in (0..bm.len()).rev() {
                lcs[i * w + j] = if am[i] == bm[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < am.len() || j < bm.len() {
            if i < am.len() && j < bm.len() && am[i] == bm[j] {
                ops.push(Op::Same(head + i, head + j));
                i += 1;
                j += 1;
            } else if i < am.len() && (j == bm.len() || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1])
            {
                // What goes out before what comes in, as diffs read.
                ops.push(Op::Out(head + i, head + j));
                i += 1;
            } else {
                ops.push(Op::In(head + i, head + j));
                j += 1;
            }
        }
    } else {
        ops.extend((0..am.len()).map(|i| Op::Out(head + i, head)));
        ops.extend((0..bm.len()).map(|j| Op::In(head + am.len(), head + j)));
    }
    let (at, bt) = (a.len() - tail, b.len() - tail);
    ops.extend((0..tail).map(|k| Op::Same(at + k, bt + k)));
    ops
}

#[cfg(test)]
mod tests {
    use super::unified;

    #[cfg(unix)]
    #[test]
    fn admin_publication_checks_again_after_the_dialog() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file with spaces");
        fs::write(&path, "base").unwrap();
        let mut ed = kawoosh_editor::Editor::new();
        let id = ed.add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap());
        let target = ed.plan_write(id, path.clone(), false).unwrap();
        // The stand-in changes the destination after staging and before
        // running the exact comparison used by both platform defaults.
        let run = |prelude: &str| {
            let script = format!("{prelude}\n{}", kawoosh_editor::settings::ADMIN_PUBLISH);
            let argv = [
                "/bin/sh", "-c", &script, "sh", "{text}", "{file}", "{before}",
            ]
            .map(String::from);
            let mut text = *b"mine";
            let result = super::write_as_admin(&argv, &target, &mut text);
            assert_eq!(text, [0; 4]);
            result
        };
        assert!(
            run(r#"printf peer > "$2""#)
                .unwrap_err()
                .contains("changed on disk")
        );
        assert_eq!(fs::read(&path).unwrap(), b"peer");
    }

    #[cfg(unix)]
    #[test]
    fn administrator_publication_restores_a_late_edit() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file with spaces");
        let before = dir.path().join("before");
        let text = dir.path().join("text");
        fs::write(&text, "mine").unwrap();
        fs::write(&path, "base").unwrap();
        fs::write(&before, "base").unwrap();
        // A second writer runs between the preflight comparison and mv.
        let run = |prelude: &str| {
            kawoosh_systems::spawn::output(
                std::process::Command::new("/bin/sh")
                    .arg("-c")
                    .arg(format!(
                        "{prelude}\n{}",
                        kawoosh_editor::settings::ADMIN_PUBLISH
                    ))
                    .arg("sh")
                    .arg(&text)
                    .arg(&path)
                    .arg(&before),
            )
            .unwrap()
        };
        assert!(!run("ln() { return 1; }").status.success());
        assert_eq!(fs::read(&path).unwrap(), b"base");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
        let result = run(r#"mv() { printf peer > "$1"; command mv "$@"; }"#);
        assert!(!result.status.success());
        assert_eq!(fs::read(&path).unwrap(), b"peer");
        fs::write(&before, "peer").unwrap();
        assert!(run("").status.success());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        fs::remove_file(&before).unwrap();
        assert!(!run("").status.success());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        fs::remove_file(&path).unwrap();
        assert!(run("").status.success());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        fs::remove_file(&path).unwrap();
        // A directory arrives after the helper's last test but before ln.
        assert!(
            !run(r#"ln() { mkdir "$2"; command ln "$@"; }"#)
                .status
                .success()
        );
        assert!(path.is_dir());
    }

    #[test]
    fn a_multibuffer_worker_keeps_an_earlier_conflict_and_the_write_count() {
        use kawoosh_doc::Buffer;
        use kawoosh_editor::Part;
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.txt");
        let large = dir.path().join("large.txt");
        fs::write(&small, "base").unwrap();
        fs::write(&large, vec![b'x'; kawoosh_editor::disk::TIDY_MAX + 1]).unwrap();
        let mut app = super::Kawoosh::from_file(&small);
        let view = app.focused_view().unwrap();
        let a = app.ed.views[view].buffer;
        let b = app.ed.add_buffer(Buffer::from_file(&large).unwrap());
        app.ed.buffers[a].replace(0..4, "mine");
        let len = app.ed.buffers[b].len();
        app.ed.buffers[b].replace(0..len, "saved");
        let m = app
            .ed
            .open_multi("both", vec![Part::Lines(a, 0..1), Part::Lines(b, 0..1)]);
        app.show_buffer(view, m);
        fs::write(&small, "external").unwrap();
        app.run_line("w");
        assert!(app.ed.writing.contains_key(&b));
        app.wait_for_jobs();
        assert_eq!(fs::read(&small).unwrap(), b"external");
        assert!(app.ed.buffers[a].modified);
        assert!(!app.ed.buffers[b].modified);
        assert!(app.ed.message.contains("small.txt"), "{}", app.ed.message);
        assert!(
            app.ed.message.contains("1 file written"),
            "{}",
            app.ed.message
        );
    }

    #[test]
    fn large_overwrite_decisions_wait_for_the_worker() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        fs::write(&path, "base").unwrap();
        let mut app = super::Kawoosh::from_file(&path);
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        app.ed.buffers[id].replace(0..4, "mine");
        let large = vec![b'x'; kawoosh_editor::disk::TIDY_MAX + 1];
        fs::write(&path, &large).unwrap();
        let saved = app.ed.buffers[id].disk_baseline();
        app.run_line(&format!("file keep {}", path.display()));
        assert_eq!(app.ed.buffers[id].disk_baseline(), saved);
        assert!(app.ed.writing.contains_key(&id));
        app.wait_for_jobs();
        assert_eq!(
            app.ed.buffers[id].disk_hash(),
            Some(kawoosh_doc::disk_hash(&large))
        );
        assert!(app.ed.buffers[id].modified);
        app.run_line(&format!("file write {}", path.display()));
        assert!(app.ed.writing.contains_key(&id));
        app.wait_for_jobs();
        assert_eq!(fs::read(path).unwrap(), b"mine");
        assert!(!app.ed.buffers[id].modified);
    }

    #[test]
    fn checktime_retries_a_failed_reload_at_the_same_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "base").unwrap();
        let mut app = super::Kawoosh::from_file(&path);
        let id = app.ed.views[app.focused_view().unwrap()].buffer;

        // The file disappears after stat but before the reload.
        std::fs::write(&path, "outside").unwrap();
        let stamp = super::Stamp::of(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let check = |app: &mut super::Kawoosh, explicit| {
            app.check_disk_at(id, path.clone(), Ok(Some(stamp)), explicit)
        };
        assert!(check(&mut app, false));
        assert_eq!(app.ed.buffers[id].text(), "base");

        // Simulate a domain that reports the same stamp once readable.
        std::fs::write(&path, "outside").unwrap();
        assert!(!check(&mut app, false));
        assert_eq!(app.ed.buffers[id].text(), "base");
        assert!(check(&mut app, true));
        assert_eq!(app.ed.buffers[id].text(), "outside");
        assert!(!app.disk.told.contains_key(&id));
    }

    #[test]
    fn explicit_checks_survive_busy_workers_and_keep_unresolved_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "base").unwrap();
        let mut app = super::Kawoosh::from_file(&path);
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        app.ed.buffers[id].replace(0..4, "mine");
        std::fs::write(&path, "peer").unwrap();
        // Simulate a domain with no metadata signal.
        app.ed.buffers[id].set_disk_stamp(super::Stamp::of(&path));
        app.disk.reading.insert(id);
        assert!(app.check_disk(id, true));
        app.disk.reading.remove(&id);
        // A watcher event coalesces with the queued explicit request.
        assert!(app.check_disk(id, false));
        assert!(app.disk.toasts.contains_key(&id));
        app.sync_disk(true);
        assert!(app.disk.toasts.contains_key(&id));
        app.check_all_disk();
        assert!(!app.ed.message.contains("every file is as"));
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        app.check_all_disk();
        assert!(
            app.ed.message.contains("cannot check"),
            "{}",
            app.ed.message
        );
        assert!(app.disk.toasts.contains_key(&id));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "base").unwrap();
        app.check_all_disk();
        assert!(!app.disk.toasts.contains_key(&id));
    }

    #[test]
    fn large_checks_compare_raw_bytes_before_reloading_or_asking() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"\xff").unwrap();
        file.set_len(super::COMPARE_MAX + 1).unwrap();
        drop(file);
        let mut app = super::Kawoosh::from_file(&path);
        app.wait_for_open();
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        assert!(app.ed.buffers[id].disk_hash().is_some());
        let check = |app: &mut super::Kawoosh| {
            let version = app.ed.buffers[id].version();
            assert!(app.check_disk(id, true));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while app.disk.reading.contains(&id) {
                assert!(std::time::Instant::now() < deadline);
                app.finish_disk_reads();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(app.ed.buffers[id].version(), version);
            assert!(!app.disk.toasts.contains_key(&id));
        };
        check(&mut app);
        app.ed.buffers[id].replace(0..0, "mine");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
            .unwrap();
        let target = app.ed.plan_write(id, path.clone(), false).unwrap();
        target.validate().unwrap();
        check(&mut app);
        assert!(app.ed.buffers[id].modified);
        assert_eq!(app.ed.buffers[id].disk_stamp(), super::Stamp::of(&path));
    }

    #[test]
    fn a_large_log_disappearing_is_checked_off_the_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consumer.log");
        let len = super::COMPARE_MAX + 1;
        std::fs::File::create(&path).unwrap().set_len(len).unwrap();
        let mut app = super::Kawoosh::from_file(&path);
        app.wait_for_open();
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        assert_eq!(app.ed.buffers[id].len() as u64, len);
        std::fs::remove_file(&path).unwrap();

        assert!(app.check_disk(id, false));
        // Only the worker may observe the deletion. The frame cannot act on
        // it until the result is drained, regardless of how fast stat returns.
        assert!(app.disk.reading.contains(&id));
        assert!(!app.disk.told.contains_key(&id));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.disk.reading.contains(&id) {
            assert!(std::time::Instant::now() < deadline);
            app.finish_disk_reads();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            app.disk.told.get(&id),
            Some(&super::DiskNotice::Change(None))
        );
        assert_eq!(app.ed.buffers[id].len() as u64, len);
    }

    #[test]
    fn pending_tail_lands_only_on_the_file_that_was_read() {
        use super::{DiskEvent, DiskRead, DiskTarget, Kawoosh, Stamp, WatchedFile};
        use std::{fs, io::Write};
        for rotate in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("consumer.log");
            fs::write(&path, "one\n").unwrap();
            let mut app = Kawoosh::from_file(&path);
            let id = app.ed.views[app.focused_view().unwrap()].buffer;
            let buf = &app.ed.buffers[id];
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(b"two\n")
                .unwrap();
            let mut file = WatchedFile {
                stamp: Stamp::of(&path).unwrap(),
                local: None,
            };
            let result = file.read(&path, &buf.text_root(), None);
            assert!(result.is_ok());
            let sampled = file.stamp;
            let read = DiskRead {
                target: DiskTarget::new(id, buf, path.clone()),
                file,
                result,
            };
            if rotate {
                let next = dir.path().join("next");
                fs::write(&next, "different, longer log\n").unwrap();
                fs::rename(next, &path).unwrap();
            } else {
                fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(b"three\n")
                    .unwrap();
            }
            app.disk.read_tx.send(DiskEvent::Read(read)).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                app.finish_disk_reads();
                if !app.disk.reading.contains(&id) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "verification worker timed out"
                );
                std::thread::yield_now();
            }
            let buf = &app.ed.buffers[id];
            assert!(app.disk.retry.contains_key(&id));
            if rotate {
                assert_eq!(buf.text(), "one\n");
            } else {
                assert_eq!(buf.text(), "one\ntwo\n");
                assert_eq!(buf.disk_stamp(), Some(sampled));
            }
        }
    }

    #[test]
    fn a_diff_is_hunks_with_context() {
        assert_eq!(unified("a\nb\n", "a\nb\n", 3), "");
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let b = "1\n2\nthree\n4\n5\n6\n7\n8\n9\n10\neleven\n";
        assert_eq!(
            unified(a, b, 1),
            "@@ -2,3 +2,3 @@\n 2\n-3\n+three\n 4\n@@ -10,1 +10,2 @@\n 10\n+eleven\n"
        );
        // An empty side names the line before it, as diff(1) does.
        assert_eq!(unified("a\n", "x\na\n", 0), "@@ -0,0 +1,1 @@\n+x\n");
        // Close changes are one hunk.
        let b = "1\nb\n3\nd\n5\n6\n7\n8\n9\n10\n";
        assert_eq!(
            unified(a, b, 1),
            "@@ -1,5 +1,5 @@\n 1\n-2\n+b\n 3\n-4\n+d\n 5\n"
        );
    }
}
