//! The selection set left at a jump, in the jump's buffer and version.
//! A stale jump keeps its count for the picker but can only land a caret.

use std::ops::Range;
use std::sync::Arc;

use kawoosh_doc::{Bias, Buffer, Version};
use kawoosh_editor::commands::visual_span;
use kawoosh_editor::{Selection, Selections};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Snapshot {
    live: Option<Arc<Saved>>,
    count: usize,
    conflict: Option<usize>,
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

    pub(super) fn invalidate(&mut self) {
        self.live = None;
    }

    /// Either every selection survives or the whole set needs rebuilding.
    pub(super) fn carry(&mut self, b: &Buffer, from: Version) {
        let Some(live) = &mut self.live else { return };
        if from == b.version() {
            return;
        }
        let ordered = self.count > 1
            && if self.visual {
                live.spans.is_sorted_by(|a, b| a.end <= b.start)
            } else {
                live.sels.items.is_sorted_by(|a, b| a.end() <= b.start())
            };
        let Some(mut transform) = span_transform(b, from, ordered) else {
            self.invalidate();
            return;
        };
        let saved = Arc::make_mut(live);
        for (i, s) in saved.sels.items.iter_mut().enumerate() {
            let span = saved.spans.get_mut(i);
            if carry_one(s, span, self.linewise, b, &mut transform).is_none() {
                self.conflict = Some(i + 1);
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

/// A replace_many records disjoint edits back to front. In reverse they
/// share the selections' original coordinates, so one walk suffices for
/// the whole set. Equal starts can hide an insertion on a shifted caret.
fn span_transform(
    b: &Buffer,
    from: Version,
    ordered: bool,
) -> Option<impl FnMut(Range<usize>) -> Option<Range<usize>>> {
    let journal = b.journal();
    let mut edits = journal.edits_since(from).ok()?.rev().peekable();
    let bulk = ordered
        && journal
            .edits_since(from)
            .ok()?
            .is_sorted_by(|a, b| b.range.end <= a.range.start && b.range.start < a.range.start);
    let mut delta = 0isize;
    Some(move |r: Range<usize>| {
        if bulk {
            while let Some(e) = edits.peek() {
                if e.invalidates(&r) || (r.is_empty() && e.range.start == r.start) {
                    return None;
                }
                if e.range.end > r.start {
                    break;
                }
                delta += e.new_len as isize - e.removed() as isize;
                edits.next();
            }
            return Some(r.start.checked_add_signed(delta)?..r.end.checked_add_signed(delta)?);
        }
        if !r.is_empty() {
            return journal.transform_range(r, from).ok();
        }
        // A caret has no interior. An insertion right on it would leave
        // two equally plausible places to type.
        let mut at = r.start;
        for edit in journal.edits_since(from).ok()? {
            if edit.range.start == at || edit.range.contains(&at) {
                return None;
            }
            at = edit.transform_offset(at, Bias::Left);
        }
        Some(at..at)
    })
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
        let mut replay = span_transform(&b, from, false).unwrap();
        for width in 0..=len {
            let mut batch = span_transform(&b, from, true).unwrap();
            for start in 0..=len - width {
                let r = start..start + width;
                assert_eq!(batch(r.clone()), replay(r.clone()), "{r:?}");
            }
        }
    }

    #[test]
    fn edits_at_the_same_start_need_replay_for_a_caret_shifted_by_deletion() {
        let mut b = Buffer::new("test", "abcd");
        let from = b.version();
        b.replace(1..2, "");
        b.replace(1..1, "x");
        let mut transform = span_transform(&b, from, true).unwrap();
        assert_eq!(transform(2..2), None);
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
