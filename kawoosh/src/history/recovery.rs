//! Compare live edits to the last published revisions without invoking
//! session restore, claiming rows, or advancing the history timer.
use super::*;
use crate::commands::{ShellCommand, cmd};
use crate::layout::{Content, Place};
use kawoosh_editor::{ArgKind, Args, Spec};
use std::fmt::Write;

const MAX_DIFF: usize = 256 * 1024;

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("recovery").doc("rehearse crash recovery against the stored drafts"),
            |k, _| k.rehearse(None),
        ),
        cmd(
            Spec::new("recovery retry")
                .args(Args::new(&[ArgKind::Text]))
                .doc("retry the draft numbered N in the recovery report"),
            |k, ctx| {
                let number = ctx.args.first().and_then(|n| n.parse::<usize>().ok());
                let target = k.histories.report.as_ref().and_then(|(report, ids)| {
                    if k.ed.views[k.focused_view()?].buffer != *report {
                        return None;
                    }
                    ids.get(number?.checked_sub(1)?).copied()
                });
                let Some(id) = target else {
                    k.ed.message = "use :recovery retry N in the recovery report".into();
                    return;
                };
                let result = match k.ed.buffers.get(id) {
                    Some(b) if b.modified && draftable(b) && b.len() <= k.histories.max_text => {
                        match k.retry_history(id) {
                            HistoryWrite::Current => "draft stored",
                            HistoryWrite::Occupied => "another draft owns this name",
                            HistoryWrite::Failed => "draft write failed",
                        }
                    }
                    _ => "this buffer cannot be retried",
                };
                k.rehearse(Some(id));
                k.ed.message = result.into();
            },
        ),
    ]
}

impl Kawoosh {
    pub(crate) fn clear_rehearsal(&mut self, source: BufferId) {
        if let Some((report, sources)) = &mut self.histories.report
            && sources.contains(&source)
            && let Some(b) = self.ed.buffers.get_mut(*report)
        {
            b.set_text("Privacy changed. Run :recovery to refresh.\n");
            sources.clear();
        }
    }

    fn retry_history(&mut self, id: BufferId) -> HistoryWrite {
        // Publishing identical bytes again changes the revision under
        // other windows. Check the receipt without loading the draft.
        let buf = &self.ed.buffers[id];
        if let Some(seen) = self.histories.seen.get(&id)
            && seen.version == buf.version()
            && seen.modified == buf.modified
            && seen.dirty_since.is_none()
            && let Some((key, revision)) = self.histories.rows.get(&id)
            && let Some(store) = &self.store
        {
            match store.draft_snapshot(key, None, 0) {
                Ok(Some(h)) if h.revision == *revision => return HistoryWrite::Current,
                Ok(Some(_)) => return HistoryWrite::Occupied,
                Err(_) => return HistoryWrite::Failed,
                Ok(None) => {}
            }
        }
        self.write_history_now(id)
    }

