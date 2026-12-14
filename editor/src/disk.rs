//! A buffer against its file (roadmap step 12): whether someone else
//! changed the file since the buffer read or wrote it, the disk's text
//! loaded back as one undoable edit, and every modified file written.
//! The stamp is the cheap question and the texts the real one: a stamp
//! that moved over the same text (a `touch`, a checkout of what was
//! there) is taken as the new stamp and nothing more is said.

use std::io::{self, Read, Seek};

use kawoosh_doc::{Buffer, BufferId, Stamp};

use crate::{Editor, Selection};

/// Past this a moved stamp is taken as a change without reading the file
/// to compare: a file this big is not read on the frame for a question.
pub const COMPARE_MAX: u64 = 64 << 20;

/// Past this a save writes the text untidied: a pass over every line of
/// a file this big is not made on a keystroke.
pub const TIDY_MAX: usize = 16 << 20;

/// The destination of one save. Formatting and background I/O can outlive
/// the command, so neither the path nor its disk guard is looked up anew.
#[derive(Clone, Debug, PartialEq)]
pub struct WriteTarget {
    pub buffer: BufferId,
    pub path: std::path::PathBuf,
    source: Option<std::path::PathBuf>,
    expected: Option<Stamp>,
}

impl WriteTarget {
    pub fn matches(&self, b: &Buffer) -> bool {
        b.path == self.source && b.ensure_loaded().is_ok()
    }

    pub fn is_save_as(&self) -> bool {
        self.source.as_ref() != Some(&self.path)
    }

    pub fn changed(&self) -> bool {
        Stamp::of(&self.path) != self.expected
    }

    pub fn save_snapshot(&self, text: &text_buffer::Buffer, mapped: bool) -> io::Result<()> {
        crate::commands::save_beside(text, mapped, &self.path, || {
            if self.changed() {
                Err(io::Error::other(format!(
                    "{} changed on disk during save",
                    self.path.display()
                )))
            } else {
                Ok(())
            }
        })
    }

    /// Publish a Save As only once the destination holds the snapshot.
    fn saved(&self, b: &mut Buffer, text: text_buffer::Buffer, stamp: Option<Stamp>) {
        if self.is_save_as() {
            b.path = Some(self.path.clone());
            b.name = kawoosh_doc::paths::file_name(&self.path)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.display().to_string());
        }
        b.mark_snapshot_saved(text);
        b.set_disk_stamp(stamp);
    }
}

/// Where a buffer stands against its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    /// As the buffer last read or wrote it — or no file to stand against
    /// (a scratch, a hooked buffer, one still opening).
    Same,
    /// Its text is not the one the buffer read or wrote.
    Changed,
    /// It was there and is not now.
    Gone,
}

/// A file read against a text: the window it is read through.
const WINDOW: usize = 1 << 20;

/// How a file stands against a text, read through a window of
/// [`WINDOW`] bytes rather than whole: a log followed under its buffer
/// is read once a change, and a fresh 20 MB vector a change — never
/// the same size twice, so never reused — was 20 MB the process kept
/// each time. A host's file is read whole, its domain having no
/// window to read through.
#[derive(Debug)]
pub enum Against {
    /// The file is the text.
    Same,
    /// The file is the text and then these bytes.
    Grew(Vec<u8>),
    /// The file differs within the text's length, or is shorter.
    Other,
}

/// `path` against `text`.
pub fn file_against(
    path: &std::path::Path,
    text: &text_buffer::Buffer,
) -> std::io::Result<Against> {
    let len = text.len();
    if kawoosh_doc::fs::remote(path).is_some() {
        let (_, bytes) = Buffer::read_file(path)?;
        return Ok(
            if bytes.len() < len || !text.eq_bytes_at(0, &bytes[..len]) {
                Against::Other
            } else if bytes.len() == len {
                Against::Same
            } else {
                Against::Grew(bytes[len..].to_vec())
            },
        );
    }
    reader_against(std::fs::File::open(path)?, text)
}

