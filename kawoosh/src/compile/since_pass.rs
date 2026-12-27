//! A passing compile remembers the open files it started with.
//! Only a requested review reads their text (compile.md Decision 26).

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};

use kawoosh_doc::{Buffer, BufferId, Snapshot, line_diff, paths};
use kawoosh_editor::Editor;
use kawoosh_lua::{MultiPart, handle_of};

use super::{Compile, RECENT, Run, Step};
use crate::app::Kawoosh;

const FILES: usize = 128;
const FILE_BYTES: usize = 512 * 1024;
const TOTAL_BYTES: usize = 2 * 1024 * 1024;
const EXCERPTS: usize = 100;
const CONTEXT: usize = 2;
const PAGE_PREFIX: &str = "*since-pass ";

type Checkpoint = BTreeMap<PathBuf, Snapshot>;

#[derive(Default)]
pub(super) struct Passes {
    entries: VecDeque<Entry>,
    serial: u64,
}

struct Entry {
    root: PathBuf,
    steps: Vec<Step>,
    buffer: BufferId,
    // Refilling a multibuffer keeps its undo transactions. Its name must
    // follow this exact project and step list, even across later runs.
    page: String,
    pass: Option<Checkpoint>,
    latest: Outcome,
}

enum Outcome {
    Building(Checkpoint),
    Passed,
    Failed,
    Aborted,
}

fn project_files<'a>(
    ed: &'a Editor,
    root: &'a Path,
) -> impl Iterator<Item = (BufferId, &'a Buffer, &'a Path)> {
    ed.buffers.iter().filter_map(move |(id, b)| {
        let path = b.path.as_deref()?;
        if b.private || b.read_only || ed.borrowed.contains(&id) || b.ensure_loaded().is_err() {
            return None;
        }
        paths::relative(path, root)?;
        Some((id, b, path))
    })
}

impl Passes {
    pub(super) fn begin(&mut self, ed: &mut Editor, buffer: BufferId, steps: &[Step]) {
        // Local workspace markers only. Never wait on a remote host.
        let dir = &steps[0].cwd;
        let workspace = crate::moments::workspace_of(dir);
        let root = if workspace.is_empty() {
            dir.clone()
        } else {
            PathBuf::from(workspace)
        };
        let mut captured = Checkpoint::new();
        let mut budget = TOTAL_BYTES;
        for (_, b, path) in project_files(ed, &root) {
            if !b.modified && b.disk_stamp().is_some() && b.len() <= budget.min(FILE_BYTES) {
                captured.insert(path.to_owned(), b.snapshot());
                budget -= b.len();
                if captured.len() == FILES {
                    break;
                }
            }
        }
        let previous = self
            .entries
            .iter()
            .position(|e| e.steps == steps && e.root == root)
            .and_then(|i| self.entries.remove(i));
        let (page, pass) = match previous {
            Some(e) => (e.page, e.pass),
            None => {
                // The displayed command can be truncated or identical in
                // several directories. Never reuse an evicted page's name.
                self.serial += 1;
                let name = ed.buffers[buffer].name.trim_start_matches("*compile: ");
                (format!("{PAGE_PREFIX}{}: {name}", self.serial), None)
            }
        };
        // A newly discovered workspace can change a run's root.
        self.entries.retain(|e| {
            if e.buffer == buffer {
                Self::detach_page(ed, &e.page, "This review’s checkpoint expired.\n");
                return false;
            }
            true
        });
        self.entries.push_front(Entry {
            root,
            steps: steps.to_vec(),
            buffer,
            page,
            pass,
            latest: Outcome::Building(captured),
        });
        if self.entries.len() > RECENT
            && let Some(evicted) = self.entries.pop_back()
        {
            Self::detach_page(ed, &evicted.page, "This review’s checkpoint expired.\n");
        }
    }

    /// The footer can offer a review without reading or comparing any files.
    pub(super) fn has_checkpoint(&self, buffer: BufferId) -> bool {
        self.entries.iter().any(|entry| {
            entry.buffer == buffer && entry.pass.as_ref().is_some_and(|pass| !pass.is_empty())
        })
    }

    /// A passed rerun makes even an unfocused review obsolete. Detach
    /// its live excerpts without opening a new page or changing focus.
    pub(super) fn detach_passed(&self, ed: &mut Editor, buffer: BufferId) {
        let Some(entry) = self
            .entries
            .iter()
            .find(|e| e.buffer == buffer && matches!(e.latest, Outcome::Passed))
        else {
            return;
        };
        Self::detach_page(ed, &entry.page, "The last run passed.\n");
    }

