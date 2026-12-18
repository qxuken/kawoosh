//! The selection set left at a jump, in the jump's buffer and version.
//! A stale jump keeps its count for the picker but can only land a caret.

use std::ops::Range;
use std::sync::Arc;

use kawoosh_doc::{Bias, Buffer, Edit, Version};
use kawoosh_editor::commands::visual_span;
use kawoosh_editor::{Selection, Selections};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Snapshot {
    live: Option<Arc<Saved>>,
    count: usize,
    conflict: Option<usize>,
    conflict_line: Option<usize>,
    visual: bool,
    linewise: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Saved {
    sels: Selections,
    // In Visual mode the bytes an operator takes extend beyond the two
    // carets. Keep those bounds too, before the text changes.
    spans: Vec<Range<usize>>,
}

impl Snapshot {
    pub(super) fn capture(
        sels: &Selections,
        visual: bool,
        linewise: bool,
        b: &Buffer,
    ) -> Option<Self> {
        if sels.is_empty() || (!visual && sels.len() == 1 && sels.primary().is_empty()) {
            return None;
        }
        let spans = if visual {
            sels.iter().map(|s| visual_span(b, s, linewise)).collect()
        } else {
            Vec::new()
        };
        Some(Self {
            live: Some(Arc::new(Saved {
                sels: sels.clone(),
                spans,
            })),
            count: sels.len(),
            conflict: None,
            conflict_line: None,
            visual,
            linewise,
        })
    }

    pub(super) fn selections(&self) -> Option<&Selections> {
        self.live.as_ref().map(|saved| &saved.sels)
    }

    pub(super) fn matches(&self, sels: &Selections, visual: bool, linewise: bool) -> bool {
        self.visual == visual
            && self.linewise == linewise
            && self
                .selections()
                .is_some_and(|old| old.primary == sels.primary && old.items == sels.items)
    }

    pub(super) fn visual(&self) -> bool {
        self.visual
    }

    pub(super) fn linewise(&self) -> bool {
        self.linewise
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    pub(super) fn stale(&self) -> bool {
        self.live.is_none()
    }

    /// First affected selection in document order, numbered from one.
    /// A lost journal or closed buffer tells us nothing about any one range.
    pub(super) fn conflict(&self) -> Option<usize> {
        self.conflict
    }

    /// Approximate zero-based line at the time the set became stale.
    /// A hint for the picker only. Later edits do not move it.
    pub(super) fn conflict_line(&self) -> Option<usize> {
        self.conflict_line
    }

    pub(super) fn invalidate(&mut self) {
        self.live = None;
    }

    /// Either every selection survives or the whole set needs rebuilding.
    pub(super) fn carry(&mut self, b: &Buffer, from: Version) {
        let Some(live) = &mut self.live else { return };
        if from == b.version() {
            return;
        }
        // The last unterminated line can share a newline with the
        // preceding linewise span. Only the starts need to be ordered.
        let ordered = self.count > 1
            && if self.visual {
                live.spans.is_sorted_by_key(|r| r.start)
            } else {
                live.sels.items.is_sorted_by(|a, b| a.end() <= b.start())
            };
        let Ok(edits) = b.journal().edits_since(from) else {
            self.invalidate();
            return;
        };
        let edits = ordered.then(|| edits.collect::<Vec<_>>());
        let mut batches = edits.as_deref().map(span_transform);
        let mut transform = |r| match &mut batches {
            Some(carry) => carry(r),
            None => replay(b, from, r),
        };
        let saved = Arc::make_mut(live);
        for (i, s) in saved.sels.items.iter_mut().enumerate() {
            let span = saved.spans.get_mut(i);
            let head = s.head;
            if carry_one(s, span, self.linewise, b, &mut transform).is_none() {
                self.conflict = Some(i + 1);
                self.conflict_line = b
                    .journal()
                    .transform_offset(head, from, Bias::Left)
                    .ok()
                    .map(|at| b.line_of(at));
                self.invalidate();
                return;
            }
        }
        // A merge would silently change which ranges the next edit affects.
        saved.sels.normalize();
        if saved.sels.len() != self.count {
            self.invalidate();
        }
    }
}

// Count candidate edits in tests so a slow machine cannot make the
// performance regression test flaky.
#[cfg(test)]
thread_local! {
    static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Each descending run of disjoint edits shares one coordinate space.
/// Walk each run from the back as the selections advance, passing each
/// surviving span to the next run in its new coordinates. Equal starts
/// split runs so we catch an insertion on a caret shifted by a deletion.
fn span_transform(edits: &[&Edit]) -> impl FnMut(Range<usize>) -> Option<Range<usize>> {
    let mut batches: Vec<_> = edits
        .chunk_by(|a, b| b.range.end <= a.range.start && b.range.start < a.range.start)
        .map(|batch| (batch, 0isize))
        .collect();
    move |mut r| {
        for (batch, delta) in &mut batches {
            while let Some((e, rest)) = batch.split_last() {
                #[cfg(test)]
                VISITS.set(VISITS.get() + 1);
                if e.invalidates(&r) || (r.is_empty() && e.range.start == r.start) {
                    return None;
                }
                if e.range.end > r.start {
                    break;
                }
                *delta += e.new_len as isize - e.removed() as isize;
                *batch = rest;
            }
            r = r.start.checked_add_signed(*delta)?..r.end.checked_add_signed(*delta)?;
        }
        Some(r)
    }
}

fn replay(b: &Buffer, from: Version, r: Range<usize>) -> Option<Range<usize>> {
    if !r.is_empty() {
        return b.journal().transform_range(r, from).ok();
    }
    // A caret has no interior. An insertion right on it would leave
    // two equally plausible places to type.
    let mut at = r.start;
    for edit in b.journal().edits_since(from).ok()? {
        if edit.range.start == at || edit.range.contains(&at) {
            return None;
        }
        at = edit.transform_offset(at, Bias::Left);
    }
    Some(at..at)
}

fn carry_one(
    s: &mut Selection,
    visual: Option<&mut Range<usize>>,
    linewise: bool,
    b: &Buffer,
    transform: impl FnOnce(Range<usize>) -> Option<Range<usize>>,
) -> Option<()> {
    let before = visual.as_deref().cloned().unwrap_or_else(|| s.range());
    let after = transform(before.clone())?;
    // The entire span survived intact, so both carets keep their offsets
    // within it, including the direction of a reversed selection.
    let moved = |at| after.start + (at - before.start);
    *s = Selection::new(moved(s.anchor), moved(s.head));
    if b.floor_char(s.anchor) != s.anchor || b.floor_char(s.head) != s.head {
        return None;
    }
    if let Some(span) = visual {
        // An edit outside the span might still join a line or extend its
        // last grapheme. The next operator must take exactly the same bytes.
        if visual_span(b, s, linewise) != after {
            return None;
        }
        *span = after;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_edits_match_journal_replay_for_carets_and_ranges_at_every_edge() {
        let mut b = Buffer::new("test", "0123456789abcdef");
        let from = b.version();
        let len = b.len();
        b.replace_many(&[
            (0..2, ""),
            (2..3, "abc"),
            (6..6, "++"),
            (9..12, "x"),
            (16..16, "!"),
        ]);
        check_replay(&b, from, len);
        b.replace_many(&[(1..1, "!"), (4..5, ""), (10..11, "abc"), (15..15, "!!")]);
        check_replay(&b, from, len);
    }

    fn check_replay(b: &Buffer, from: Version, len: usize) {
        let edits: Vec<_> = b.journal().edits_since(from).unwrap().collect();
        for width in 0..=len {
            let mut batch = span_transform(&edits);
            for start in 0..=len - width {
                let r = start..start + width;
                assert_eq!(batch(r.clone()), replay(b, from, r.clone()), "{r:?}");
            }
        }
    }

    #[test]
    fn edits_at_the_same_start_split_batches_for_a_caret_shifted_by_deletion() {
        let mut b = Buffer::new("test", "abcd");
        let from = b.version();
        b.replace(1..2, "");
        b.replace(1..1, "x");
        let edits: Vec<_> = b.journal().edits_since(from).unwrap().collect();
        let mut transform = span_transform(&edits);
        assert_eq!(transform(2..2), None);
    }

    #[test]
    fn two_large_batches_carry_every_visual_selection_in_one_snapshot() {
        const N: usize = 20_000;
        let mut b = Buffer::new("test", &"foo bar\n".repeat(N));
        let selections = |stride| Selections {
            items: (0..N)
                .map(|i| Selection::new(i * stride + 2, i * stride))
                .collect(),
            primary: N / 2,
        };
        let mut saved = Snapshot::capture(&selections(8), true, false, &b).unwrap();
        let from = b.version();
        for stride in [8, 9] {
            let edits: Vec<_> = (0..N)
                .map(|i| {
                    let at = i * stride + 4;
                    (at..at, "X")
                })
                .collect();
            b.replace_many(&edits);
        }
        VISITS.set(0);
        saved.carry(&b, from);
        assert!(saved.matches(&selections(10), true, false));
        // Each batch advances past each edit once, and inspects at
        // most one more edit for each selection. Zero means we fell
        // back to replaying the entire journal for each selection.
        assert!((N..=4 * N).contains(&VISITS.get()), "{}", VISITS.get());
    }

    #[test]
    fn shared_newline_at_eof_keeps_the_linewise_batch_ordered() {
        let mut b = Buffer::new("test", "prefix\na\nb");
        let from = b.version();
        let selections = Selections {
            items: vec![Selection::point(7), Selection::point(9)],
            primary: 0,
        };
        let mut saved = Snapshot::capture(&selections, true, true, &b).unwrap();
        b.replace_many(&[(0..0, "!"), (3..3, "!")]);
        VISITS.set(0);
        saved.carry(&b, from);
        assert_eq!(
            saved.selections().unwrap().items,
            [Selection::point(9), Selection::point(11)]
        );
        assert_eq!(VISITS.get(), 2);
    }

    #[test]
    fn only_a_single_caret_needs_no_snapshot() {
        let b = Buffer::new("test", "abcd");
        assert!(Snapshot::capture(&Selections::default(), false, false, &b).is_none());
        let sels = Selections::single(Selection::new(3, 1));
        let saved = Snapshot::capture(&sels, false, false, &b).unwrap();
        assert!(saved.matches(&sels, false, false));
        assert!(!saved.matches(&Selections::single(Selection::new(1, 3)), false, false));
    }

    #[test]
    fn edits_around_and_between_ranges_keep_direction_and_primary() {
        let mut b = Buffer::new("test", "a11b22c");
        let from = b.version();
        let sels = Selections {
            items: vec![
                Selection::new(1, 3),
                Selection::new(6, 4),
                Selection::point(7),
            ],
            primary: 1,
        };
        let saved = Snapshot::capture(&sels, false, false, &b).unwrap();
        let mut rotated = sels.clone();
        rotated.rotate(1);
        assert!(!saved.matches(&rotated, false, false));
        let mut preview = saved.clone();
        b.replace(6..6, "!");
        b.replace(4..4, "++");
        b.replace(0..0, "λ");
        preview.carry(&b, from);
        assert_eq!(
            preview.selections(),
            Some(&Selections {
                items: vec![
                    Selection::new(3, 5),
                    Selection::new(10, 8),
                    Selection::point(12)
                ],
                primary: 1,
            })
        );
        assert!(saved.matches(&sels, false, false));
    }

    #[test]
    fn one_disturbed_range_disarms_the_set_even_if_text_returns() {
        let sels = Selections {
            items: vec![Selection::new(0, 2), Selection::new(3, 5)],
            primary: 0,
        };
        for edits in [vec![(3..5, "22")], vec![(4..4, "x"), (4..5, "")]] {
            let mut b = Buffer::new("test", "11 22");
            let from = b.version();
            let mut saved = Snapshot::capture(&sels, false, false, &b).unwrap();
            for (range, text) in edits {
                b.replace(range, text);
            }
            saved.carry(&b, from);
            assert!(saved.stale());
            assert_eq!(saved.count(), 2);
            assert_eq!(saved.conflict(), Some(2));
            assert!(saved.selections().is_none());
        }
    }

    #[test]
    fn first_conflict_in_document_order_keeps_only_a_line_hint() {
        let mut b = Buffer::new("test", "a\nb\nc\n");
        let from = b.version();
        let sels = Selections {
            items: vec![
                Selection::point(0),
                Selection::point(2),
                Selection::point(4),
            ],
            primary: 0,
        };
        let mut saved = Snapshot::capture(&sels, true, false, &b).unwrap();
        // The third range is overwritten first. The second shifts down
        // one line and then fails its final grapheme check.
        b.replace(4..5, "d");
        b.replace_many(&[(0..0, "intro\n"), (3..3, "\u{301}"), (6..6, "end")]);
        saved.carry(&b, from);
        assert!(saved.stale());
        assert_eq!(saved.conflict(), Some(2));
        assert_eq!(saved.conflict_line(), Some(2));
        assert!(saved.selections().is_none());
    }

    #[test]
    fn insertion_at_a_caret_or_removing_the_gap_cannot_merge_carets() {
        for edit in [1..1, 1..3, 0..2] {
            let mut b = Buffer::new("test", "abcd");
            let from = b.version();
            let mut saved = Snapshot::capture(
                &Selections {
                    items: vec![Selection::point(1), Selection::point(3)],
                    primary: 1,
                },
                false,
                false,
                &b,
            )
            .unwrap();
            let text = if edit.is_empty() { "x" } else { "" };
            b.replace(edit, text);
            saved.carry(&b, from);
            assert!(saved.stale());
            assert_eq!(saved.count(), 2);
        }
    }

    #[test]
    fn a_new_grapheme_across_a_boundary_disarms_the_set() {
        let mut b = Buffer::new("test", "ab");
        let from = b.version();
        let mut saved =
            Snapshot::capture(&Selections::single(Selection::new(0, 1)), false, false, &b).unwrap();
        b.replace(1..1, "\u{301}");
        saved.carry(&b, from);
        assert!(saved.stale());
    }

    #[test]
    fn a_reset_cannot_restore_even_identical_text() {
        let mut b = Buffer::new("test", "abcd");
        let from = b.version();
        let mut saved =
            Snapshot::capture(&Selections::single(Selection::new(3, 1)), false, false, &b).unwrap();
        b.set_text("abcd");
        saved.carry(&b, from);
        assert!(saved.stale());
        assert_eq!(saved.count(), 1);
        assert_eq!(saved.conflict(), None);
        assert_eq!(saved.conflict_line(), None);
    }

    #[test]
    fn visual_includes_the_last_character_even_for_a_single_point() {
        for sel in [
            Selection::new(1, 2),
            Selection::new(2, 1),
            Selection::point(2),
        ] {
            let mut b = Buffer::new("test", "a25b");
            let sels = Selections::single(sel);
            let mut saved = Snapshot::capture(&sels, true, false, &b).unwrap();
            assert!(saved.visual() && !saved.linewise());
            assert!(!saved.matches(&sels, false, false));
            let from = b.version();
            b.replace(2..3, "7");
            saved.carry(&b, from);
            assert!(saved.stale());
        }
    }

    #[test]
    fn visual_tracks_the_whole_last_grapheme_across_multiple_carries() {
        let mut b = Buffer::new("test", "aλb");
        let sels = Selections::single(Selection::point(1));
        let mut saved = Snapshot::capture(&sels, true, false, &b).unwrap();
        let from = b.version();
        b.replace(1..1, "xy");
        saved.carry(&b, from);
        assert_eq!(saved.selections().unwrap().primary(), Selection::point(3));
        let from = b.version();
        b.replace(5..5, "\u{301}");
        saved.carry(&b, from);
        assert!(saved.stale());
    }

    #[test]
    fn linewise_keeps_whole_lines_and_refuses_a_changed_extent() {
        for (text, stale) in [("prefix\n", false), ("prefix", true)] {
            let mut b = Buffer::new("test", "a\nxyz\nb");
            let sels = Selections::single(Selection::point(3));
            let mut saved = Snapshot::capture(&sels, true, true, &b).unwrap();
            assert!(saved.visual() && saved.linewise());
            assert!(!saved.matches(&sels, true, false));
            let from = b.version();
            b.replace(2..2, text);
            saved.carry(&b, from);
            assert_eq!(saved.stale(), stale);
            if !stale {
                assert_eq!(
                    saved.selections().unwrap().primary(),
                    Selection::point(3 + text.len())
                );
            }
        }
    }
}