fn reader_against(mut file: impl Read, text: &text_buffer::Buffer) -> io::Result<Against> {
    let len = text.len();
    let mut window = vec![0u8; WINDOW.min(len.max(1))];
    let mut at = 0;
    while at < len {
        let want = (len - at).min(window.len());
        let got = file.read(&mut window[..want])?;
        if got == 0 || !text.eq_bytes_at(at, &window[..got]) {
            return Ok(Against::Other);
        }
        at += got;
    }
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    Ok(if tail.is_empty() {
        Against::Same
    } else {
        Against::Grew(tail)
    })
}

/// Disk contents prepared against one buffer snapshot. Reading, indexing and
/// finding a replacement's changed range can all run on the file worker.
pub enum DiskText {
    Same,
    Append(String),
    Replace(text_buffer::Buffer, kawoosh_doc::Edit),
}

impl DiskText {
    pub fn read(
        path: &std::path::Path,
        text: &text_buffer::Buffer,
        modified: bool,
    ) -> Result<Self, String> {
        let cannot = |e| format!("cannot read {}: {e}", path.display());
        let comparison = file_against(path, text).map_err(cannot)?;
        Self::from_comparison(path, text, modified, comparison, || {
            Buffer::read_file(path).map(|(_, bytes)| bytes)
        })
        .map_err(cannot)
    }

    /// Read exactly the bytes present when the worker sampled the open file.
    /// Later writes belong to the next check, including when a rewrite needs
    /// a second pass to build a replacement.
    pub fn read_prefix(
        path: &std::path::Path,
        mut file: &std::fs::File,
        len: u64,
        text: &text_buffer::Buffer,
    ) -> io::Result<Self> {
        let mut prefix = file.take(len);
        let comparison = reader_against(&mut prefix, text)?;
        if !matches!(comparison, Against::Other) && prefix.limit() != 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Self::from_comparison(path, text, false, comparison, || {
            file.rewind()?;
            let mut prefix = file.take(len);
            let mut bytes = Vec::new();
            prefix.read_to_end(&mut bytes)?;
            if prefix.limit() != 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(bytes)
        })
    }

    fn from_comparison(
        path: &std::path::Path,
        text: &text_buffer::Buffer,
        modified: bool,
        comparison: Against,
        read_whole: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<Self> {
        match comparison {
            Against::Same if !modified => return Ok(Self::Same),
            Against::Grew(bytes) => {
                if let Ok(tail) = String::from_utf8(bytes) {
                    return Ok(Self::Append(tail));
                }
            }
            _ => {}
        }
        let root = Buffer::from_read(path, None, read_whole()?).text_root();
        let edit = kawoosh_doc::diff_trees(text, &root);
        Ok(Self::Replace(root, edit))
    }
}

/// What [`Editor::reload_from_disk`] did.
#[derive(Debug)]
pub struct Reloaded {
    /// The message line's account.
    pub message: String,
    /// The bytes the file grew by, when its text up to there was the
    /// buffer's own: taken as an append, the text before shared.
    pub appended: Option<usize>,
}

/// What [`Editor::write_all`] did.
#[derive(Debug, Default)]
pub struct Written {
    pub written: usize,
    /// Left to the shell to format first (`format_on_save`), then write
    /// (`Effect::FormatThenWrite`).
    pub deferred: Vec<WriteTarget>,
    /// Left as they are: changed on disk since they were read.
    pub changed: Vec<String>,
    pub failed: Vec<String>,
}

impl Written {
    /// The message line's account: `3 files written`, and what was not.
    pub fn message(&self) -> String {
        let mut s = match self.written {
            0 if !self.deferred.is_empty() => String::new(),
            0 => "nothing written".to_string(),
            1 => "1 file written".to_string(),
            n => format!("{n} files written"),
        };
        if !self.deferred.is_empty() {
            if !s.is_empty() {
                s += "; ";
            }
            s += &format!("formatting {} before writing", self.deferred.len());
        }
        if !self.changed.is_empty() {
            s += &format!(
                "; changed on disk, not written: {} (:w! in it writes over)",
                self.changed.join(", ")
            );
        }
        if !self.failed.is_empty() {
            s += &format!("; failed: {}", self.failed.join(", "));
        }
        s
    }