    fn detach_page(ed: &mut Editor, name: &str, message: &str) {
        let page = ed
            .multis
            .keys()
            .copied()
            .find(|id| ed.buffers[*id].name == name);
        if let Some(page) = page {
            ed.fill_multi(page, vec![kawoosh_editor::Part::Gap(message.into())]);
        }
    }

    pub(super) fn abort(&mut self, buffer: BufferId) {
        self.finish(buffer, None);
    }

    // The caller has checked the process id and reached the end of the
    // chain. A superseded process can never commit a newer candidate.
    pub(super) fn finish(&mut self, buffer: BufferId, code: Option<i32>) {
        let Some(entry) = self.entries.iter_mut().find(|e| e.buffer == buffer) else {
            return;
        };
        let Outcome::Building(candidate) = &mut entry.latest else {
            return;
        };
        entry.latest = match code {
            Some(0) => {
                entry.pass = Some(std::mem::take(candidate));
                Outcome::Passed
            }
            Some(_) => Outcome::Failed,
            None => Outcome::Aborted,
        };
    }
}

impl Compile {
    pub(crate) fn forget_private(&mut self, path: &Path) {
        for entry in &mut self.passes.entries {
            if let Some(pass) = &mut entry.pass {
                pass.remove(path);
            }
            if let Outcome::Building(candidate) = &mut entry.latest {
                candidate.remove(path);
            }
        }
    }
}

/// Look only in the failed step, skipping its command echo. No stat,
/// directory traversal or opening arbitrary files from the output.
fn locations(ed: &Editor, run: &Run, root: &Path) -> BTreeMap<PathBuf, BTreeSet<usize>> {
    let output = &ed.buffers[run.buffer];
    let step = &run.steps[run.at];
    let start = run.output.start;
    let text = output.slice(start..run.output.end.min(start + 256 * 1024));
    let open: HashSet<_> = ed
        .buffers
        .values()
        .filter_map(|b| b.path.as_deref())
        .collect();
    reported_lines(&text, &step.cwd, root, |path| open.contains(path))
}

fn reported_lines(
    text: &str,
    cwd: &Path,
    root: &Path,
    mut is_open: impl FnMut(&Path) -> bool,
) -> BTreeMap<PathBuf, BTreeSet<usize>> {
    // A noisy compiler can repeat a missing path thousands of times.
    // Resolve each spelling once, including misses, before folding aliases.
    let mut resolved = BTreeMap::<String, Option<PathBuf>>::new();
    let mut found = BTreeMap::<PathBuf, BTreeSet<usize>>::new();
    let mut record = |name: String, line: usize| {
        let path = resolved.entry(name).or_insert_with_key(|name| {
            let path = Path::new(name);
            let fallback = (root != cwd && !path.is_absolute()).then_some(root);
            std::iter::once(cwd)
                .chain(fallback)
                .map(|base| paths::normalize(&paths::join(base, path)))
                .find(|absolute| is_open(absolute))
        });
        if let Some(path) = path {
            found
                .entry(path.clone())
                .or_default()
                .insert(line.saturating_sub(1));
        }
        path.is_some()
    };
    // A pipe can be part of an open filename. Keep it until a location
    // has been seen, then start a fresh candidate for the next diagnostic.
    for mut text in text.lines().flat_map(diagnostic_segments) {
        if let Some((span, (name, Some(line), _))) = crate::links::bracketed_location(text) {
            record(name, line);
            text = &text[span.end + 2..];
        }
        // Consume each complete location even when the named file
        // is closed. Its final word alone is not evidence of a hit.
        while let Some((span, (name, Some(line), _))) = crate::links::root_location(text) {
            // Some compilers introduce a root-relative path with prose.
            // Prefer the exact open name, then remove only known prefixes.
            text = &text[span.end..];
            if !record(name.clone(), line) {
                if crate::links::diagnostic_paths(&name).any(|file| record(file.to_owned(), line)) {
                    continue;
                }
                // Bound the fallback even with thousands of log labels.
                let candidate = name
                    .rsplit_once(" | ")
                    .map_or(name.as_str(), |(_, file)| file);
                if candidate != name && record(candidate.trim().to_owned(), line) {
                    continue;
                }
                if candidate != name
                    && let Some(file) = crate::links::diagnostic_path(candidate)
                {
                    record(file.trim().to_owned(), line);
                }
            }
        }
        for (name, line, _) in crate::links::line_locations(text) {
            if let Some(line) = line {
                record(name, line);
            }
        }
    }
    found
}

