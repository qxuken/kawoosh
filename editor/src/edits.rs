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
    Carry(Option<ViewId>),
    Substitute(ViewId),
    Typing(ViewId, &'a dyn Fn(usize, usize) -> Selection),
    Keyboard(ViewId, Keyboard<'a>),
}

enum Keyboard<'a> {
    Each(&'a dyn Fn(usize, usize) -> Selection),
    Planned(Selections),
}

// Preserve exact typing positions within joined graphemes, except
// between CR and LF, which are a single indivisible line ending.
fn normalize_breaks(buf: &Buffer, sites: &mut Selections) {
    let snap = |at: usize| {
        if at > 0 && buf.byte_at(at) == Some(b'\n') && buf.byte_at(at - 1) == Some(b'\r') {
            at - 1
        } else {
            at
        }
    };
    for site in &mut sites.items {
        *site = if site.anchor == site.head {
            Selection::point(snap(site.head))
        } else {
            Selection {
                anchor: snap(site.anchor),
                head: snap(site.head),
            }
        };
    }
}

// A plugin may split coincident streams, and a neighboring erase can
// shorten them. Neither may back up into the preceding stream's text.
fn clamp_stream_starts(starts: &mut [usize], sites: &Selections) {
    if let Some(start) = starts.first_mut() {
        *start = (*start).min(sites.items[0].head);
    }
    for (start, pair) in starts.iter_mut().skip(1).zip(sites.items.windows(2)) {
        *start = (*start).max(pair[0].head).min(pair[1].head);
    }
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
        self.apply_carrying(id, edits, None)
    }

    /// Only a selection-preserving command can claim an initiating
    /// view. Background edits have to protect every Visual selection.
    pub(crate) fn apply_carrying(
        &mut self,
        id: BufferId,
        edits: &[(Range<usize>, String)],
        active: Option<ViewId>,
    ) -> bool {
        let Some(buf) = self.buffers.get(id) else {
            return false;
        };
        if buf.read_only || edits.is_empty() {
            return false;
        }
        self.apply_batch(id, &external(buf, edits), Placement::Carry(active))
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
        self.apply_batch(id, &plan, Placement::Carry(None))?;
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

    pub(super) fn live_sites(&self, view: ViewId) -> Option<&crate::ChangeSites> {
        let v = &self.views[view];
        v.change_sites.as_ref().filter(|change| {
            v.buffer == change.buffer
                && self.buffers[v.buffer].version() == change.version
                && v.sels == change.collapsed
        })
    }

    /// Insertion points before coincident carets are merged for display.
    pub fn typing_sites(&self, view: ViewId) -> &Selections {
        self.live_sites(view)
            .map_or(&self.views[view].sels, |c| &c.sites)
    }

    /// Before the first insertion, remember where each typing stream
    /// starts. The next scalar can join a grapheme on either side.
    pub(crate) fn begin_typing_sites(&mut self, view: ViewId) {
        if self.mode(view) == crate::Mode::Insert && self.live_sites(view).is_none() {
            self.views[view].change_sites = None;
            // Normal searches may leave a scalar hit inside a grapheme.
            // Only the sites of an ongoing edit may stay inside it.
            let mut sites = self.views[view].sels.clone();
            sites.snap_to(self.buffer_of(view));
            self.set_typing_sites(view, sites, true);
        }
    }

    /// A typing plugin can leave several insertion points at the same
    /// position, for example after removing adjacent pairs.
    pub fn place_typing_sites(&mut self, view: ViewId, sites: Selections) {
        self.set_typing_sites(view, sites, false);
    }

    // A change can join either neighbor on the *next* keystroke, even
    // when the deletion alone left distinct grapheme boundaries.
    pub(crate) fn set_typing_sites(
        &mut self,
        view: ViewId,
        mut sites: Selections,
        starting_change: bool,
    ) {
        let v = &mut self.views[view];
        let buf = &self.buffers[v.buffer];
        let previous = v
            .change_sites
            .take()
            .filter(|c| c.buffer == v.buffer && c.starts.len() == sites.len());
        // A plugin can return carets in arbitrary order. Keep equal sites
        // distinct and stable, including the primary and stream boundaries.
        if !sites.items.is_sorted_by_key(|s| s.head) {
            let mut order: Vec<_> = (0..sites.len()).collect();
            order.sort_by_key(|&i| sites.items[i].head);
            sites.primary = order.iter().position(|&i| i == sites.primary).unwrap();
            sites.items = order.iter().map(|&i| sites.items[i]).collect();
            // The old stream starts already follow document order. The
            // permutation describes only the plugin's new caret list.
        }
        normalize_breaks(buf, &mut sites);
        let mut visible = sites.clone();
        visible.snap_to(buf);
        v.place_selections(visible);
        if (starting_change || previous.is_some() || sites != v.sels)
            && v.mode == crate::Mode::Insert
        {
            v.change_sites = Some(crate::ChangeSites {
                buffer: v.buffer,
                version: buf.version(),
                collapsed: v.sels.clone(),
                starts: previous.map_or_else(
                    || sites.iter().map(|s| s.head).collect(),
                    |mut c| {
                        clamp_stream_starts(&mut c.starts, &sites);
                        c.starts
                    },
                ),
                sites,
            });
        }
    }

    /// Only these edits can use a position inside a grapheme. They follow
    /// the exact byte boundaries left by the last insertion in this change.
    pub(crate) fn edit_typing(
        &mut self,
        view: ViewId,
        edits: Vec<(usize, Range<usize>, String)>,
        after: impl Fn(usize, usize) -> Selection,
    ) {
        if self.live_sites(view).is_none() {
            self.views[view].change_sites = None;
            return self.edit_each(view, edits, after);
        }
        let id = self.views[view].buffer;
        if self.buffers[id].read_only {
            self.message = "buffer is read-only".into();
            return;
        }
        let mut plan: Vec<_> = edits
            .iter()
            .map(|(index, range, text)| Edit {
                index: *index,
                new_start: 0,
                range: range.clone(),
                text,
                moves: &[],
            })
            .collect();
        normalize(&self.buffers[id], &mut plan, Buffer::floor_byte);
        self.apply_batch(id, &plan, Placement::Typing(view, &after));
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
        self.try_edit_each(view, edits, after);
    }

    /// A refused batch and a valid empty edit both leave the version
    /// unchanged. Only the latter can participate in put cycling.
    pub(crate) fn try_edit_each(
        &mut self,
        view: ViewId,
        edits: Vec<(usize, Range<usize>, String)>,
        after: impl Fn(usize, usize) -> Selection,
    ) -> bool {
        self.keyboard_batch(
            view,
            edits.iter().map(|(i, r, t)| (*i, r, t.as_str(), &[][..])),
            Keyboard::Each(&after),
        )
    }

    /// [`Self::edit_each`] with what each replacement moved
    /// ([`kawoosh_doc::Move`]): the text it put back elsewhere keeps its
    /// runs — a line moved keeps its colours (`<A-j>`).
    #[allow(clippy::type_complexity)]
    pub fn edit_each_moving(
        &mut self,
        view: ViewId,
        edits: Vec<(usize, Range<usize>, String, Vec<Move>)>,
        after: impl Fn(usize, usize) -> Selection,
    ) {
        self.keyboard_batch(
            view,
            edits
                .iter()
                .map(|(i, r, t, moves)| (*i, r, t.as_str(), moves.as_slice())),
            Keyboard::Each(&after),
        );
    }

    /// A moved block can carry several selections. Place them together
    /// once the batch is accepted, snapping against the resulting text.
    pub(crate) fn edit_with_selections(
        &mut self,
        view: ViewId,
        edits: Vec<(Range<usize>, String, Vec<Move>)>,
        sels: Selections,
    ) -> bool {
        self.keyboard_batch(
            view,
            edits
                .iter()
                .enumerate()
                .map(|(i, (r, t, moves))| (i, r, t.as_str(), moves.as_slice())),
            Keyboard::Planned(sels),
        )
    }

    /// Borrow the command's replacements directly. Plain typing and
    /// indentation have no moves to allocate or copy into the batch.
    fn keyboard_batch<'a>(
        &mut self,
        view: ViewId,
        edits: impl DoubleEndedIterator<Item = (usize, &'a Range<usize>, &'a str, &'a [Move])>,
        after: Keyboard<'_>,
    ) -> bool {
        let id = self.views[view].buffer;
        if self.buffers[id].read_only {
            self.message = "buffer is read-only".into();
            return false;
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
        self.apply_batch(id, &plan, Placement::Keyboard(view, after))
            .is_some()
    }

    fn apply_batch(
        &mut self,
        id: BufferId,
        edits: &[Edit<'_>],
        mut placement: Placement<'_>,
    ) -> Option<()> {
        let refs: Vec<_> = edits
            .iter()
            .filter(|e| !e.range.is_empty() || !e.text.is_empty())
            .map(|e| (e.range.clone(), e.text))
            .collect();
        if refs.is_empty() && matches!(placement, Placement::Carry(_)) {
            return Some(());
        }
        if let Some(why) = self.multi_refuses(id, &refs) {
            self.message = why;
            return None;
        }
        let active = match placement {
            Placement::Carry(view) => view,
            Placement::Typing(view, _)
            | Placement::Keyboard(view, _)
            | Placement::Substitute(view) => Some(view),
        };
        let buf = &self.buffers[id];
        let visual = self
            .views
            .iter()
            .filter(|(vid, v)| {
                v.buffer == id && v.mode == crate::Mode::Visual && Some(*vid) != active
            })
            .map(|(vid, v)| {
                let mut carry = offsets(edits, Bias::Right);
                let spans = v
                    .sels
                    .iter()
                    .map(|s| {
                        let span = crate::commands::visual_span(buf, s, v.visual_linewise);
                        let next = refs.partition_point(|(r, _)| r.end <= span.start);
                        if refs.get(next).is_some_and(|(r, _)| r.start < span.end) {
                            return None;
                        }
                        let start = carry(span.start);
                        Some(start..start + span.len())
                    })
                    .collect();
                (vid, spans)
            })
            .collect::<Vec<_>>();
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
                Placement::Typing(view, after) if vid == view => {
                    let change = v.change_sites.as_mut().expect("checked insertion sites");
                    for e in edits {
                        if let Some(start) = change.starts.get_mut(e.index) {
                            // Preserve the length already typed at this
                            // site, shifting past edits on its left.
                            *start = e
                                .new_start
                                .saturating_sub(e.range.start.saturating_sub(*start));
                        }
                    }
                    place(&mut change.sites, edits, after);
                    normalize_breaks(buf, &mut change.sites);
                    clamp_stream_starts(&mut change.starts, &change.sites);
                    change.version = buf.version();
                    v.sels.clone_from(&change.sites);
                    v.sels.snap_to(buf);
                    change.collapsed.clone_from(&v.sels);
                }
                Placement::Keyboard(view, ref mut after) if vid == view => {
                    match after {
                        Keyboard::Each(f) => place(&mut v.sels, edits, *f),
                        Keyboard::Planned(sels) => std::mem::swap(&mut v.sels, sels),
                    }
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
                    // A typing plugin supplies its new carets separately.
                    // Keep each stream's start on the left of inserted text.
                    if let Some(c) = &mut v.change_sites {
                        let mut carry = offsets(edits, Bias::Left);
                        for start in &mut c.starts {
                            *start = carry(*start);
                        }
                    }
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
        for (vid, expected) in visual {
            self.views[vid].check_visual_span(buf, expected);
        }
        self.sync_multis();
        if own {
            self.settle_checkpoint(id);
        }
        if matches!(placement, Placement::Carry(_)) {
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

/// An undo step may contain several keypresses. Each disjoint run
/// maps from its own input coordinates to its output coordinates.
pub(super) struct OrderedChanges {
    runs: Vec<Vec<Change>>,
}

struct Change {
    old: Range<usize>,
    new: Range<usize>,
    /// Where a point on the first removed byte lands.
    landing: usize,
}

impl OrderedChanges {
    pub fn index(path: &kawoosh_doc::Journal) -> Self {
        let edits: Vec<_> = path
            .edits_since(path.oldest_retained())
            .expect("retained path")
            .collect();
        let mut rest = edits.as_slice();
        let mut runs = Vec::new();
        while !rest.is_empty() {
            // Deleting and then inserting at the same position fits both
            // orders. Wait for the next distinct site to decide the run.
            let (mut forward, mut reverse) = (true, true);
            let mut len = 1;
            for pair in rest.windows(2) {
                let asc = forward && pair[1].range.start >= pair[0].range.start + pair[0].new_len;
                let desc = reverse && pair[1].range.end <= pair[0].range.start;
                if !asc && !desc {
                    break;
                }
                (forward, reverse) = (asc, desc);
                len += 1;
            }
            let (batch, tail) = rest.split_at(len);
            rest = tail;
            let mut run = Vec::with_capacity(len);
            let (mut old, mut new) = (0, 0);
            for i in 0..len {
                let edit = batch[if reverse { len - 1 - i } else { i }];
                let gap = edit.range.start - if reverse { old } else { new };
                let start = old + gap;
                let dest = new + gap;
                old = start + edit.removed();
                new = dest + edit.new_len;
                // Insertions push a point right. A replacement keeps
                // the point at its start, as forward typing does.
                run.push(Change {
                    old: start..old,
                    new: dest..new,
                    landing: if edit.is_insertion() { new } else { dest },
                });
            }
            if !reverse {
                // A deletion followed by an insertion at the collapsed
                // boundary must carry the deleted points past it too.
                for i in (1..len).rev() {
                    if (run[i - 1].new.is_empty() || run[i - 1].old.is_empty())
                        && run[i - 1].old.end == run[i].old.start
                    {
                        run[i - 1].landing = run[i].landing;
                    }
                }
            }
            runs.push(run);
        }
        Self { runs }
    }

    fn point(run: &[Change], at: usize) -> usize {
        let i = run.partition_point(|e| e.old.start <= at);
        if i == 0 {
            return at;
        }
        let e = &run[i - 1];
        if at < e.old.end {
            e.landing
        } else {
            e.new.end + (at - e.old.end)
        }
    }

    pub fn carry(&self, at: usize) -> usize {
        self.runs.iter().fold(at, |p, run| Self::point(run, p))
    }

    pub fn span(&self, mut range: Range<usize>) -> Option<Range<usize>> {
        for run in &self.runs {
            let i = run.partition_point(|e| e.old.end <= range.start);
            if run.get(i).is_some_and(|e| e.old.start < range.end) {
                return None;
            }
            let start = Self::point(run, range.start);
            range = start..start + range.len();
        }
        Some(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touching_insert_delete_pairs_stay_in_one_run() {
        use kawoosh_doc::{Edit, Journal};
        let mut path = Journal::new();
        for i in 0..10_000 {
            path.record(Edit {
                range: i..i + 1,
                new_len: 0,
            });
            path.record(Edit {
                range: i..i,
                new_len: 1,
            });
        }
        let index = OrderedChanges::index(&path);
        assert_eq!(index.runs.len(), 1);
        assert_eq!(index.carry(20_000), 20_000);
    }

    #[test]
    fn indexed_split_carry_matches_journal_in_both_directions() {
        use kawoosh_doc::{Edit, Journal};
        for changes in [
            vec![(0..0, 1), (1..2, 0), (1..1, 1), (2..2, 1)],
            vec![
                (4..5, 1),
                (2..3, 1),
                (0..1, 1),
                (4..4, 2),
                (2..2, 2),
                (0..0, 2),
            ],
            vec![(12..16, 1), (7..7, 2), (2..4, 0)],
            vec![(2..2, 2), (7..9, 0), (12..13, 4)],
            vec![(1..2, 1), (2..3, 1), (3..4, 1)],
            vec![(3..4, 1), (2..3, 1), (1..2, 1)],
            vec![(1..2, 0), (1..2, 2), (3..3, 1)],
            vec![(2..3, 0), (2..2, 2), (1..2, 1)],
        ] {
            let mut path = Journal::new();
            for (range, new_len) in changes {
                path.record(Edit { range, new_len });
            }
            let index = OrderedChanges::index(&path);
            let before = path.oldest_retained();
            for at in 0..20 {
                assert_eq!(
                    index.carry(at),
                    path.edits_since(before).unwrap().fold(at, |pos, e| {
                        e.transform_offset(
                            pos,
                            if e.is_insertion() {
                                Bias::Right
                            } else {
                                Bias::Left
                            },
                        )
                    })
                );
                for end in at + 1..21 {
                    assert_eq!(
                        index.span(at..end),
                        path.transform_range(at..end, before).ok()
                    );
                }
            }
        }
    }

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