    pub fn complete(&self) -> bool {
        self.changed.is_empty() && self.failed.is_empty()
    }
}

/// The edits [`Editor::tidy`] makes to `text`, ascending.
pub fn tidy_edits(
    text: &str,
    trim: bool,
    final_newline: bool,
    eol: Option<&str>,
) -> Vec<(std::ops::Range<usize>, String)> {
    let mut edits = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    // The first line's ending: what a final newline is when
    // `end_of_line` does not say.
    let mut first_eol: Option<&str> = None;
    loop {
        let nl = memchr::memchr(b'\n', &bytes[start..]).map(|i| start + i);
        let end = nl.unwrap_or(bytes.len());
        let cr = nl.is_some() && end > start && bytes[end - 1] == b'\r';
        let content_end = if cr { end - 1 } else { end };
        if trim {
            let kept = text[start..content_end].trim_end_matches([' ', '\t']).len();
            if start + kept < content_end {
                edits.push((start + kept..content_end, String::new()));
            }
        }
        let Some(nl) = nl else { break };
        let ending = if cr { "\r\n" } else { "\n" };
        first_eol.get_or_insert(ending);
        if let Some(want) = eol
            && want != ending
        {
            edits.push((content_end..nl + 1, want.to_string()));
        }
        start = nl + 1;
    }
    if final_newline && !text.is_empty() && !text.ends_with(['\n', '\r']) {
        let at = text.len();
        let want = eol.or(first_eol).unwrap_or("\n");
        edits.push((at..at, want.to_string()));
    }
    edits
}

impl Editor {
    /// Buffer `id` against its file. A moved stamp over the same text is
    /// recorded as the buffer's stamp, so it is asked once.
    pub fn disk_state(&mut self, id: BufferId) -> Disk {
        let Some(b) = self.buffers.get(id) else {
            return Disk::Same;
        };
        if b.ensure_loaded().is_err() || b.hook.is_some() {
            return Disk::Same;
        }
        let now = b.path.as_deref().and_then(Stamp::of);
        self.disk_state_at(id, now)
    }

    /// As `disk_state`, using the stamp already observed by the file watch.
    pub fn disk_state_at(&mut self, id: BufferId, now: Option<Stamp>) -> Disk {
        let Some(b) = self.buffers.get(id) else {
            return Disk::Same;
        };
        let Some(path) = b.path.clone() else {
            return Disk::Same;
        };
        if b.ensure_loaded().is_err() || b.hook.is_some() {
            return Disk::Same;
        }
        if now == b.disk_stamp() {
            return Disk::Same;
        }
        let Some(stamp) = now else {
            return Disk::Gone;
        };
        if stamp.len > COMPARE_MAX {
            return Disk::Changed;
        }
        // The file against the saved text through a window, no tree
        // built for the question — and when they differ, a file that
        // is not UTF-8 is read as the buffer was, repaired, to compare.
        match file_against(&path, b.saved_text()) {
            Ok(Against::Same) => {
                self.buffers[id].set_disk_stamp(now);
                Disk::Same
            }
            Ok(Against::Grew(_)) => Disk::Changed,
            Ok(Against::Other) => match Buffer::read_file(&path) {
                Ok((_, bytes)) if std::str::from_utf8(&bytes).is_ok() => Disk::Changed,
                Ok((disk, bytes)) => {
                    let repaired = Buffer::from_read(&path, disk, bytes);
                    if b.is_saved_text(&repaired.text_root()) {
                        self.buffers[id].set_disk_stamp(repaired.disk_stamp());
                        Disk::Same
                    } else {
                        Disk::Changed
                    }
                }
                Err(_) => Disk::Same,
            },
            // Unreadable for now (mid-write, permissions): nothing to
            // say until it can be read.
            Err(_) => Disk::Same,
        }
    }