fn diagnostic_segments(line: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut part = 0;
    line.match_indices(" | ")
        .map(|(at, _)| at)
        .chain(std::iter::once(line.len()))
        .filter_map(move |at| {
            // Parenthesized labels such as CMake's (dev), and bracketed
            // timestamps in a prefix are not file coordinates.
            let chunk = line[part..at].trim_start();
            let chunk = chunk
                .strip_prefix('[')
                .and_then(|s| s.split_once("] "))
                .map_or(chunk, |(_, rest)| rest);
            let finished = at == line.len()
                || chunk
                    .as_bytes()
                    .windows(2)
                    .any(|w| matches!(w[0], b':' | b'(') && w[1].is_ascii_digit());
            part = at + 3;
            if !finished {
                return None;
            }
            let segment = &line[start..at];
            start = part;
            Some(segment)
        })
}

struct Change {
    lines: Range<usize>,
    at: usize,
    added: usize,
    removed: usize,
}

/// Merge touching context so editing a line only updates one excerpt.
/// Even a pure deletion has a place in the current file.
fn changes(before: &Snapshot, b: &Buffer) -> Vec<Change> {
    if before.text.same_text(b.tree()) {
        return Vec::new();
    }
    let mut result: Vec<Change> = Vec::new();
    for (old, new) in line_diff::line_hunks(&before.text(), &b.text()) {
        let at = new.start.min(b.line_count() - 1);
        let lines = at.saturating_sub(CONTEXT)..(new.end + CONTEXT).min(b.line_count());
        if let Some(last) = result.last_mut()
            && last.lines.end >= lines.start
        {
            last.lines.end = lines.end;
            last.added += new.len();
            last.removed += old.len();
        } else {
            result.push(Change {
                lines,
                at,
                added: new.len(),
                removed: old.len(),
            });
        }
    }
    result
}

