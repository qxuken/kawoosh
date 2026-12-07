//! Merge conflict markers in a text snapshot. The file opener and the
//! editor's incremental scan share the same interpretation of diff3.

use std::ops::Range;

/// One conflict: the lines (from 0) of its markers, and the labels the
/// markers carry (`HEAD`, `feature`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The `<<<<<<<` line.
    pub start: usize,
    /// The `|||||||` line of a diff3 conflict: the base's lines follow
    /// it, up to `mid`.
    pub base: Option<usize>,
    /// The `=======` line.
    pub mid: usize,
    /// The `>>>>>>>` line.
    pub end: usize,
    pub ours_label: String,
    pub theirs_label: String,
}

impl Conflict {
    /// Our side's lines: after `<<<<<<<`, up to `|||||||` or `=======`.
    pub fn ours(&self) -> Range<usize> {
        self.start + 1..self.base.unwrap_or(self.mid)
    }

    /// The base's lines of a diff3 conflict.
    pub fn base_lines(&self) -> Range<usize> {
        match self.base {
            Some(b) => b + 1..self.mid,
            None => self.mid..self.mid,
        }
    }

    /// Their side's lines: after `=======`, up to `>>>>>>>`.
    pub fn theirs(&self) -> Range<usize> {
        self.mid + 1..self.end
    }

    /// Whether `line` is one of the conflict's, markers included.
    pub fn holds(&self, line: usize) -> bool {
        (self.start..=self.end).contains(&line)
    }
}

/// A marker as a line begins with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// `<<<<<<<`
    Start,
    /// `|||||||`
    Base,
    /// `=======`
    Mid,
    /// `>>>>>>>`
    End,
}

const MARKS: [(&[u8; 7], Mark); 4] = [
    (b"<<<<<<<", Mark::Start),
    (b"|||||||", Mark::Base),
    (b"=======", Mark::Mid),
    (b">>>>>>>", Mark::End),
];

/// Where `needle` occurs in `buf` from `from` on, ascending: a search
/// over the text's pieces, the last bytes of each kept so a needle
/// across two is found.
fn occurrences(buf: &text_buffer::Buffer, needle: &[u8], range: Range<usize>) -> Vec<usize> {
    let finder = memchr::memmem::Finder::new(needle);
    let keep = needle.len() - 1;
    let mut out = Vec::new();
    let mut at = range.start;
    let mut carry: Vec<u8> = Vec::with_capacity(keep * 2);
    buf.visit_range(range, |chunk| {
        if !carry.is_empty() {
            let head = &chunk[..chunk.len().min(keep)];
            let seam: Vec<u8> = carry.iter().chain(head).copied().collect();
            // A hit starting in the carry: a needle the seam held whole.
            // One starting in the chunk is the chunk's own find.
            for pos in finder.find_iter(&seam) {
                if pos < carry.len() {
                    out.push(at - carry.len() + pos);
                }
            }
        }
        out.extend(finder.find_iter(chunk).map(|pos| at + pos));
        at += chunk.len();
        if chunk.len() >= keep {
            carry.clear();
            carry.extend_from_slice(&chunk[chunk.len() - keep..]);
        } else {
            carry.extend_from_slice(chunk);
            let drop = carry.len().saturating_sub(keep);
            carry.drain(..drop);
        }
    });
    out
}

/// The lines `buf` has beginning with marker `mark`, from byte `from`
/// on, as the offset of each: a marker at the text's start, or after a
/// newline.
fn marker_lines(buf: &text_buffer::Buffer, mark: Mark, range: Range<usize>) -> Vec<usize> {
    let (needle, _) = MARKS.iter().find(|(_, m)| *m == mark).unwrap();
    let mut with_newline = [b'\n'; 8];
    with_newline[1..].copy_from_slice(*needle);
    let mut out: Vec<usize> =
        occurrences(buf, &with_newline, range.start.saturating_sub(1)..range.end)
            .into_iter()
            .map(|o| o + 1)
            .collect();
    if range.start == 0 && range.end >= 7 && buf.eq_bytes_at(0, *needle) {
        out.insert(0, 0);
    }
    out
}

