//! Cached source masks. Only byte ranges and rule selection survive a
//! frame. The cache never retains a second copy of the document.
use std::{ops::Range, path::PathBuf, sync::Arc};

use kawoosh_doc::{Buffer, Changed, Version};
use kawoosh_editor::masks::Rules;

#[derive(Default)]
pub(super) struct Scan {
    version: Option<Version>,
    name: String,
    path: Option<PathBuf>,
    language: Arc<str>,
    // Settings changes and plugin requests discard the scan in Secrets.
    active: Vec<usize>,
    pub(super) masks: Vec<Range<usize>>,
    /// Bare dotenv names, masked unless freshly typed in the editing pane.
    pub(super) pending_names: Vec<Range<usize>>,
    #[cfg(test)]
    scanned_bytes: usize,
}

impl Scan {
    pub(super) fn matches_source(&self, buf: &Buffer) -> bool {
        self.version.is_some()
            && self.name == buf.name
            && self.language == buf.language
            && self.path.as_ref().map(|p| p.as_os_str()) == buf.path.as_ref().map(|p| p.as_os_str())
    }

    pub(super) fn selection_changed(&self, buf: &Buffer) -> bool {
        self.version.is_some() && !self.matches_source(buf)
    }

    pub(super) fn refresh(&mut self, buf: &Buffer, rules: &Rules, asked: &[String], limit: usize) {
        #[cfg(test)]
        {
            self.scanned_bytes = 0;
        }

        if buf.len() > limit || buf.loading().is_some() {
            // Re-entering the size limit needs a full scan, even when
            // all intervening edits are still present in the journal.
            self.version = None;
            self.masks.clear();
            self.pending_names.clear();
            return;
        }
        if !self.matches_source(buf) {
            self.version = None;
            self.name.clone_from(&buf.name);
            self.path.clone_from(&buf.path);
            self.language = buf.language.clone();
            self.active.clear();
            for (i, rule) in rules.rules.iter().enumerate() {
                if rule.applies(buf.path.as_deref(), &buf.name, &buf.language, asked) {
                    self.active.push(i);
                }
            }
        }
        if self.version == Some(buf.version()) {
            return;
        }
        if self.active.is_empty() {
            self.masks.clear();
            self.pending_names.clear();
        } else if !self.update_lines(buf, rules) {
            self.masks.clear();
            self.pending_names.clear();
            let text = buf.slice_cow(0..buf.len());
            #[cfg(test)]
            {
                self.scanned_bytes += text.len();
            }
            for &i in &self.active {
                let rule = &rules.rules[i];
                rule.scan_with_names(
                    &text,
                    &mut self.masks,
                    (rule.name == "env").then_some(&mut self.pending_names),
                );
            }
        }
        self.version = Some(buf.version());
    }