impl Kawoosh {
    pub(super) fn since_pass(&mut self) {
        self.ed.sync_multis();
        // Refreshing a review belongs to its original command even
        // if another tab has compiled something else in the meantime.
        let entries = &self.compile.passes.entries;
        let page = self
            .focused_view()
            .map(|v| self.ed.views[v].buffer)
            .filter(|&id| self.ed.is_multi(id))
            .map(|id| &self.ed.buffers[id].name)
            .filter(|name| name.starts_with(PAGE_PREFIX));
        let entry = if let Some(page) = page {
            entries.iter().find(|e| &e.page == page)
        } else if let Some(run) = self.compile_here() {
            entries.iter().find(|e| e.buffer == run.buffer)
        } else {
            self.ed.message = "since-pass: nothing compiled yet".into();
            return;
        };
        let Some(entry) = entry else {
            self.ed.message = "since-pass: checkpoint expired".into();
            return;
        };
        let Some(run) = self.compile.of(entry.buffer) else {
            self.ed.message = "since-pass: compile buffer closed".into();
            return;
        };
        let pass = match (&entry.latest, &entry.pass) {
            (Outcome::Failed, Some(pass)) => pass,
            (outcome, _) => {
                let why = match outcome {
                    Outcome::Building(_) => "still running",
                    Outcome::Passed => "the last run passed",
                    Outcome::Aborted => "the last run stopped or could not start",
                    Outcome::Failed => "no previous pass for this command here",
                };
                self.ed.message = format!("since-pass: {why}");
                return;
            }
        };
        let root = &entry.root;
        let reported = locations(&self.ed, run, root);
        let mut ranked = Vec::new();
        let mut outside = Vec::new();
        let mut budget = TOTAL_BYTES;
        let mut omitted = 0;
        for (id, b, path) in project_files(&self.ed, root) {
            let Some(before) = pass.get(path) else {
                if outside.len() < FILES {
                    outside.push((path, b.modified));
                } else {
                    omitted += 1;
                }
                continue;
            };
            if b.len() > budget.min(FILE_BYTES) {
                omitted += 1;
                continue;
            }
            budget -= b.len();
            let hits = reported.get(path);
            for change in changes(before, b) {
                let hit = hits
                    .and_then(|lines| lines.range(change.lines.clone()).next())
                    .copied();
                ranked.push((hit, hits.is_some(), path, id, change));
            }
        }
        ranked.sort_by_key(|(hit, in_file, path, _, change)| {
            (hit.is_none(), !in_file, *path, change.at)
        });
        omitted += ranked.len().saturating_sub(EXCERPTS);
        ranked.truncate(EXCERPTS);
        // A previous review can still be editable in a different pane.
        // Refill that page even when every change has been reverted.
        if ranked.is_empty()
            && outside.is_empty()
            && omitted == 0
            && !self
                .ed
                .multis
                .keys()
                .any(|&id| self.ed.buffers[id].name == entry.page)
        {
            self.ed.message = "since-pass: no changes in open files".into();
            return;
        }

        let name = &self.ed.buffers[run.buffer].name;
        let mut parts = vec![MultiPart::Painted(
            format!("Since last pass · {name}\n"),
            "bold".into(),
        )];
        let label = |path: &Path, dirty| {
            let path = paths::relative(path, root).unwrap_or_else(|| path.to_owned());
            let flag = if dirty { " · unsaved" } else { "" };
            format!("{}{flag}", path.display())
        };
        let mut first = None;
        let mut sources = Vec::new();
        for (hit, _, path, id, change) in ranked {
            let file = label(path, self.ed.buffers[id].modified);
            let at = hit.unwrap_or(change.at);
            first.get_or_insert(3 + at - change.lines.start);
            let counts = format!("+{} −{}", change.added, change.removed);
            let (flag, paint) = if hit.is_some() {
                (" · reported", "warning")
            } else {
                ("", "bold")
            };
            parts.push(MultiPart::Painted(
                format!("{file} · line {} · {counts}{flag}\n", at + 1),
                paint.into(),
            ));
            sources.push(id);
            parts.push(MultiPart::Buffer(handle_of(id), change.lines));
        }
        if first.is_none() {
            parts.push(MultiPart::Gap(
                "No changed hunks in the files compared.\n".into(),
            ));
        }
        if !outside.is_empty() {
            parts.push(MultiPart::Painted(
                "Outside the checkpoint\n".into(),
                "warning".into(),
            ));
            outside.sort_unstable();
            for (path, dirty) in outside {
                parts.push(MultiPart::Gap(format!("{}\n", label(path, dirty))));
            }
        }
        if omitted != 0 {
            parts.push(MultiPart::Gap(format!(
                "{omitted} more files or hunks omitted at the review limit\n"
            )));
        }
        let page = entry.page.clone();
        self.multi_from_lua(
            &page,
            Some(parts),
            true,
            true,
            Some(first.unwrap_or(1)),
            None,
            None,
            false,
        );
        // fill_multi treats clean hidden sources as borrowed. Every
        // source here was already owned (project_files excludes loans).
        // A refresh or closing this page must never release those files.
        for id in sources {
            self.ed.borrowed.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_prefixes_preserve_open_files_without_matching_arbitrary_suffixes() {
        let dir = Path::new("project");
        let hits = reported_lines(
            "warning at file.c(2, 3): note\nIn file included from file.c:3,\nbad file.c:4\nERROR in file.c:5:2\nthread 'main' panicked at file.c:6:3:\na.c failed at file.c:7:2\n[web] file.c(8, 3): error\nweb-1 | file.c:9:2",
            dir,
            dir,
            |p| p == dir.join("file.c"),
        );
        assert_eq!(
            hits[&dir.join("file.c")],
            BTreeSet::from([1, 2, 4, 5, 6, 7, 8])
        );
    }

    #[test]
    fn cmake_locations_report_the_changed_line_without_guessing_spaced_suffixes() {
        let dir = Path::new("project");
        let path = dir.join("CMakeLists.txt");
        let hits = reported_lines(
            "CMake Error at CMakeLists.txt:2 (message):\nCMake Warning at CMakeLists.txt:4 (find):\nclosed CMakeLists.txt:6",
            dir,
            dir,
            |p| p == path,
        );
        assert_eq!(hits[&path], BTreeSet::from([1, 3]));
    }

    #[test]
    fn cmake_developer_warning_prefers_the_full_spaced_path() {
        let dir = Path::new("project");
        let path = dir.join("My Module.cmake");
        let short = dir.join("Module.cmake");
        let hits = reported_lines(
            "CMake Warning (dev) at My Module.cmake:2 (message):\nCMake Deprecation Warning at My Module.cmake:3 (message):",
            dir,
            dir,
            |p| p == path || p == short,
        );
        assert_eq!(hits, BTreeMap::from([(path, BTreeSet::from([1, 2]))]));
    }

    #[test]
    fn wrapped_cmake_dev_warnings_keep_the_complete_filename() {
        let dir = Path::new("project");
        let path = dir.join("My Module.cmake");
        let short = dir.join("Module.cmake");
        for prefix in ["[build] ", "[12:34] ", "service | "] {
            let line = format!("{prefix}CMake Warning (dev) at My Module.cmake:2 (message):");
            let hits = reported_lines(&line, dir, dir, |p| p == path || p == short);
            assert_eq!(hits, BTreeMap::from([(path.clone(), BTreeSet::from([1]))]));
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_pipe_inside_an_open_path_preserves_the_complete_location() {
        let dir = Path::new("project");
        let full = dir.join("a | b.c");
        let short = dir.join("b.c");
        let hits = reported_lines(
            "a | b.c:2\nother.c:3 | a | b.c:4\n[build] a | b.c:5\nservice | a | b.c:6\nCMake Warning (dev) at a | b.c:7 (message)\n[12:34] a | b.c:8\nouter | service | a | b.c:9",
            dir,
            dir,
            |p| p == full || p == short,
        );
        assert_eq!(
            hits,
            BTreeMap::from([(full, BTreeSet::from([1, 3, 4, 5, 6, 7, 8]))])
        );
    }

    #[test]
    fn multiple_log_labels_before_a_diagnostic_still_reach_the_file() {
        let dir = Path::new("project");
        let file = dir.join("b.c");
        let hits = reported_lines("outer | service | b.c:6", dir, dir, |p| p == file);
        assert_eq!(hits, BTreeMap::from([(file, BTreeSet::from([5]))]));
    }

    #[test]
    fn a_pipe_separating_diagnostics_keeps_both_locations() {
        let dir = Path::new("project");
        for first in ["bad file.c", "bad.c"] {
            let hits = reported_lines(
                &format!("{first}:2 | CMake Warning (dev) at My Module.cmake:2 (message):"),
                dir,
                dir,
                |p| p == dir.join(first) || p == dir.join("My Module.cmake"),
            );
            assert_eq!(hits.len(), 2);
        }
    }

    #[test]
    fn many_spaced_locations_on_one_line_scale_with_log_length() {
        let dir = Path::new("project");
        let elapsed = |n| {
            let text = "a b.c:2 ".repeat(n);
            let now = std::time::Instant::now();
            let hits = reported_lines(&text, dir, dir, |_| true);
            assert_eq!(hits.len(), 1);
            now.elapsed()
        };
        let small = elapsed(4096);
        let large = elapsed(32768);
        assert!(
            large < small * 24 + std::time::Duration::from_millis(75),
            "{small:?} -> {large:?}"
        );
    }

    #[test]
    fn repeated_missing_diagnostics_cost_one_lookup_and_do_not_hide_a_late_hit() {
        let dir = Path::new("project");
        let text = ("z.c:2 ".repeat(20) + "\n").repeat(2000) + "a.c:3 a.c:7\n";
        let mut lookups = 0;
        let lines = reported_lines(&text, dir, dir, |path| {
            lookups += 1;
            path == dir.join("a.c")
        });
        assert_eq!(lines[&dir.join("a.c")], BTreeSet::from([2, 6]));
        assert_eq!(lookups, 2);
    }

    #[test]
    fn an_aborted_run_cannot_publish_and_privacy_forgets_both_generations() {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("a");
        std::fs::write(&file, "passing").unwrap();
        let mut ed = Editor::new();
        let src = ed.add_buffer(Buffer::from_file(&file).unwrap());
        let output = ed.add_buffer(Buffer::new("*compile*", ""));
        let steps = [Step::new("test", project.path().to_owned())];
        let mut compile = Compile::default();
        compile.passes.begin(&mut ed, output, &steps);
        compile.passes.finish(output, Some(0));
        ed.buffers[src].replace(0..7, "cancelled");
        ed.buffers[src].mark_saved();
        compile.passes.begin(&mut ed, output, &steps);
        compile.passes.abort(output);
        compile.passes.finish(output, Some(0));
        let entry = &compile.passes.entries[0];
        assert!(matches!(entry.latest, Outcome::Aborted));
        assert_eq!(entry.pass.as_ref().unwrap()[&file].text(), "passing");

        compile.passes.begin(&mut ed, output, &steps);
        compile.forget_private(&file);
        assert!(compile.passes.entries[0].pass.as_ref().unwrap().is_empty());
        compile.passes.finish(output, Some(0));
        assert!(compile.passes.entries[0].pass.as_ref().unwrap().is_empty());
    }

    #[test]
    fn a_removed_line_has_context_and_adjacent_changes_share_it() {
        let mut b = Buffer::new("file", "a\nb\nc\nd\ne\nf\ng\nh\ni\n");
        let before = b.snapshot();
        b.replace(0..2, "");
        b.replace(2..3, "C");
        b.replace(14..16, "");
        let hunks = changes(&before, &b);
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].added, hunks[0].removed), (1, 2));
        assert_eq!((hunks[1].added, hunks[1].removed), (0, 1));
        assert!(hunks[1].lines.contains(&hunks[1].at));
        assert!(hunks[0].lines.end < hunks[1].lines.start);
    }
}