    /// The file's text put into buffer `id` as one journaled edit — `u`
    /// brings back what was there — and the buffer clean on it, with
    /// the file's stamp. Every view on it keeps its carets inside the
    /// text. A file that grew, its text up to the buffer's end the
    /// buffer's own — a log written under it — is followed: the new
    /// bytes go in as an append, so the text before them is the same
    /// pieces still (a fresh tree a reload held 20 MB more each time
    /// the file grew, in the undo history, until the machine swapped)
    /// and the layers over it stay. The message line's account, or why
    /// not.
    pub fn reload_from_disk(&mut self, id: BufferId) -> Result<Reloaded, String> {
        let Some(buf) = self.buffers.get(id) else {
            return Err("no such buffer".into());
        };
        let Some(path) = buf.path.clone() else {
            return Err("no file to reload from".into());
        };
        if buf.loading().is_some() {
            return Err("still opening".into());
        }
        if buf.open_failed() {
            // There was no original text to undo to.
            let loaded = Buffer::from_file(&path).map_err(|e| e.to_string())?;
            let b = &mut self.buffers[id];
            b.attach(loaded.text_root());
            b.mapped = loaded.mapped;
            b.set_disk_stamp(loaded.disk_stamp());
            return Ok(Reloaded {
                message: format!("{} loaded from disk", path.display()),
                appended: None,
            });
        }
        let stamp = Stamp::of(&path);
        let text = DiskText::read(&path, &buf.text_root(), buf.modified)?;
        Ok(self.apply_disk_text(id, stamp, text))
    }

    /// Apply a read whose buffer snapshot the caller has checked.
    pub fn apply_disk_text(
        &mut self,
        id: BufferId,
        stamp: Option<Stamp>,
        text: DiskText,
    ) -> Reloaded {
        let buf = &mut self.buffers[id];
        let path = buf.path.clone().expect("disk-backed buffer");
        if matches!(text, DiskText::Same) {
            buf.set_disk_stamp(stamp);
            return Reloaded {
                message: format!("\"{}\" is as on disk", path.display()),
                appended: None,
            };
        }
        // One undo node, as `apply_edits` makes one: a checkpoint around
        // the edit unless a typing session is already open on it.
        let had_open = self.history.get(&id).is_some_and(|h| h.open.is_some());
        if !had_open {
            self.open_checkpoint_on(id);
        }
        let b = &mut self.buffers[id];
        let appended = match text {
            DiskText::Append(tail) => {
                let end = b.len();
                b.replace(end..end, &tail);
                b.mark_saved();
                Some(tail.len())
            }
            DiskText::Replace(root, edit) => {
                b.restore_disk_text(root, edit);
                None
            }
            DiskText::Same => unreachable!(),
        };
        b.set_disk_stamp(stamp);
        let (len, lines) = (b.len(), b.line_count());
        if !had_open {
            self.settle_checkpoint(id);
        }
        for v in self.views.values_mut().filter(|v| v.buffer == id) {
            v.sels
                .map(|s| Selection::new(s.anchor.min(len), s.head.min(len)));
        }
        let p = path.display();
        let message = match appended {
            Some(n) => format!("\"{p}\" grew by {n}B on disk: {lines}L, {len}B (u takes it back)"),
            None => {
                format!("\"{p}\" {lines}L, {len}B loaded from disk (u brings the changes back)")
            }
        };
        Reloaded { message, appended }
    }

    pub fn large_local_write(&self, target: &WriteTarget) -> bool {
        self.background_writes
            && self
                .buffers
                .get(target.buffer)
                .is_some_and(|b| b.len() > TIDY_MAX)
            && kawoosh_doc::fs::remote(&target.path).is_none()
    }

    pub fn check_write_available(&self, id: BufferId, path: &std::path::Path) -> io::Result<()> {
        self.buffers[id].ensure_loaded().map_err(io::Error::other)?;
        if self.writing.contains_key(&id)
            || self.writing.values().any(|p| {
                p == path
                    || std::fs::canonicalize(p)
                        .ok()
                        .zip(std::fs::canonicalize(path).ok())
                        .is_some_and(|(a, b)| a == b)
            })
        {
            return Err(io::Error::other("a save is already in progress"));
        }
        Ok(())
    }

