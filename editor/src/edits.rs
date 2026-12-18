//! Plan every batch against one immutable snapshot, then mutate once.
//! Protocol ranges address Unicode scalars. Keyboard ranges address
//! graphemes. All resulting carets address graphemes.
use crate::{Editor, Selection, Selections, ViewId};
use kawoosh_doc::{Bias, Buffer, BufferId, Move};
use std::ops::Range;

struct Edit<'a> {
    index: usize,
    /// Start of the replacement in the final text.
    new_start: usize,
    range: Range<usize>,
    text: &'a str,
    moves: &'a [Move],
}

enum Placement<'a> {
    Carry,
    Substitute(ViewId),
    Keyboard(ViewId, &'a dyn Fn(usize, usize) -> Selection),
}

fn normalize(buf: &Buffer, edits: &mut [Edit<'_>], floor: fn(&Buffer, usize) -> usize) {
    for e in edits.iter_mut() {
        let start = floor(buf, e.range.start);
        let end = if e.range.is_empty() {
            start
        } else {
            floor(buf, e.range.end).max(start)
        };
        if e.range != (start..end) {
            e.range = start..end;
            e.moves = &[];
        }
    }
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    // Consume each byte once. Keep a slot even for fully covered
    // ranges, so a caller can still place its caret or inserted text.
    let mut end = 0;
    let mut next = 0;
    for e in edits {
        if e.range.start < end {
            e.range = end..e.range.end.max(end);
            e.moves = &[];
        }
        e.new_start = next + (e.range.start - end);
        next = e.new_start + e.text.len();
        end = e.range.end;
    }
}

fn external<'a>(buf: &Buffer, input: &'a [(Range<usize>, String)]) -> Vec<Edit<'a>> {
    let mut edits = input
        .iter()
        .enumerate()
        .map(|(index, (r, text))| Edit {
            index,
            new_start: 0,
            range: r.clone(),
            text,
            moves: &[],
        })
        .collect::<Vec<_>>();
    normalize(buf, &mut edits, Buffer::floor_byte);
    edits
}

