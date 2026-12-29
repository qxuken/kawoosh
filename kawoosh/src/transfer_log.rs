//! Live, read-only logs for the install and update controls.

use std::collections::VecDeque;
use std::time::SystemTime;

use kawoosh_doc::{Buffer, BufferId};
use kawoosh_editor::{Selection, Selections};

use crate::Kawoosh;
use crate::notify::clock;

pub const LOG_LINES: usize = 5000;
pub(crate) const FORMAT_LOG: &str = "*format logs*";
pub(crate) const GRAMMAR_LOG: &str = "*grammar logs*";
pub(crate) const UPDATE_LOG: &str = "*update logs*";

#[derive(Default)]
pub(crate) struct TransferLog {
    lines: VecDeque<String>,
    // Consecutive byte counts replace the same row. A new phase or
    // another grammar's output starts a new one.
    progress: Option<String>,
    dirty: bool,
}

impl TransferLog {
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn push(&mut self, text: &str) {
        self.progress = None;
        let now = clock(SystemTime::now());
        for line in text.lines() {
            if self.lines.len() >= LOG_LINES {
                self.lines.pop_front();
            }
            self.lines.push_back(format!("{now}  {line}\n"));
        }
        self.dirty = true;
    }

    pub fn progress(&mut self, key: &str, text: &str) {
        if self.progress.as_deref() == Some(key) {
            self.lines.pop_back();
        }
        self.push(text);
        self.progress = Some(key.to_owned());
    }

    pub fn render(&self) -> String {
        if self.lines.is_empty() {
            return "No activity yet.\n".into();
        }
        self.lines.iter().map(String::as_str).collect()
    }
}

impl Kawoosh {
    pub(crate) fn show_live_log(&mut self, name: &str, text: &str) {
        let id = match self.live_log_id(name) {
            Some(id) => {
                self.ed.buffers[id].set_text(text);
                id
            }
            None => {
                let mut buffer = Buffer::new(name, text);
                buffer.read_only = true;
                self.ed.add_buffer(buffer)
            }
        };
        self.ed.buffers[id].mark_saved();
        self.show_buffer_in_pane(id, true, crate::layout::Place::Column);
        if let Some(view) = self.focused_view() {
            let b = &self.ed.buffers[id];
            let last = b.line_start(b.line_count().saturating_sub(2));
            self.ed.views[view].sels = Selections::single(Selection::point(last));
        }
    }

    fn live_log_id(&self, name: &str) -> Option<BufferId> {
        self.ed
            .buffers
            .iter()
            .find(|(_, b)| b.name == name && b.read_only && b.path.is_none())
            .map(|(id, _)| id)
    }

    /// Render only when the log buffer exists. Keep following the tail
    /// unless the reader moved the caret back to an earlier entry.
    pub(crate) fn refresh_live_log(
        &mut self,
        name: &str,
        render: impl FnOnce(&Self) -> String,
    ) -> bool {
        let Some(id) = self.live_log_id(name) else {
            return false;
        };
        let b = &self.ed.buffers[id];
        let follow: Vec<_> = self
            .ed
            .views
            .iter()
            .filter(|(_, v)| {
                v.buffer == id && b.line_of(v.sels.primary().head) + 2 >= b.line_count()
            })
            .map(|(view, _)| view)
            .collect();
        let text = render(self);
        let b = &mut self.ed.buffers[id];
        b.set_text(&text);
        b.mark_saved();
        let last = b.line_start(b.line_count().saturating_sub(2));
        for view in follow {
            self.ed.views[view].sels = Selections::single(Selection::point(last));
        }
        true
    }

    pub(crate) fn sync_transfer_logs(&mut self) {
        if self.format.log.take_dirty() {
            self.refresh_live_log(FORMAT_LOG, |k| k.format.log.render());
        }
        if self.grammars.log.take_dirty() {
            self.refresh_live_log(GRAMMAR_LOG, |k| k.grammars.log.render());
        }
        if self.update.log.take_dirty() {
            self.refresh_live_log(UPDATE_LOG, |k| k.update.log.render());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_log_preserves_a_writable_buffer_with_the_same_name() {
        let mut k = Kawoosh::new(FORMAT_LOG, "unsaved work");
        let original = k.focused_view().unwrap();
        k.show_live_log(FORMAT_LOG, "start");
        k.refresh_live_log(FORMAT_LOG, |_| "done".into());
        assert_eq!(k.ed.buffer_of(original).text(), "unsaved work");
        let log = k.ed.buffer_of(k.focused_view().unwrap());
        assert!(log.read_only);
        assert_eq!(log.text(), "done");
    }
}
