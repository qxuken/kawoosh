//! Plan every batch against one immutable snapshot, then mutate once.
//! Protocol ranges address Unicode scalars. Keyboard ranges address
//! graphemes. All resulting carets address graphemes.
use crate::{Editor, Selection, Selections, ViewId, commands};
use kawoosh_doc::{Buffer, BufferId, Move};
use std::ops::Range;

struct Edit<'a> {
    index: usize,
    range: Range<usize>,
    text: &'a str,
    moves: &'a [Move],
}

enum Placement<'a> {
    Carry,
    Keyboard(ViewId, &'a dyn Fn(usize, usize) -> Selection),
}

fn normalize(buf: &Buffer, edits: &mut [Edit<'_>], floor: fn(&Buffer, usize) -> usize) {
    for e in edits.iter_mut() {
        let start = floor(buf, e.range.start);
        let end = floor(buf, e.range.end).max(start);
        if e.range != (start..end) {
            e.range = start..end;
            e.moves = &[];
        }
    }
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    // Consume each byte once. Keep a slot even for fully covered
    // ranges, so a caller can still place its caret or inserted text.
    let mut end = 0;
    for e in edits {
        if e.range.start < end {
            e.range = end..e.range.end.max(end);
            e.moves = &[];
        }
        end = e.range.end;
    }
}

fn external<'a>(buf: &Buffer, input: &'a [(Range<usize>, String)]) -> (Vec<Edit<'a>>, Vec<usize>) {
    let mut edits = input
        .iter()
        .enumerate()
        .map(|(index, (r, text))| Edit {
            index,
            range: r.clone(),
            text,
            moves: &[],
        })
        .collect::<Vec<_>>();
    normalize(buf, &mut edits, Buffer::floor_byte);
    let mut starts = vec![0; edits.len()];
    let mut delta = 0isize;
    for e in &edits {
        starts[e.index] = e.range.start.saturating_add_signed(delta);
        delta += e.text.len() as isize - e.range.len() as isize;
    }
    (edits, starts)
}

impl Editor {
    /// Edits made outside any command — a server's rename, a format, a
    /// code action's — applied to `id` at once, ascending and disjoint
    /// in the text as it is, as one undo node when no checkpoint is
    /// open (inside a typing session they join it), every view's
    /// selections carried through them. False for a read-only buffer,
    /// one that is not there, or nothing to apply.
    pub fn apply_edits(&mut self, id: BufferId, edits: &[(Range<usize>, String)]) -> bool {
        self.apply_edits_at(id, edits).is_some()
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
        let (plan, starts) = external(buf, edits);
        self.apply_batch(id, &plan, Placement::Carry)?;
        Some(starts)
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
        let (whole, starts) = external(buf, edits);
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
        let edits = edits
            .into_iter()
            .map(|(i, r, t)| (i, r, t, Vec::new()))
            .collect();
        self.edit_each_moving(view, edits, after);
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
        let id = self.views[view].buffer;
        if self.buffers[id].read_only {
            self.message = "buffer is read-only".into();
            return;
        }
        // Commands used to apply edits descending. Preserve that tie
        // order for multiple insertions at the same position.
        let mut plan = edits
            .iter()
            .rev()
            .map(|(i, r, text, moves)| Edit {
                index: *i,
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
            Placement::Keyboard(view, _) => Some(view),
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
        let mut shape = None;
        for (vid, v) in self.views.iter_mut().filter(|(_, v)| v.buffer == id) {
            if let Placement::Keyboard(view, after) = placement
                && vid == view
            {
                place(&mut v.sels, edits, after);
                v.sels.snap_to(buf);
            } else {
                let shape = shape.get_or_insert_with(|| {
                    refs.iter()
                        .map(|(r, t)| (r.clone(), t.len()))
                        .collect::<Vec<_>>()
                });
                let carry = |at| commands::carried(at, shape);
                v.sels
                    .map(|s| Selection::new(carry(s.anchor), carry(s.head)));
                v.sels.snap_to(buf);
                v.sels.normalize();
                if let Some((_, at)) = v.drawn_caret.filter(|(b, _)| *b == id) {
                    v.drawn_caret = Some((id, buf.floor_char(carry(at))));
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
    let untouched: Vec<_> = edited
        .iter()
        .enumerate()
        .filter_map(|(i, yes)| (!yes).then_some(i))
        .collect();
    // Walk backwards so a selection with several edits lands at its
    // leftmost one. Its offset includes only edits earlier in the text.
    let mut delta: isize = edits
        .iter()
        .map(|e| e.text.len() as isize - e.range.len() as isize)
        .sum();
    for e in edits.iter().rev() {
        let edit = kawoosh_doc::Edit {
            range: e.range.clone(),
            new_len: e.text.len(),
        };
        for &i in &untouched {
            let s = &mut items[i];
            *s = Selection::new(
                edit.transform_offset(s.anchor, kawoosh_doc::Bias::Left),
                edit.transform_offset(s.head, kawoosh_doc::Bias::Left),
            );
        }
        delta -= e.text.len() as isize - e.range.len() as isize;
        let s = after(e.range.start, e.text.len());
        let placed = Selection::new(
            s.anchor.saturating_add_signed(delta),
            s.head.saturating_add_signed(delta),
        );
        if let Some(item) = items.get_mut(e.index) {
            *item = placed;
        } else {
            items.push(placed);
        }
    }
    sels.items = items;
}