fn starts(edits: &[Edit<'_>]) -> Vec<usize> {
    let mut starts = vec![0; edits.len()];
    for e in edits {
        starts[e.index] = e.new_start;
    }
    starts
}

/// Selections are sorted. Advance through the batch once per view.
/// A drawn caret or an out-of-order endpoint can still seek directly.
fn offsets<'a>(edits: &'a [Edit<'_>], bias: Bias) -> impl FnMut(usize) -> usize + 'a {
    let mut i = 0;
    move |at| {
        let before =
            |e: &Edit<'_>| e.range.start < at || (e.range.start == at && bias == Bias::Right);
        if i > 0 && !before(&edits[i - 1]) {
            i = edits.partition_point(before);
        } else {
            while i < edits.len() && before(&edits[i]) {
                i += 1;
            }
        }
        if i == 0 {
            return at;
        }
        let e = &edits[i - 1];
        if at >= e.range.end {
            e.new_start + e.text.len() + (at - e.range.end)
        } else if bias == Bias::Left && i > 1 && edits[i - 2].range.start == e.range.start {
            // Collapsing to the left also precedes any insertions at
            // the start of this replacement.
            let first = edits[..i].partition_point(|x| x.range.start < e.range.start);
            edits[first].new_start
        } else {
            e.new_start
        }
    }
}

impl Editor {
    /// Edits made outside any command — a server's rename, a format, a
    /// code action's — applied to `id` at once, ascending and disjoint
    /// in the text as it is, as one undo node when no checkpoint is
    /// open (inside a typing session they join it), every view's
    /// selections carried through them. False for a read-only buffer,
    /// one that is not there, or nothing to apply.
    pub fn apply_edits(&mut self, id: BufferId, edits: &[(Range<usize>, String)]) -> bool {
        let Some(buf) = self.buffers.get(id) else {
            return false;
        };
        if buf.read_only || edits.is_empty() {
            return false;
        }
        self.apply_batch(id, &external(buf, edits), Placement::Carry)
            .is_some()
    }

    pub(crate) fn apply_substitutions(
        &mut self,
        view: ViewId,
        edits: &[(Range<usize>, String)],
    ) -> bool {
        let id = self.views[view].buffer;
        let plan = external(&self.buffers[id], edits);
        self.apply_batch(id, &plan, Placement::Substitute(view))
            .is_some()
    }

    /// [`Editor::apply_edits`], answering where each edit's text starts
    /// in the text they leave, in the order given — what a caret put
    /// into an edit's text is placed by. An edit that changes nothing
    /// (an empty range, no text) is no change, though it has its place.
    /// None when nothing was applied: a read-only buffer, one that is
    /// not there, a refusal; edits that all change nothing apply nothing
    /// and still answer.
    pub fn apply_edits_at(
        &mut self,
        id: BufferId,
        edits: &[(Range<usize>, String)],
    ) -> Option<Vec<usize>> {
        let buf = self.buffers.get(id)?;
        if buf.read_only || edits.is_empty() {
            return None;
        }
        let plan = external(buf, edits);
        self.apply_batch(id, &plan, Placement::Carry)?;
        Some(starts(&plan))
    }

    /// [`Editor::apply_edits_at`] with each edit made only where its
    /// text differs from what it replaces, a token at a time
    /// (`kawoosh_doc::line_diff::token_edits`): what a node action's
    /// rewrite keeps keeps its highlight, marks and carets — a list
    /// split onto its lines changes the space between its items, and
    /// the strings in it keep their colour while the parse catches up.
    /// The starts answered are each given edit's, as if made whole.
    pub fn apply_edits_diffed_at(
        &mut self,
        id: BufferId,
        edits: &[(Range<usize>, String)],
    ) -> Option<Vec<usize>> {
        let buf = self.buffers.get(id)?;
        if buf.read_only || edits.is_empty() {
            return None;
        }
        let whole = external(buf, edits);
        let starts = starts(&whole);
        let mut fine = Vec::new();
        for e in whole {
            let old = buf.slice(e.range.clone());
            fine.extend(
                kawoosh_doc::line_diff::token_edits(&old, e.text)
                    .into_iter()
                    .map(|(r, t)| (e.range.start + r.start..e.range.start + r.end, t)),
            );
        }
        if !fine.is_empty() {
            self.apply_edits_at(id, &fine)?;
        }
        Some(starts)
    }

    /// Applies one replacement per selection index `(i, range, text)`,
    /// back to front so earlier offsets stay valid, then places caret
    /// `i` where `after(new_start, inserted_len)` says.
    pub fn edit_each(
        &mut self,
        view: ViewId,
        edits: Vec<(usize, std::ops::Range<usize>, String)>,
        after: impl Fn(usize, usize) -> Selection,
    ) {
        self.keyboard_batch(
            view,
            edits.iter().map(|(i, r, t)| (*i, r, t.as_str(), &[][..])),
            after,
        );
    }

    /// [`Self::edit_each`] with what each replacement moved
    /// ([`kawoosh_doc::Move`]): the text it put back elsewhere keeps its
    /// runs — a line moved keeps its colours (`<A-j>`).
    #[allow(clippy::type_complexity)]
    pub fn edit_each_moving(
        &mut self,
        view: ViewId,
        edits: Vec<(
            usize,
            std::ops::Range<usize>,
            String,
            Vec<kawoosh_doc::Move>,
        )>,
        after: impl Fn(usize, usize) -> Selection,
    ) {
        self.keyboard_batch(
            view,
            edits
                .iter()
                .map(|(i, r, t, moves)| (*i, r, t.as_str(), moves.as_slice())),
            after,
        );
    }

    /// Borrow the command's replacements directly. Plain typing and
    /// indentation have no moves to allocate or copy into the batch.
    fn keyboard_batch<'a>(
        &mut self,
        view: ViewId,
        edits: impl DoubleEndedIterator<Item = (usize, &'a Range<usize>, &'a str, &'a [Move])>,
        after: impl Fn(usize, usize) -> Selection,
    ) {
        let id = self.views[view].buffer;
        if self.buffers[id].read_only {
            self.message = "buffer is read-only".into();
            return;
        }
        // Preserve descending tie order at equal insertion points.
        let mut plan = edits
            .rev()
            .map(|(index, r, text, moves)| Edit {
                index,
                new_start: 0,
                range: r.clone(),
                text,
                moves,
            })
            .collect::<Vec<_>>();
        normalize(&self.buffers[id], &mut plan, Buffer::floor_char);
        self.apply_batch(id, &plan, Placement::Keyboard(view, &after));
    }

    fn apply_batch(
        &mut self,
        id: BufferId,
        edits: &[Edit<'_>],
        placement: Placement<'_>,
    ) -> Option<()> {
        let refs: Vec<_> = edits
            .iter()
            .filter(|e| !e.range.is_empty() || !e.text.is_empty())
            .map(|e| (e.range.clone(), e.text))
            .collect();
        if refs.is_empty() && matches!(placement, Placement::Carry) {
            return Some(());
        }
        if let Some(why) = self.multi_refuses(id, &refs) {
            self.message = why;
            return None;
        }
        let active = match placement {
            Placement::Carry => None,
            Placement::Keyboard(view, _) | Placement::Substitute(view) => Some(view),
        };
        let own = self.begin_checkpoint(id, active);
        let buf = &mut self.buffers[id];
        if edits.iter().any(|e| !e.moves.is_empty()) {
            let moving: Vec<_> = edits
                .iter()
                .map(|e| (e.range.clone(), e.text, e.moves))
                .collect();
            buf.replace_many_moving(&moving);
        } else if !refs.is_empty() {
            buf.replace_many(&refs);
        }
        for (vid, v) in self.views.iter_mut().filter(|(_, v)| v.buffer == id) {
            v.placed_by_edit = (active == Some(vid)).then_some((id, buf.version()));
            match placement {
                Placement::Keyboard(view, after) if vid == view => {
                    place(&mut v.sels, edits, after);
                    v.sels.snap_to(buf);
                }
                Placement::Substitute(view) if vid == view => {
                    // One caret goes to the last changed line. Multiple
                    // carets keep the starts of their replacements.
                    if v.sels.len() == 1 {
                        let at = edits.last().unwrap().new_start;
                        v.sels = Selections::single(Selection::point(
                            buf.line_range(buf.line_of(at)).start,
                        ));
                    } else {
                        let mut carry = offsets(edits, Bias::Left);
                        v.sels
                            .map(|s| Selection::point(buf.floor_char(carry(s.start()))));
                    }
                }
                _ => {
                    let mut carry = offsets(edits, Bias::Right);
                    v.sels
                        .map(|s| s.map_offsets(|at| buf.floor_char(carry(at))));
                    if let Some((_, at)) = v.drawn_caret.filter(|(b, _)| *b == id) {
                        v.drawn_caret = Some((id, buf.floor_char(carry(at))));
                    }
                }
            }
            v.goal_col = None;
        }
        self.sync_multis();
        if own {
            self.settle_checkpoint(id);
        }
        if matches!(placement, Placement::Carry) {
            self.edited = true;
        }
        Some(())
    }
}

fn place(sels: &mut Selections, edits: &[Edit<'_>], after: &dyn Fn(usize, usize) -> Selection) {
    let mut items = std::mem::take(&mut sels.items);
    // Selections without an edit of their own move with the text;
    // one with an edit is where `after` puts it.
    let mut edited = vec![false; items.len()];
    for Edit { index: i, .. } in edits {
        if let Some(e) = edited.get_mut(*i) {
            *e = true;
        }
    }
    let mut carry = offsets(edits, Bias::Left);
    for (s, changed) in items.iter_mut().zip(edited) {
        if !changed {
            *s = s.map_offsets(&mut carry);
        }
    }
    // A selection with several edits lands at its leftmost one.
    for e in edits.iter().rev() {
        let delta = e.new_start as isize - e.range.start as isize;
        let placed =
            after(e.range.start, e.text.len()).map_offsets(|at| at.saturating_add_signed(delta));
        if let Some(item) = items.get_mut(e.index) {
            *item = placed;
        } else {
            items.push(placed);
        }
    }
    sels.items = items;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_offsets_match_individual_transforms_at_both_edges() {
        let buf = Buffer::new("offsets", "0123456789");
        let input = [
            (7..7, "end".into()),
            (1..1, "abc".into()),
            (1..1, "b".into()),
            (1..5, "x".into()),
            (4..7, String::new()),
            (8..9, "tail".into()),
        ];
        let plan = external(&buf, &input);
        let shape: Vec<_> = plan
            .iter()
            .map(|e| (e.range.clone(), e.text.len()))
            .collect();
        let mut left = offsets(&plan, Bias::Left);
        let mut right = offsets(&plan, Bias::Right);
        for pos in (0..=buf.len()).chain((0..=buf.len()).rev()) {
            let expected = plan.iter().rev().fold(pos, |at, e| {
                kawoosh_doc::Edit {
                    range: e.range.clone(),
                    new_len: e.text.len(),
                }
                .transform_offset(at, Bias::Left)
            });
            assert_eq!(left(pos), expected, "left at {pos}");
            assert_eq!(
                right(pos),
                crate::commands::carried(pos, &shape),
                "right at {pos}"
            );
        }
    }
}