    /// Take one baseline before any formatting, tidying or worker I/O.
    /// An explicit overwrite accepts the file as it stands *now*.
    /// None means the current file already conflicts with our saved text.
    pub fn plan_write(
        &mut self,
        id: BufferId,
        path: std::path::PathBuf,
        overwrite: bool,
    ) -> Option<WriteTarget> {
        let source = self.buffers[id].path.clone();
        let expected = if overwrite || source.as_ref() != Some(&path) {
            Stamp::of(&path)
        } else {
            match self.disk_state(id) {
                Disk::Changed => return None,
                Disk::Gone => None,
                Disk::Same => self.buffers[id].disk_stamp(),
            }
        };
        Some(WriteTarget {
            buffer: id,
            path,
            source,
            expected,
        })
    }

    pub fn save(&mut self, id: BufferId) -> io::Result<()> {
        self.save_file(id, false)
    }

    pub fn save_file(&mut self, id: BufferId, overwrite: bool) -> io::Result<()> {
        let path = self.buffers[id]
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file name"))?;
        let target = self
            .plan_write(id, path, overwrite)
            .ok_or_else(|| io::Error::other("file changed on disk"))?;
        self.save_target(&target)
    }

    fn save_target(&mut self, target: &WriteTarget) -> io::Result<()> {
        let id = target.buffer;
        if !self.buffers.get(id).is_some_and(|b| target.matches(b)) {
            return Err(io::Error::other("file no longer available for writing"));
        }
        self.check_write_available(id, &target.path)?;
        self.tidy(id);
        let b = &mut self.buffers[id];
        let text = b.text_root();
        target.save_snapshot(&text, b.mapped)?;
        self.commit_write(target, text, Stamp::of(&target.path))
    }

    /// A successful write publishes exactly the snapshot that reached
    /// disk. Only this transition tells the shell to settle recovery.
    pub fn commit_write(
        &mut self,
        target: &WriteTarget,
        text: text_buffer::Buffer,
        stamp: Option<Stamp>,
    ) -> io::Result<()> {
        let Some(b) = self
            .buffers
            .get_mut(target.buffer)
            .filter(|b| target.matches(b))
        else {
            return Err(io::Error::other("buffer closed or destination changed"));
        };
        target.saved(b, text, stamp);
        self.effects.push(crate::Effect::Wrote(target.buffer));
        Ok(())
    }

    /// What the buffer's settings ask of a save
    /// (docs/design/editorconfig.md Decision 4), made as one undoable
    /// edit before it is written: `trim_trailing_whitespace` takes the
    /// spaces and tabs off every line's end, `end_of_line` makes every
    /// line end the one way (`lf`, `crlf`, `cr`), and
    /// `insert_final_newline` ends the text with one — the file's own
    /// kind when `end_of_line` says none. Nothing for a buffer read-only
    /// or past [`TIDY_MAX`]. Whether it changed anything.
    pub fn tidy(&mut self, id: BufferId) -> bool {
        let Some(b) = self.buffers.get(id) else {
            return false;
        };
        if b.read_only || b.len() > TIDY_MAX {
            return false;
        }
        let flag = |k: &str| self.setting_in(id, k).and_then(crate::Setting::as_bool) == Some(true);
        let trim = flag("trim_trailing_whitespace");
        let final_newline = flag("insert_final_newline");
        let eol = match self
            .setting_in(id, "end_of_line")
            .and_then(crate::Setting::as_str)
        {
            Some("lf") => Some("\n"),
            Some("crlf") => Some("\r\n"),
            Some("cr") => Some("\r"),
            _ => None,
        };
        if !trim && !final_newline && eol.is_none() {
            return false;
        }
        let text = b.text();
        let edits = tidy_edits(&text, trim, final_newline, eol);
        !edits.is_empty() && self.apply_edits(id, &edits)
    }

    /// Whether a save of buffer `id` formats it first: its
    /// `format_on_save`, read through its scope (formatters.md
    /// Decision 4).
    pub fn formats_on_save(&self, id: BufferId) -> bool {
        self.buffers
            .get(id)
            .is_some_and(|b| b.path.is_some() && b.hook.is_none())
            && self.format_enabled(id)
    }