/// The first opening marker (including an unfinished conflict), and all
/// complete conflicts. A later edit can reuse the marker-free prefix.
#[derive(Debug, Default)]
pub struct ConflictIndex {
    pub marker_free_prefix: usize,
    pub conflicts: Vec<Conflict>,
}

impl ConflictIndex {
    /// First line-start opener whose first '<' belongs to this indexing
    /// stride. Include the neighbours so a marker split at a seam counts.
    pub fn first_opener(bytes: &[u8], stride: Range<usize>) -> Option<usize> {
        if stride.start == 0 && bytes.starts_with(b"<<<<<<<") {
            return Some(0);
        }
        let start = stride.start.saturating_sub(1);
        let end = stride.end.saturating_add(6).min(bytes.len());
        memchr::memmem::find(&bytes[start..end], b"\n<<<<<<<").map(|i| start + i + 1)
    }

    /// Scan a snapshot whose bytes before `from` are known free of openers.
    pub fn scan(buf: &text_buffer::Buffer, from: usize) -> Self {
        Self::scan_openers(buf, from..buf.len())
    }

    /// A previously marker-free suffix can only acquire an opener through
    /// the changed bytes or at a join, including a newly preceding newline.
    pub fn after_edit(&self, buf: &text_buffer::Buffer, change: crate::version::Changed) -> Self {
        let from = self.marker_free_prefix.min(change.start.saturating_sub(6));
        let end = if self.marker_free_prefix == change.len_then {
            change.new_end.saturating_add(7).min(buf.len())
        } else {
            buf.len()
        };
        Self::scan_openers(buf, from..end)
    }

    fn scan_openers(buf: &text_buffer::Buffer, range: Range<usize>) -> Self {
        let starts = marker_lines(buf, Mark::Start, range);
        let Some(&first) = starts.first() else {
            return Self {
                marker_free_prefix: buf.len(),
                conflicts: Vec::new(),
            };
        };
        // Every marker line from the first `<<<<<<<` on, in text order.
        let mut marks: Vec<(usize, Mark)> = starts.into_iter().map(|o| (o, Mark::Start)).collect();
        for mark in [Mark::Base, Mark::Mid, Mark::End] {
            marks.extend(
                marker_lines(buf, mark, first..buf.len())
                    .into_iter()
                    .map(|o| (o, mark)),
            );
        }
        marks.sort_unstable_by_key(|(o, _)| *o);
        let line_of = |offset: usize| buf.line_of_offset(offset);
        let label = |offset: usize| {
            let line = buf
                .get_line_range(line_of(offset))
                .expect("marker is in the text");
            String::from_utf8_lossy(&buf.collect_range(offset + 7..line.end))
                .trim()
                .to_owned()
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < marks.len() {
            let (start, mark) = marks[i];
            i += 1;
            if mark != Mark::Start {
                continue;
            }
            let mut base = None;
            let mut mid = None;
            let mut k = i;
            while k < marks.len() {
                let (at, m) = marks[k];
                match m {
                    Mark::Start => break,
                    Mark::Base if mid.is_none() => base = Some(line_of(at)),
                    Mark::Mid if mid.is_none() => mid = Some(line_of(at)),
                    Mark::End if mid.is_some() => {
                        out.push(Conflict {
                            start: line_of(start),
                            base,
                            mid: mid.unwrap(),
                            end: line_of(at),
                            ours_label: label(start),
                            theirs_label: label(at),
                        });
                        i = k + 1;
                        break;
                    }
                    _ => {}
                }
                k += 1;
            }
        }
        Self {
            marker_free_prefix: first,
            conflicts: out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opener_belongs_to_the_stride_where_its_line_starts() {
        for prefix in ["", "ignore an inline <<<<<<< and a short <<<<<<\n"] {
            let bytes = format!("{prefix}<<<<<<< branch\n");
            let at = prefix.len();
            for cut in 1..bytes.len() {
                for range in [0..cut, cut..bytes.len()] {
                    assert_eq!(
                        ConflictIndex::first_opener(bytes.as_bytes(), range.clone()),
                        range.contains(&at).then_some(at)
                    );
                }
            }
        }
    }
}
