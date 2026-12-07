//! Merge conflicts (docs/design/vcs.md Decision 11): the `<<<<<<<`
//! `=======` `>>>>>>>` markers a merge leaves in a file — and diff3's
//! `|||||||` — read from the text alone, so they need no backend: what
//! the panes wash in colour, `]x` `[x` walk, and `conflict ours`
//! `theirs` `both` `none` resolve by making the region one side.

pub use kawoosh_doc::conflicts::Conflict;
use kawoosh_doc::conflicts::ConflictIndex;
use std::ops::Range;

use kawoosh_doc::{Buffer, BufferId};

use crate::Editor;

/// Which side a conflict is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    Ours,
    Theirs,
    Both,
    None,
}

impl Take {
    pub fn word(self) -> &'static str {
        match self {
            Take::Ours => "ours",
            Take::Theirs => "theirs",
            Take::Both => "both",
            Take::None => "none",
        }
    }
}

/// The conflicts in `buf`, in order: a `<<<<<<<` line, then the first
/// `=======` and `>>>>>>>` after it (a `|||||||` between them noted); a
/// `<<<<<<<` with no end is not one. Nothing when the text has no
/// `<<<<<<<` line at all, at the cost of one search for it through the
/// text's bytes — not a walk of its lines, which over a 20 MB log read
/// under its buffer cost 150 ms every time the file grew. The other
/// markers are looked for only past the first `<<<<<<<`.
pub fn conflicts_in(buf: &Buffer) -> Vec<Conflict> {
    ConflictIndex::scan(buf.tree(), 0).conflicts
}

#[derive(Default)]
pub struct ConflictScan {
    version: Option<kawoosh_doc::Version>,
    index: ConflictIndex,
}

impl ConflictScan {
    pub fn opened(version: kawoosh_doc::Version, index: ConflictIndex) -> Self {
        Self {
            version: Some(version),
            index,
        }
    }

    pub fn read(&mut self, buf: &Buffer) -> &[Conflict] {
        let version = buf.version();
        if self.version != Some(version) {
            let change = self
                .version
                .and_then(|v| buf.journal().changed_since(v, buf.len()).ok().flatten());
            self.index = match change {
                Some(change) => self.index.after_edit(buf.tree(), change),
                None => ConflictIndex::scan(buf.tree(), 0),
            };
            self.version = Some(version);
        }
        &self.index.conflicts
    }
}

impl Editor {
    /// Buffer `id`'s conflicts now, read from the text.
    pub fn conflicts_in(&self, id: BufferId) -> Vec<Conflict> {
        self.buffers.get(id).map(conflicts_in).unwrap_or_default()
    }