    pub(crate) fn format_enabled(&self, id: BufferId) -> bool {
        self.setting_in(id, "format_on_save")
            .and_then(crate::Setting::as_bool)
            == Some(true)
    }

    /// Writes buffer `id` now and says so — the message line's
    /// `"path" 3L, 20B written`, `Effect::Wrote` — or why not: `:w`'s
    /// last step, and the shell's once a format on save has landed.
    pub fn write_now(&mut self, id: BufferId) -> bool {
        let Some(path) = self.buffers.get(id).and_then(|b| b.path.clone()) else {
            self.message = "no file name (use :w <path>)".into();
            return false;
        };
        let Some(target) = self.plan_write(id, path, false) else {
            self.message = format!("{} changed on disk", self.buffers[id].name);
            self.effects.push(crate::Effect::DiskConflict(id));
            return false;
        };
        self.write_target(&target)
    }

    pub fn write_target(&mut self, target: &WriteTarget) -> bool {
        let result = self.save_target(target);
        self.report_write(target, result)
    }

    pub fn report_write(&mut self, target: &WriteTarget, result: io::Result<()>) -> bool {
        let id = target.buffer;
        let path = &target.path;
        match result {
            Ok(()) => {
                let b = &self.buffers[id];
                self.message = format!(
                    "\"{}\" {}L, {}B written",
                    path.display(),
                    b.line_count(),
                    b.len()
                );
                if b.modified {
                    self.message = format!(
                        "\"{}\" {}B written; newer edits remain unsaved",
                        path.display(),
                        b.saved_text().len()
                    );
                }
                !b.modified
            }
            Err(e) => {
                self.message = format!("write failed: {e}");
                // Refused for permission on this machine: the shell may
                // write it as an administrator, asked first.
                if target.is_save_as() || !self.buffers.get(id).is_some_and(|b| target.matches(b)) {
                    return false;
                }
                if target.changed() {
                    self.effects.push(crate::Effect::DiskConflict(id));
                } else if e.kind() == std::io::ErrorKind::PermissionDenied
                    && kawoosh_doc::fs::remote(path).is_none()
                {
                    self.effects.push(crate::Effect::WriteRefused(id));
                }
                false
            }
        }
    }