    fn rehearse(&mut self, retried: Option<BufferId>) {
        let previous = self.histories.report.take().map(|(id, _)| id);
        let mut names = HashMap::<String, usize>::new();
        let ids: Vec<_> = self
            .ed
            .buffers
            .iter()
            .filter_map(|(id, b)| {
                if Some(id) == previous
                    || self.ed.is_field_buffer(id)
                    || b.read_only
                    || b.hook.is_some()
                    || self.ed.is_multi(id)
                    || b.loading().is_some()
                {
                    return None;
                }
                if !b.private {
                    *names.entry(b.name.clone()).or_default() += 1;
                }
                Some(id)
            })
            .collect();
        let mut out = String::from(
            "Recovery rehearsal\nStored draft or last save (−)    Live buffer (+)\n:recovery to refresh    :recovery retry N to store one draft\n",
        );
        let mut changes = String::new();
        let mut focus = 0;
        let mut budget = MAX_DIFF;
        for (index, &id) in ids.iter().enumerate() {
            let b = &self.ed.buffers[id];
            if Some(id) == retried {
                focus = out.len() + 1;
            }
            let _ = write!(out, "\n{}  ", index + 1);
            if b.private {
                out.push_str(if b.modified {
                    "private · unsaved edits excluded\n"
                } else {
                    "private · no unsaved edits\n"
                });
                continue;
            }
            let name = b
                .path
                .as_deref()
                .map(|p| {
                    let local = kawoosh_doc::paths::relative(p, &self.cwd);
                    kawoosh_systems::fs::display(local.as_deref().unwrap_or(p))
                })
                .unwrap_or_else(|| b.name.clone());
            out.push_str(&name.replace(['\n', '\r'], " "));
            if names[&b.name] > 1 {
                out.push_str(" · same name");
            }
            let key = b
                .path
                .as_ref()
                .map(|p| file_key(&self.resolve(p)))
                .or_else(|| self.histories.scratch_of(id).map(scratch_key));
            let draft = match (&self.store, key.as_deref()) {
                (Some(store), Some(key)) => {
                    let expected = self.histories.revision_of(id, key);
                    match store.draft_snapshot(key, expected, budget.saturating_sub(b.len())) {
                        Ok(draft) => draft,
                        Err(_) => {
                            out.push_str(" · draft unreadable\n");
                            continue;
                        }
                    }
                }
                _ => None,
            };
            if let (Some(key), Some(h)) = (&key, &draft)
                && !self.histories.owns(id, key, h.revision)
            {
                out.push_str(" · another revision owns this draft\n");
                continue;
            }
            if !b.modified && draft.is_none() {
                out.push_str(" · no unsaved edits\n");
                continue;
            }
            if self.store.is_none() {
                out.push_str(" · no store");
            }
            if b.len() > self.histories.max_text {
                out.push_str(" · over draft limit");
            }
            let size = draft.as_ref().map_or_else(
                || {
                    if b.path.is_some() {
                        b.saved_text().len()
                    } else {
                        0
                    }
                },
                |h| h.bytes,
            );
            if size + b.len() > budget {
                let _ = writeln!(
                    out,
                    " · {} · comparison omitted ({} stored, {} live bytes)",
                    if draft.is_some() {
                        "draft present"
                    } else {
                        "no draft"
                    },
                    size,
                    b.len()
                );
                continue;
            }
            budget -= size + b.len();
            let old = match draft {
                Some(h) => h.text.expect("draft within the comparison budget"),
                None => {
                    out.push_str(" · no draft");
                    if b.path.is_some() {
                        b.saved_text().collect()
                    } else {
                        Vec::new()
                    }
                }
            };
            let live = b.text();
            let old_text = String::from_utf8_lossy(&old);
            if old == live.as_bytes() {
                out.push_str(" · up to date\n");
            } else if self.secrets.had_explicit_masks(id)
                || !self.masks_of(id).is_empty()
                || !self.snapshot_masks(id, &old_text).is_empty()
            {
                out.push_str(" · differs · masked text hidden\n");
            } else {
                out.push_str(" · differs\n");
                let _ = writeln!(
                    changes,
                    "\n{}  {}",
                    index + 1,
                    name.replace(['\n', '\r'], " ")
                );
                changes.push_str(&kawoosh_doc::line_diff::unified(&old_text, &live, 1));
            }
        }
        out.push_str(&changes);
        let report = previous
            .filter(|id| self.ed.buffers.contains_key(*id))
            .unwrap_or_else(|| {
                let mut b = Buffer::new("*recovery*", "");
                b.private = true;
                b.read_only = true;
                b.language = "diff".into();
                self.ed.add_buffer(b)
            });
        self.ed.buffers[report].set_text(&out);
        self.histories.report = Some((report, ids));
        let existing = self.layout.visible_panes().into_iter().find(|p| {
            self.view_of(*p)
                .is_some_and(|v| self.ed.views[v].buffer == report)
        });
        for v in self.ed.views.values_mut().filter(|v| v.buffer == report) {
            v.sels = Selections::single(Selection::point(focus));
            v.top = 0;
        }
        if let Some(p) = existing {
            self.layout.focus(p);
        } else {
            let v = self.ed.add_view(report);
            self.layout.open(Content::Editor(v), Place::Column);
        }
    }
}