    fn update_lines(&mut self, buf: &Buffer, rules: &Rules) -> bool {
        let Some(version) = self.version else {
            return false;
        };
        if !self
            .active
            .iter()
            .all(|&i| rules.rules[i].can_rescan_lines())
        {
            return false;
        }
        let Ok(Some(Changed {
            start,
            old_end,
            new_end,
            ..
        })) = buf.changed_lines_since(version)
        else {
            return false;
        };
        // Both boundaries must be outside existing blocks. Equality on
        // the left includes appending after an unterminated block at EOF.
        if self
            .masks
            .iter()
            .any(|r| (r.start < start && r.end >= start) || (r.start < old_end && r.end > old_end))
        {
            return false;
        }
        let text = buf.slice_cow(start..new_end);
        #[cfg(test)]
        {
            self.scanned_bytes += text.len();
        }
        let mut fresh = Vec::new();
        for &i in &self.active {
            rules.rules[i].scan(&text, &mut fresh);
        }
        // A non-final window ends in LF. Neither a line match nor a
        // complete delimiter can include that LF, so a match reaching
        // the edge is an open block. Its end needs the rest of the file.
        if new_end < buf.len() && fresh.iter().any(|r| r.end == text.len()) {
            return false;
        }
        self.masks.retain_mut(|r| {
            if r.start >= old_end {
                r.start = new_end + (r.start - old_end);
                r.end = new_end + (r.end - old_end);
                true
            } else {
                r.end <= start
            }
        });
        self.masks
            .extend(fresh.into_iter().map(|r| start + r.start..start + r.end));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kawoosh_editor::{Setting, Settings};

    fn defaults() -> Rules {
        Rules::read(Settings::new().get("secrets.masks"))
    }

    fn synthetic() -> Rules {
        let mut table = Setting::table();
        for (key, value) in [
            ("test.pattern", "=([^=]+)"),
            ("test.from", "<<"),
            ("test.to", ">>"),
        ] {
            table.set(key, Setting::Str(value.into()));
        }
        let rules = Rules::read(Some(&table));
        assert!(rules.errors.is_empty());
        rules
    }

    // Compute the reference directly, independent of the cache and journal.
    fn check(scan: &mut Scan, buf: &Buffer, rules: &Rules) {
        scan.refresh(buf, rules, &[], usize::MAX);
        let mut want = Vec::new();
        let mut names = Vec::new();
        let text = buf.text();
        for rule in &rules.rules {
            if rule.applies(buf.path.as_deref(), &buf.name, &buf.language, &[]) {
                rule.scan_with_names(&text, &mut want, (rule.name == "env").then_some(&mut names));
            }
        }
        let mut got = scan.masks.clone();
        got.sort_unstable_by_key(|r| (r.start, r.end));
        want.sort_unstable_by_key(|r| (r.start, r.end));
        assert_eq!(got, want, "version {:?}", buf.version());
        assert_eq!(scan.pending_names, names);
    }

    #[test]
    fn an_ordinary_edit_reads_one_line_regardless_of_document_size() {
        let rules = defaults();
        let line = "ordinary text\r\n";
        for n in [100, 50_000] {
            let mut buf = Buffer::new("file.rs", &line.repeat(n));
            let mut scan = Scan::default();
            scan.refresh(&buf, &rules, &[], usize::MAX);
            assert_eq!(scan.scanned_bytes, buf.len());
            let at = line.len() * (n / 2) + 1;
            buf.replace(at..at, "界");
            scan.refresh(&buf, &rules, &[], usize::MAX);
            assert_eq!(scan.scanned_bytes, line.len() + "界".len());
            scan.refresh(&buf, &rules, &[], usize::MAX);
            assert_eq!(scan.scanned_bytes, 0);
        }
    }

    #[test]
    fn local_edits_match_full_scans_including_blocks_and_joined_lines() {
        let rules = synthetic();
        let mut buf = Buffer::new("file", "first=x\r\n<<\ninside\n>>\nlast=y\n");
        let mut scan = Scan::default();
        check(&mut scan, &buf, &rules);
        buf.replace(1..1, "π");
        check(&mut scan, &buf, &rules);
        assert_eq!(scan.scanned_bytes, "fπirst=x\r\n".len());
        buf.set_text("first\n<<\n");
        check(&mut scan, &buf, &rules);
        buf.replace(buf.len()..buf.len(), "more");
        check(&mut scan, &buf, &rules);
        assert_eq!(scan.masks.len(), 1);
        assert_eq!(scan.masks[0], 6..buf.len());
        // Deterministic batches with nested, split and unterminated markers,
        // multi-byte characters, CRLF, and edits at either end of the buffer.
        let mut seed = 17_u32;
        let mut pick = |n| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as usize) % n
        };
        let pieces = [
            "", "=", "abc", "界", "\n", "\r\n", "<", ">", "<<", ">>", "x=z\n",
        ];
        for _ in 0..1500 {
            for _ in 0..=pick(3) {
                let text = buf.text();
                let boundaries: Vec<_> = text
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([text.len()])
                    .collect();
                let i = pick(boundaries.len());
                let j = i + pick((boundaries.len() - i).min(5));
                buf.replace(boundaries[i]..boundaries[j], pieces[pick(pieces.len())]);
            }
            check(&mut scan, &buf, &rules);
        }
    }

    #[test]
    fn a_new_opener_can_change_a_later_untouched_line() {
        let rules = synthetic();
        let mut buf = Buffer::new("file", "first\n<\ninside\n>>\nlast");
        let mut scan = Scan::default();
        check(&mut scan, &buf, &rules);
        buf.replace(7..7, "<");
        check(&mut scan, &buf, &rules);
        assert_eq!(buf.slice(scan.masks[0].clone()), "<<\ninside\n>>");
        buf.replace(6..7, "");
        check(&mut scan, &buf, &rules);
        assert!(scan.masks.is_empty());
    }

    #[test]
    fn mirrors_follow_source_rule_changes_without_an_edit() {
        use crate::app::Kawoosh;
        use kawoosh_editor::Part;
        let mut app = Kawoosh::new("plain", "label: one");
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        let mirror = app.ed.open_multi("excerpt", vec![Part::Lines(id, 0..1)]);
        assert!(app.masks_of(mirror).is_empty());
        app.ed.buffers[id].language = "secret".into();
        // Reading the mirror first must notice the new source selection.
        assert!(!app.masks_of(mirror).is_empty());
        app.ed.buffers[id].language = "plain".into();
        // Reading the source first must invalidate the mirror as well.
        assert!(app.masks_of(id).is_empty());
        assert!(app.masks_of(mirror).is_empty());
    }

    #[test]
    fn changing_eligibility_or_rule_selection_rebuilds_the_scan() {
        let rules = defaults();
        let mut scan = Scan::default();
        let mut buf = Buffer::new("plain", "A=one\nB");
        check(&mut scan, &buf, &rules);
        assert!(scan.masks.is_empty());
        buf.path = Some(".env".into());
        check(&mut scan, &buf, &rules);
        assert!(!scan.pending_names.is_empty());
        buf.replace(2..5, "\"one");
        check(&mut scan, &buf, &rules);
        assert_eq!(scan.scanned_bytes, buf.len());
        scan.refresh(&buf, &rules, &[], 1);
        assert!(scan.masks.is_empty() && scan.pending_names.is_empty());
        buf.replace(0..0, "X");
        check(&mut scan, &buf, &rules);
        assert_eq!(scan.scanned_bytes, buf.len());
        buf.path = None;
        buf.set_text("label: one");
        check(&mut scan, &buf, &rules);
        buf.language = "secret".into();
        check(&mut scan, &buf, &rules);
        assert!(!scan.masks.is_empty());
    }
}