    /// `conflicts` of buffer `id` each made `take`'s side — the markers
    /// and the other side gone — as one undo node, the carets carried.
    pub fn take_conflicts(&mut self, id: BufferId, conflicts: &[Conflict], take: Take) -> bool {
        let Some(b) = self.buffers.get(id) else {
            return false;
        };
        let count = b.line_count();
        let lines_text = |lines: Range<usize>| -> String {
            let mut s = String::new();
            for ln in lines {
                if ln >= count {
                    break;
                }
                s.push_str(&b.line_text(ln));
                s.push('\n');
            }
            s
        };
        let mut edits = Vec::new();
        for c in conflicts {
            if c.end >= count {
                continue;
            }
            let from = b.line_start(c.start);
            let to = if c.end + 1 >= count {
                b.len()
            } else {
                b.line_start(c.end + 1)
            };
            let mut text = match take {
                Take::Ours => lines_text(c.ours()),
                Take::Theirs => lines_text(c.theirs()),
                Take::Both => lines_text(c.ours()) + &lines_text(c.theirs()),
                Take::None => String::new(),
            };
            // The last line of a file with no newline after `>>>>>>>`:
            // what goes in its place has none either.
            if to == b.len() && b.byte_at(to.wrapping_sub(1)) != Some(b'\n') {
                text.truncate(text.trim_end_matches('\n').len());
            }
            edits.push((from..to, text));
        }
        edits.sort_by_key(|(r, _)| r.start);
        if edits.is_empty() {
            return false;
        }
        self.apply_edits(id, &edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\n<<<<<<< HEAD\nours 1\nours 2\n=======\ntheirs\n>>>>>>> feature\nz\n<<<<<<< HEAD\nx\n||||||| base\nb\n=======\ny\n>>>>>>> feature\n";

    /// The markers are found by a search through the text's pieces: one
    /// split across two pieces by an edit is found, one at the text's
    /// very start is, an indented `<<<<<<<` is not a marker line, and a
    /// `=======` before any `<<<<<<<` — a setext underline — is nothing.
    #[test]
    fn markers_are_found_across_pieces_and_only_at_line_starts() {
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::new(
            "m",
            "title\n=======\na\n<<<< HEAD\nours\n  <<<<<<< not one\n=======\ntheirs\n>>>>>>> feature\n",
        ));
        assert!(ed.conflicts_in(id).is_empty(), "`<<<<` is no marker");
        // `<<<` typed in front of `<<<< HEAD`: the marker now spans the
        // piece the typing made and the one it split.
        assert!(ed.apply_edits(id, &[(16..16, "<<<".into())]));
        assert!(ed.buffers[id].piece_count() > 1);
        let cs = ed.conflicts_in(id);
        assert_eq!(cs.len(), 1);
        assert_eq!((cs[0].start, cs[0].mid, cs[0].end), (3, 6, 8));
        assert_eq!(cs[0].ours_label, "HEAD");
        assert_eq!(cs[0].theirs_label, "feature");
        // At the text's start, with no newline before it.
        let id = ed.add_buffer(Buffer::new("s", "<<<<<<< a\nx\n=======\ny\n>>>>>>> b"));
        let cs = ed.conflicts_in(id);
        assert_eq!(cs.len(), 1);
        assert_eq!((cs[0].start, cs[0].mid, cs[0].end), (0, 2, 4));
        assert_eq!(cs[0].theirs_label, "b");
    }

    #[test]
    fn cached_scan_keeps_partial_markers_and_unfinished_conflicts() {
        let mut buf = Buffer::new("log", "line\n<<<<");
        let mut scan = ConflictScan::default();
        assert!(scan.read(&buf).is_empty());
        for tail in ["<<< ours\n", "text\n=======\n", "theirs\n>>>>>>> branch"] {
            let end = buf.len();
            buf.replace(end..end, tail);
            assert_eq!(scan.read(&buf), conflicts_in(&buf));
        }
        assert_eq!(scan.read(&buf).len(), 1);
        buf.replace(4..5, " ");
        assert!(scan.read(&buf).is_empty(), "the marker lost its newline");
        buf.replace(4..5, "\n");
        assert_eq!(scan.read(&buf).len(), 1);
    }

    #[test]
    fn editing_the_newline_before_an_existing_marker_finds_the_whole_conflict() {
        let mut buf = Buffer::new("log", "x<<<<<<< ours\ntext\n=======\ny\n>>>>>>> theirs");
        let mut scan = ConflictScan::default();
        assert!(scan.read(&buf).is_empty());
        buf.replace(0..1, "");
        assert_eq!(scan.read(&buf).len(), 1);
        buf.replace(0..0, "zz");
        assert!(scan.read(&buf).is_empty());
        buf.replace(2..2, "\n");
        assert_eq!(scan.read(&buf), conflicts_in(&buf));
        assert_eq!(scan.read(&buf).len(), 1);
    }

    #[test]
    fn markers_are_read_and_a_side_taken() {
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::new("m", TEXT));
        let v = ed.add_view(id);
        let cs = ed.conflicts_in(id);
        assert_eq!(cs.len(), 2);
        assert_eq!((cs[0].start, cs[0].mid, cs[0].end), (1, 4, 6));
        assert_eq!(cs[0].ours(), 2..4);
        assert_eq!(cs[0].theirs(), 5..6);
        assert_eq!(cs[0].ours_label, "HEAD");
        assert_eq!(cs[0].theirs_label, "feature");
        assert_eq!(cs[1].base, Some(10));
        assert_eq!(cs[1].ours(), 9..10);
        assert_eq!(cs[1].base_lines(), 11..12);
        assert_eq!(cs[1].theirs(), 13..14);
        assert!(cs[0].holds(4) && !cs[0].holds(7));

        assert!(ed.take_conflicts(id, &[cs[0].clone()], Take::Ours));
        assert_eq!(
            ed.buffers[id].text(),
            "a\nours 1\nours 2\nz\n<<<<<<< HEAD\nx\n||||||| base\nb\n=======\ny\n>>>>>>> feature\n"
        );
        let cs = ed.conflicts_in(id);
        assert_eq!(cs.len(), 1);
        assert!(ed.take_conflicts(id, &cs, Take::Both));
        assert_eq!(ed.buffers[id].text(), "a\nours 1\nours 2\nz\nx\ny\n");
        assert!(ed.conflicts_in(id).is_empty());
        assert!(ed.undo(v));
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), TEXT);
        // Theirs, none; and a conflict with no end is not one.
        let cs = ed.conflicts_in(id);
        assert!(ed.take_conflicts(id, &cs, Take::Theirs));
        assert_eq!(ed.buffers[id].text(), "a\ntheirs\nz\ny\n");
        let id2 = ed.add_buffer(Buffer::new("n", "<<<<<<< a\nx\n=======\ny\n>>>>>>> b"));
        let cs = ed.conflicts_in(id2);
        assert_eq!(cs.len(), 1);
        assert!(ed.take_conflicts(id2, &cs, Take::None));
        assert_eq!(ed.buffers[id2].text(), "");
        let id3 = ed.add_buffer(Buffer::new("o", "<<<<<<< a\nx\n=======\ny\n"));
        assert!(ed.conflicts_in(id3).is_empty());
    }
}