    /// `:wa`, and `:wqa` before it quits: every modified buffer with a
    /// file written, except one whose file changed on disk since it was
    /// read — that one is named, not written over.
    pub fn write_all(&mut self) -> Written {
        let ids: Vec<BufferId> = self
            .buffers
            .iter()
            .filter(|(_, b)| b.modified && b.path.is_some() && b.ensure_loaded().is_ok())
            .map(|(id, _)| id)
            .collect();
        let mut out = Written::default();
        for id in ids {
            let name = self.buffers[id].name.clone();
            let path = self.buffers[id].path.clone().unwrap();
            let Some(target) = self.plan_write(id, path, false) else {
                out.changed.push(name);
                continue;
            };
            if self.formats_on_save(id) || self.large_local_write(&target) {
                out.deferred.push(target);
                continue;
            }
            match self.save_target(&target) {
                Ok(()) => out.written += 1,
                Err(e) => out.failed.push(format!("{name} ({e})")),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Against, Buffer, file_against, tidy_edits};
    use crate::Editor;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kawoosh-editor-disk-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file against a text: the same, grown, shrunk, changed within
    /// the text — read through the window, so a text longer than it
    /// crosses a seam — and an empty text against anything.
    #[test]
    fn a_file_stands_against_a_text() {
        let dir = tmp("against");
        let f = dir.join("a.txt");
        let long: String = (0..200_000).map(|i| format!("line {i}\n")).collect();
        assert!(long.len() > super::WINDOW, "crosses the window");
        let text = text_buffer::Buffer::with_text(long.as_bytes());
        std::fs::write(&f, &long).unwrap();
        assert!(matches!(file_against(&f, &text).unwrap(), Against::Same));
        std::fs::write(&f, format!("{long}more\n")).unwrap();
        match file_against(&f, &text).unwrap() {
            Against::Grew(t) => assert_eq!(t, b"more\n"),
            o => panic!("{o:?}"),
        }
        std::fs::write(&f, &long[..long.len() - 1]).unwrap();
        assert!(
            matches!(file_against(&f, &text).unwrap(), Against::Other),
            "shrank"
        );
        let mut changed = long.clone();
        changed.replace_range(5..6, "X");
        std::fs::write(&f, &changed).unwrap();
        assert!(
            matches!(file_against(&f, &text).unwrap(), Against::Other),
            "changed within"
        );
        let empty = text_buffer::Buffer::new();
        match file_against(&f, &empty).unwrap() {
            Against::Grew(t) => assert_eq!(t.len(), changed.len()),
            o => panic!("{o:?}"),
        }
        std::fs::write(&f, "").unwrap();
        assert!(matches!(file_against(&f, &empty).unwrap(), Against::Same));
        assert!(file_against(&dir.join("none"), &empty).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn both_follow_and_replacement_stop_at_the_sampled_length() {
        use super::DiskText;
        let dir = tmp("sampled-prefix");
        let path = dir.join("consumer.log");
        std::fs::write(&path, b"a\nb\nc\n").unwrap();
        let read = |old: &[u8], len| {
            let file = std::fs::File::open(&path).unwrap();
            DiskText::read_prefix(&path, &file, len, &text_buffer::Buffer::with_text(old))
        };
        assert!(matches!(read(b"a\n", 4).unwrap(), DiskText::Append(s) if s == "b\n"));
        assert!(
            matches!(read(b"x\n", 4).unwrap(), DiskText::Replace(root, _) if root.len() == 4 && root.eq_bytes_at(0, b"a\nb\n"))
        );
        assert!(read(b"a\n", 8).is_err());
        assert!(read(b"x\n", 8).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn direct_saves_share_the_command_disk_guard() {
        let dir = tmp("direct-save");
        let file = dir.join("a.txt");
        std::fs::write(&file, "old").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&file).unwrap());
        retype(&mut ed, id, "mine");
        std::fs::write(&file, "someone else's edit").unwrap();
        assert!(!ed.write_now(id));
        assert!(ed.save(id).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "someone else's edit"
        );
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The reload: a grown file is an append sharing the text before,
    /// a tail that is not UTF-8 or a file changed within is the whole
    /// file again (repaired), and a file that is not UTF-8 and did not
    /// change is no change.
    #[test]
    fn a_reload_follows_or_loads_whole() {
        use crate::disk::Disk;
        let dir = tmp("reload");
        let f = dir.join("a.txt");
        std::fs::write(&f, "one\n").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        let pieces = ed.buffers[id].piece_count();
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Changed);
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, Some(4));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n");
        assert_eq!(ed.buffers[id].piece_count(), pieces + 1);
        assert!(!ed.buffers[id].modified);
        assert_eq!(ed.disk_state(id), Disk::Same);
        // The first follow landed while hidden. It too is an undo node.
        let v = ed.add_view(id);
        // A tail that is not UTF-8: the whole file, repaired.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, b"one\ntwo\n\xff\n").unwrap();
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n\u{fffd}\n");
        assert!(!ed.buffers[id].modified);
        // The same bytes, a new stamp: not a change, though the text
        // is not the bytes.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, b"one\ntwo\n\xff\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Same);
        // Changed within: whole.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "ONE\ntwo\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Changed);
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "ONE\ntwo\n");
        // Each a node: undo walks them back.
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n\u{fffd}\n");
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n");
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\n");
        // A modified buffer whose text is a head of the file: the
        // reload appends and the buffer is clean on the file's text.
        assert!(ed.apply_edits(id, &[(4..4, "two\n".into())]));
        assert!(ed.buffers[id].modified);
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, Some(6));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\nthree\n");
        assert!(!ed.buffers[id].modified);
        // A modified buffer whose file is its saved text: `:e!` loads
        // the disk back, whole.
        assert!(ed.apply_edits(id, &[(0..4, String::new())]));
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "one\ntwo\nthree\n");
        assert!(!ed.buffers[id].modified);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn tidied(text: &str, trim: bool, nl: bool, eol: Option<&str>) -> String {
        let mut out = text.to_string();
        for (r, t) in tidy_edits(text, trim, nl, eol).into_iter().rev() {
            out.replace_range(r, &t);
        }
        out
    }

    #[test]
    fn a_save_tidies_as_the_settings_say() {
        assert_eq!(tidied("a  \nb\t\n  \nc ", true, false, None), "a\nb\n\nc");
        assert_eq!(
            tidied("a \r\nb", true, true, None),
            "a\r\nb\r\n",
            "the file's own ending"
        );
        assert_eq!(tidied("a\r\nb\n", false, false, Some("\n")), "a\nb\n");
        assert_eq!(tidied("a\nb", false, true, Some("\r\n")), "a\r\nb\r\n");
        assert_eq!(
            tidied("", true, true, None),
            "",
            "an empty file stays empty"
        );
        assert_eq!(tidied("x\n", true, true, None), "x\n");
        assert!(tidy_edits("a\nb\n", true, true, Some("\n")).is_empty());
    }

    /// Buffer `id`'s text made `text` as an edit, so it is modified.
    fn retype(ed: &mut Editor, id: crate::BufferId, text: &str) {
        let b = &mut ed.buffers[id];
        let len = b.len();
        b.replace(0..len, text);
        assert!(b.modified);
    }

    /// A directory `dir` set to `mode` for as long as `f` runs, put back
    /// after — and `None` when it does not refuse a new file even so (a
    /// root that writes anywhere): the case cannot be made here.
    #[cfg(unix)]
    fn with_dir_mode<T>(dir: &std::path::Path, mode: u32, f: impl FnOnce() -> T) -> Option<T> {
        use std::os::unix::fs::PermissionsExt;
        let was = std::fs::metadata(dir).unwrap().permissions();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        let probe = dir.join(".probe");
        let refuses = std::fs::File::create(&probe).is_err();
        let _ = std::fs::remove_file(&probe);
        let got = refuses.then(f);
        std::fs::set_permissions(dir, was).unwrap();
        got
    }

    /// The NAS's case (docs/design/disk.md Decision 4): a file this user
    /// may write in a directory that refuses a new name — an SMB share
    /// whose ACL said so, `EACCES` (os error 13) at the sibling. The save
    /// steps down to writing the file in place, as vim does, cut to the
    /// new text, its mode its own, nothing left beside it.
    #[test]
    #[cfg(unix)]
    fn a_save_where_nothing_can_be_made_beside_writes_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("in-place");
        let f = dir.join("prometheus.yml");
        std::fs::write(&f, "scrape_interval: 15s and an old long tail\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        retype(&mut ed, id, "scrape_interval: 30s\n");
        let Some(saved) = with_dir_mode(&dir, 0o555, || ed.save(id)) else {
            return;
        };
        saved.unwrap();
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(!ed.buffers[id].modified);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "nothing beside it"
        );

        // A buffer reading the file's mapping is not written in place:
        // it would read the bytes being written over it.
        ed.buffers[id].mapped = true;
        retype(&mut ed, id, "scrape_interval: 45s\n");
        let refused = with_dir_mode(&dir, 0o555, || ed.save(id)).unwrap();
        assert_eq!(refused.unwrap_err().kind(), std::io::ErrorKind::Other);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        ed.buffers[id].mapped = false;

        // A file that may not be written either: refused as permission,
        // which the shell offers to write as an administrator.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
        retype(&mut ed, id, "scrape_interval: 60s\n");
        let refused = with_dir_mode(&dir, 0o555, || ed.save(id)).unwrap();
        assert_eq!(
            refused.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file with a second name is written in place, so the other name
    /// reads the new text too: a rename over it would have parted them.
    #[test]
    fn a_save_keeps_a_hard_link() {
        let dir = tmp("hard-link");
        let f = dir.join("a.txt");
        std::fs::write(&f, "old\n").unwrap();
        std::fs::hard_link(&f, dir.join("b.txt")).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        retype(&mut ed, id, "new\n");
        ed.save(id).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "new\n");
        std::fs::remove_dir_all(&dir).ok();
    }
}
