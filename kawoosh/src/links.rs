//! A link under a point (roadmap step 49): one finder for the editor's
//! `gx` and ⌘-click, a terminal's ⌘-click and the underline its ⌘-hover
//! draws. What is under the point is, in this order, a markdown link's
//! destination (`[label](dest)`, the point anywhere on it), a URL (an
//! autolink's or a bare one: `://`, `mailto:`), or a path as the tools
//! print one, with its line and column (`src/main.rs:42:7`, `a.ts(3,5)`).
//! A URL opens in the OS; a path in an editor pane, at its line — and a
//! `file://` URL is a path (`file:///a/x.js:602`, as Node prints one).

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::app::Kawoosh;

/// What a link names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Opened by the OS.
    Url(String),
    /// A file or a directory, relative to where the text is; a line and
    /// a column from 1, a markdown heading's anchor (`b.md#top`, or
    /// `#top` alone for this file's).
    Path {
        path: String,
        line: Option<usize>,
        col: Option<usize>,
        anchor: Option<String>,
    },
    /// A file on another machine: a `file://` link naming a host that is
    /// neither this one nor the terminal's domain. Shown, not opened.
    Elsewhere(String),
}

/// A link and the bytes of the text it is drawn in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
    pub span: Range<usize>,
}

/// The link at byte `at` of `text` (a line).
pub fn link_at(text: &str, at: usize) -> Option<Link> {
    let at = at.min(text.len());
    if let Some((dest, span)) = markdown_link(text, at) {
        return Some(Link {
            target: target_of(dest),
            span,
        });
    }
    if let Some(span) = url_span(text, at) {
        return Some(Link {
            target: url_target(&text[span.clone()]),
            span,
        });
    }
    let span = location_span(text, at)?;
    let (path, line, col) = location_in(text, span.clone())?;
    Some(Link {
        target: Target::Path {
            path,
            line,
            col,
            anchor: None,
        },
        span,
    })
}

fn is_url(s: &str) -> bool {
    s.contains("://") || s.starts_with("mailto:")
}

/// A URL as a target: a `file://` one is the path it names here, at the
/// place its fragment or a `:line:col` after it says, or a file on
/// another machine; any other is the OS's to open.
fn url_target(url: &str) -> Target {
    if !url.starts_with("file://") {
        return Target::Url(url.to_string());
    }
    match kawoosh_term::file_link(url, false) {
        Some((path, line, col)) => Target::Path {
            path: path.display().to_string(),
            line,
            col,
            anchor: None,
        },
        None => Target::Elsewhere(url.to_string()),
    }
}

/// A markdown destination as a target: a URL, or a path with its
/// anchor.
fn target_of(dest: &str) -> Target {
    if is_url(dest) {
        return url_target(dest);
    }
    let (path, anchor) = match dest.split_once('#') {
        Some((p, a)) => (p, (!a.is_empty()).then(|| a.to_string())),
        None => (dest, None),
    };
    Target::Path {
        path: path.to_string(),
        line: None,
        col: None,
        anchor,
    }
}

/// `[label](dest)` or `![alt](dest)` around `at`: its destination, and
/// the whole link's bytes.
fn markdown_link(line: &str, at: usize) -> Option<(&str, Range<usize>)> {
    if !line.contains("](") {
        return None;
    }
    // Pair each closing bracket with its own label. A checkbox or
    // reference elsewhere on the line cannot start this link.
    let mut labels = Vec::new();
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => labels.push(i),
            ']' => {
                let Some(open) = labels.pop() else { continue };
                if !line[i + 1..].starts_with('(') {
                    continue;
                }
                let start = open - usize::from(line[..open].ends_with('!'));
                if start > at {
                    continue;
                }
                let Some((dest, tail)) = markdown_destination(&line[i + 2..]) else {
                    continue;
                };
                let Some(end) = tail.find(')') else { continue };
                let close = line.len() - tail.len() + end;
                if at <= close {
                    return Some((dest, start..close + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// Return the destination and the rest of the line, starting at
/// the optional title or the closing parenthesis.
fn markdown_destination(inner: &str) -> Option<(&str, &str)> {
    let inner = inner.trim_start();
    if let Some(angled) = inner.strip_prefix('<') {
        return angled.split_once('>');
    }
    let mut depth = 0;
    let mut chars = inner.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => return Some(inner.split_at(i)),
            c if c.is_whitespace() => return (depth == 0).then(|| inner.split_at(i)),
            _ => {}
        }
    }
    None
}

/// A URL around `at` — `<https://…>`'s inside or a bare one — a
/// sentence's trailing punctuation off.
fn url_span(line: &str, at: usize) -> Option<Range<usize>> {
    let is_url_char = |c: char| !c.is_whitespace() && !"<>()\"'".contains(c);
    let start = line[..at]
        .char_indices()
        .rev()
        .find(|(_, c)| !is_url_char(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = line[at..]
        .char_indices()
        .find(|(_, c)| !is_url_char(*c))
        .map_or(line.len(), |(i, _)| at + i);
    let word = line.get(start..end)?.trim_end_matches(['.', ',', ';']);
    is_url(word).then(|| start..start + word.len())
}

/// A `path[:line[:col]]` in `text` around byte `at` — rustc, tsc, grep
/// and shell spellings (mvp.md Decision 5c), and a `file://` URL's.
pub fn location_at(text: &str, at: usize) -> Option<Location> {
    location_in(text, location_span(text, at)?)
}

pub(crate) type Location = (String, Option<usize>, Option<usize>);

fn location_in(text: &str, span: Range<usize>) -> Option<(String, Option<usize>, Option<usize>)> {
    let token = &text[span.clone()];
    if token.starts_with("file://") {
        let (path, line, col) = kawoosh_term::file_link(token, false)?;
        return Some((path.display().to_string(), line, col));
    }
    // A drive's colon (`C:\x`) is the path's, not a line's.
    let drive = token
        .as_bytes()
        .get(..3)
        .filter(|b| b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        .map_or(0, |_| 2);
    let mut parts = token[drive..].split(':');
    let path = format!("{}{}", &token[..drive], parts.next()?);
    let line = parts.next().and_then(|s| s.parse().ok());
    let col = parts.next().and_then(|s| s.parse().ok());
    if line.is_none()
        && let Some((l, c, _)) = paren_position(&text[span.end..])
    {
        return Some((path, Some(l), c));
    }
    Some((path, line, col))
}

/// The contents of an initial log label. Bound the lookahead so
/// malformed labels cannot rescan a whole log line.
fn log_label(text: &str) -> Option<Range<usize>> {
    let rest = text.trim_start().strip_prefix('[')?;
    let start = text.len() - rest.len();
    let close = rest.as_bytes()[..rest.len().min(128)]
        .windows(2)
        .position(|w| w == b"] ")?;
    Some(start..start + close)
}

/// A complete diagnostic in a log label consumes the entire label,
/// even when the filename contains spaces.
pub(super) fn bracketed_location(text: &str) -> Option<(Range<usize>, Location)> {
    let span = log_label(text)?;
    let label = &text[span.clone()];
    let end = label.find('(').unwrap_or(label.len());
    let (name, line, col) = location_in(label, 0..end)?;
    (line.is_some() && (name.contains('.') || name.contains(['/', '\\'])))
        .then_some((span, (name, line, col)))
}

/// Locations on an output line, keeping the rest of the line available
/// for MSVC's `(3, 5)`. A missing file with spaces must not turn into
/// a different file named by its final word.
pub(crate) fn line_locations(
    text: &str,
) -> impl Iterator<Item = (String, Option<usize>, Option<usize>)> {
    let (first, text) = match bracketed_location(text) {
        Some((span, loc)) => (Some(loc), &text[span.end + 2..]),
        None => (None, text),
    };
    // Without a directory a leading phrase may be prose or a filename.
    // Try the full path first, keeping token candidates as a fallback
    // when the caller cannot resolve it (e.g. "warning at file.c:2").
    let root = root_location(text).map(|(_, loc)| loc);
    let diagnostic = root
        .clone()
        .into_iter()
        .flat_map(|loc| diagnostic_locations(loc, None));
    let spaced = spaced_location(text);
    // A stack frame can put the path immediately inside a delimiter,
    // as in `at charge (src/main.txt:2:3)`.
    let mut start = true;
    first
        .into_iter()
        .chain(root)
        .chain(diagnostic)
        .chain(text.char_indices().filter_map(move |(i, c)| {
            // Opening punctuation can prefix a token. An apostrophe in
            // O'Brien or a parenthesis inside a filename cannot start one.
            if c.is_whitespace() || (start && matches!(c, '(' | '[' | '{' | '<' | '"' | '\'' | '`'))
            {
                start = true;
                return None;
            }
            let candidate = start;
            start = false;
            if !candidate {
                return None;
            }
            if let Some(span) = &spaced
                && span.contains(&i)
            {
                return (span.start == i).then(|| location_in(text, span.clone()))?;
            }
            location_in(text, token_span(text, i)?)
        }))
}

fn unwrapped_diagnostic(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("| ") {
        return rest.trim_start();
    }
    name.strip_prefix('[')
        .and_then(|s| s.split_once("] "))
        .or_else(|| name.split_once(" | "))
        .map_or(name, |(_, rest)| rest.trim_start())
}

/// Known diagnostic preambles can precede filenames containing spaces.
/// Try these only after the full name, before falling back to tokens.
pub(super) fn diagnostic_path(name: &str) -> Option<&str> {
    // A known preamble can itself precede a filename containing " | ".
    // Strip it before treating a pipe as a log wrapper.
    let inner = unwrapped_diagnostic(name);
    diagnostic_preamble(name)
        .or_else(|| (inner != name).then(|| diagnostic_preamble(inner).unwrap_or(inner)))
}

fn diagnostic_preamble(name: &str) -> Option<&str> {
    [
        "ERROR in ",
        "CMake Error at ",
        "CMake Warning at ",
        "CMake Warning (dev) at ",
        "CMake Deprecation Warning at ",
        "warning at ",
        "error at ",
        "at ",
        "In file included from ",
        "from ",
    ]
    .iter()
    .find_map(|prefix| name.strip_prefix(prefix))
    .or_else(|| name.split_once(" failed at ").map(|(_, file)| file))
    .or_else(|| {
        name.strip_prefix("thread ")?
            .split_once(" panicked at ")
            .map(|(_, file)| file)
    })
}

/// Prefer the longest matching name behind nested labels. Bound the
/// number of lookups even for output containing thousands of pipes.
pub(super) fn diagnostic_paths(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |s| diagnostic_path(s).map(str::trim))
        .skip(1)
        .take(8)
}

fn diagnostic_locations((name, line, col): Location, at: Option<usize>) -> Vec<Location> {
    diagnostic_paths(&name)
        .take_while(|path| at.is_none_or(|i| i >= name.len() - path.len()))
        .map(|path| (path.to_owned(), line, col))
        .collect()
}

/// The full candidate and its byte span, including both coordinates.
pub(super) fn root_location(raw: &str) -> Option<(Range<usize>, Location)> {
    let text = raw.trim_start();
    let text = text
        .strip_prefix("-->")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(text, str::trim_start);
    let start = raw.len() - text.len();
    // A parenthesis in a diagnostic prefix is not a line number.
    // Only the prefix before the first coordinate can be a wrapper.
    // Scanning the remaining log for a pipe at every hit is quadratic.
    // An initial timestamp can itself contain a colon.
    let offset = log_label(text).map_or(0, |span| span.end + 2);
    let first = offset + text[offset..].find([':', '('])?;
    let pos = if unwrapped_diagnostic(&text[..first]) == "CMake Warning "
        && let Some(tail) = text[first..].strip_prefix("(dev) at ")
    {
        text.len() - tail.len() + tail.find([':', '('])?
    } else {
        first
    };
    let name = text[offset..pos].trim_matches(['"', '\'']);
    if !name.contains(' ') || !name.contains('.') || name.contains(['/', '\\', '\t']) {
        return None;
    }
    let (line, col, consumed) = if text[pos..].starts_with('(') {
        paren_position(&text[pos..])?
    } else {
        let after = &text[pos + 1..];
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let n = digits(after);
        let line = after[..n].parse().ok()?;
        let mut consumed = 1 + n;
        let col = after[n..].strip_prefix(':').and_then(|tail| {
            let m = digits(tail);
            let column = tail[..m].parse().ok()?;
            consumed += 1 + m;
            Some(column)
        });
        (line, col, consumed)
    };
    Some((
        start + offset..start + pos + consumed,
        (name.into(), Some(line), col),
    ))
}

/// Clang prints unquoted paths. A directory before the first space
/// distinguishes `src/bad file.c:2` from prose such as `at file.c:2`.
fn spaced_location(text: &str) -> Option<Range<usize>> {
    let slash = text.find(['/', '\\'])?;
    let first = token_span(text, slash)?;
    let word = &text[first.clone()];
    if !text[first.end..].starts_with(' ')
        || word.ends_with(['/', '\\'])
        || is_url(word)
        || text[slash..first.end].contains(':')
    {
        return None;
    }
    let position = first.end + text[first.end..].find([':', '('])?;
    let last = token_span(text, position)?;
    if text[first.end..last.start].contains(['\n', '\t']) {
        return None;
    }
    // A complete filename followed by prose or another qualified
    // location (src/helper.c failed at main.c:2) is two paths.
    // Keep a spaced directory such as "C:\my project\bad file.c" whole.
    let basename = word.rsplit(['/', '\\']).next()?;
    if basename.contains('.')
        && (!text[first.end..last.start].trim().is_empty()
            || text[last.clone()].contains(['/', '\\']))
    {
        return None;
    }
    let span = first.start..last.end;
    location_in(text, span.clone())?.1?;
    Some(span)
}

/// `(3,5)` or `(3)` right after a path — how `tsc` and MSVC print a
/// place (docs/design/compile.md Decision 5).
fn paren_position(after: &str) -> Option<(usize, Option<usize>, usize)> {
    // Stop at the first non-coordinate byte. A malformed log line can
    // have thousands of opening parentheses with no matching close.
    let body = after.strip_prefix('(')?;
    let end =
        body.find(|c: char| !c.is_ascii_digit() && !c.is_whitespace() && c != ',' && c != '+')?;
    if body.as_bytes()[end] != b')' {
        return None;
    }
    let inner = &body[..end];
    let (l, c) = match inner.split_once(',') {
        Some((l, c)) => (l, Some(c.trim().parse().ok()?)),
        None => (inner, None),
    };
    Some((l.trim().parse().ok()?, c, end + 2))
}

/// Where in `text` the location [`location_at`] reads at byte `at` is:
/// the token around it, a sentence's trailing punctuation off — what a
/// ⌘-click opens and a ⌘-hover underlines.
pub fn location_span(text: &str, at: usize) -> Option<std::ops::Range<usize>> {
    if let Some((span, _)) = bracketed_location(text)
        && span.contains(&at)
    {
        let label = &text[span.clone()];
        return Some(span.start..span.start + label.find('(').unwrap_or(label.len()));
    }
    // The parser reads the coordinates immediately after the path.
    // A click anywhere inside them belongs to that same path.
    let mut path_at = at;
    if let Some(open) = text.get(..at)?.rfind('(')
        && let Some((_, _, consumed)) = paren_position(&text[open..])
        && at < open + consumed
    {
        path_at = open;
    }
    spaced_location(text)
        .filter(|s| s.contains(&path_at) || (s.end == path_at && text[path_at..].starts_with('(')))
        .or_else(|| token_span(text, path_at))
}

fn token_span(text: &str, at: usize) -> Option<Range<usize>> {
    // `\` for the paths Windows tools print (`src\main.rs:42`).
    let is_path_char = |c: char| c.is_alphanumeric() || "./_-~+@:%\\".contains(c);
    let at = at.min(text.len());
    let start = text[..at]
        .char_indices()
        .rev()
        .find(|(_, c)| !is_path_char(*c))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !is_path_char(*c))
        .map(|(i, _)| at + i)
        .unwrap_or(text.len());
    // Trailing punctuation is the sentence's, a leading `./` is the path's.
    let raw = &text[start..end];
    let tail = raw.trim_end_matches(|c: char| ":.,;".contains(c));
    let token = tail.trim_start_matches([':', ',', ';']);
    if token.is_empty() || !token.contains(['/', '.', '\\']) {
        return None;
    }
    let from = start + (tail.len() - token.len());
    Some(from..from + token.len())
}

/// Where a path found in text is: under the first of `bases` it exists
/// under (an absolute path is itself).
pub fn resolve(path: &str, bases: &[PathBuf]) -> Option<PathBuf> {
    bases
        .iter()
        .map(|b| kawoosh_systems::fs::expand(Path::new(path), b))
        .find(|p| kawoosh_systems::fs::exists(p))
}

/// Hands `url` to the OS's opener: kui's `open_external`, which starts
/// the platform's own tool with the URL whole and no shell between —
/// under kawoosh's spawn lock (`App::setup`'s `set_spawner`).
pub fn open_in_os(url: &str) -> Result<(), String> {
    kui_native::open_external(url)
}

/// What the OS's file manager is called where `kawoosh.reveal` (`gX`)
/// asks it, for the message line: `shown in Finder`.
pub fn file_manager() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(windows) {
        "Explorer"
    } else {
        "the file manager"
    }
}

impl Kawoosh {
    /// Opens what `link` names — a URL in the OS; a path found under
    /// `bases` in an editor pane, at its line, or its anchor's heading —
    /// and says what it did. False when there was nothing to open.
    pub(crate) fn follow_link(&mut self, target: Target, bases: &[PathBuf], private: bool) -> bool {
        let opened = self.open_target(target, bases, private);
        if private {
            text_buffer::wipe_string(&mut self.ed.message);
            self.ed.message = if opened {
                "opened private link"
            } else {
                "private link unavailable"
            }
            .into();
        }
        opened
    }

    fn open_target(&mut self, target: Target, bases: &[PathBuf], private: bool) -> bool {
        match target {
            Target::Url(url) if self.urls_opened.is_some() => {
                self.ed.message = format!("opened {url}");
                self.urls_opened.get_or_insert_default().push(url);
                true
            }
            Target::Url(url) => match open_in_os(&url) {
                Ok(()) => {
                    self.ed.message = format!("opened {url}");
                    true
                }
                Err(e) => {
                    self.ed.message = e;
                    false
                }
            },
            Target::Elsewhere(uri) => {
                self.ed.message = format!("{uri}: a file on another machine");
                false
            }
            Target::Path {
                path,
                line,
                col,
                anchor,
            } => {
                if !path.is_empty() {
                    let Some(full) = resolve(&path, bases) else {
                        self.ed.message = format!("not found: {path}");
                        return false;
                    };
                    self.open_link_path(&full, line, col, private);
                }
                if let Some(anchor) = anchor {
                    self.place_anchor(anchor, private);
                }
                true
            }
        }
    }

    /// Relative locations in frozen terminal output belong to the
    /// directory captured with the output, for both Enter and gx.
    pub(crate) fn location_base(&self, buffer: kawoosh_doc::BufferId) -> Option<PathBuf> {
        self.ed.buffers[buffer]
            .path
            .as_deref()
            .and_then(kawoosh_systems::fs::parent)
            .or_else(|| self.terms.scrollbacks.get(&buffer)?.cwd.clone())
    }

    /// `gx`, and a ⌘-click in an editor pane: the link under the caret
    /// followed. Look beside the file, in the compile step's directory
    /// or where the terminal was when copied, then in the tab's directory.
    pub(crate) fn open_link(&mut self) {
        let Some(v) = self.focused_view() else { return };
        let buffer = self.ed.views[v].buffer;
        let buf = self.ed.buffer_of(v);
        let head = self.ed.views[v].sels.primary().head;
        let ln = buf.line_of(head);
        let range = buf.line_range(ln);
        let line = buf.slice(range.clone());
        // Resolve a possible full name first, including on its line
        // and column. Prose can look like a spaced filename, so fall
        // back only to the token under the caret.
        let at = head - range.start;
        if self.compile.of(buffer).is_some()
            && markdown_link(&line, at).is_none()
            && let Some((span, full)) = root_location(&line)
            && span.contains(&at)
        {
            let diagnostic = diagnostic_locations(full.clone(), Some(at - span.start));
            let candidates = std::iter::once(full)
                .chain(diagnostic)
                .chain(location_at(&line, at))
                .collect();
            self.find_location(buffer, Some(ln), None, Some(candidates), None);
            return;
        }
        let Some(link) = link_at(&line, head - range.start) else {
            self.ed.message = "no link under the caret".into();
            return;
        };
        let run = self.compile.of(buffer);
        let near = match run {
            Some(run) => Some(run.dir_at(ln).to_path_buf()),
            None => self.location_base(buffer),
        };
        let remote_output = (run.is_some() || self.terms.scrollbacks.contains_key(&buffer))
            && near
                .as_deref()
                .and_then(kawoosh_systems::fs::domain_of)
                .is_some();
        let bases = self.link_bases(near);
        // A file a run's output names opens as `<CR>` opens it: in
        // another pane, the output kept on show.
        if remote_output
            && let Target::Path {
                path,
                line,
                col,
                anchor,
            } = &link.target
        {
            self.find_location(
                buffer,
                Some(ln),
                None,
                Some(vec![(path.clone(), *line, *col)]),
                anchor.clone(),
            );
            return;
        }
        if run.is_some()
            && let Target::Path {
                path,
                line,
                col,
                anchor,
            } = &link.target
            && let Some(full) = resolve(path, &bases).filter(|f| f.is_file())
        {
            self.open_location(&full, *line, *col, Some((buffer, ln)), anchor.clone());
            return;
        }
        let private = self.ed.buffers[buffer].private;
        self.follow_link(link.target, &bases, private);
    }

    /// Where a path in text is looked for: `near` the text first, then
    /// under the working directory.
    pub(crate) fn link_bases(&self, near: Option<PathBuf>) -> Vec<PathBuf> {
        let mut bases: Vec<PathBuf> = near.into_iter().collect();
        if !bases.contains(&self.cwd) {
            bases.push(self.cwd.clone());
        }
        bases
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str, line: Option<usize>, col: Option<usize>) -> Target {
        Target::Path {
            path: p.into(),
            line,
            col,
            anchor: None,
        }
    }

    #[test]
    fn a_task_marker_and_its_prose_are_outside_the_link() {
        let line = "- [ ] Verify [REQ-42](rules(v2).md#refunds)";
        for at in [2, 4, 6] {
            assert_eq!(link_at(line, at), None);
        }
        let link = link_at(line, line.find("REQ").unwrap()).unwrap();
        assert_eq!(&line[link.span.clone()], "[REQ-42](rules(v2).md#refunds)");
        assert_eq!(link.target, target_of("rules(v2).md#refunds"));
        assert_eq!(link_at(line, line.len() - 1), Some(link));
    }

    /// A markdown link anywhere on it, a URL, a path with its line —
    /// in that order, each with the bytes it is drawn in.
    #[test]
    fn links() {
        let l = "go [here](b.md#top) or https://x.io/a.";
        let md = link_at(l, 5).unwrap();
        assert_eq!(
            md.target,
            Target::Path {
                path: "b.md".into(),
                line: None,
                col: None,
                anchor: Some("top".into())
            }
        );
        assert_eq!(&l[md.span], "[here](b.md#top)");
        let url = link_at(l, 28).unwrap();
        assert_eq!(url.target, Target::Url("https://x.io/a".into()));
        assert_eq!(&l[url.span], "https://x.io/a");
        assert_eq!(link_at(l, 1), None);
        // An angled destination is whole, spaces and all.
        let a = "[x](<C:/Users/A B/p.md#top> \"t\")";
        assert_eq!(
            link_at(a, 1).unwrap().target,
            Target::Path {
                path: "C:/Users/A B/p.md".into(),
                line: None,
                col: None,
                anchor: Some("top".into())
            }
        );
        // A URL is not read as a path with a line (`https` and `//x.io`).
        let t = "see <https://kawoosh.dev/docs> now";
        assert_eq!(
            link_at(t, 10).unwrap().target,
            Target::Url("https://kawoosh.dev/docs".into())
        );
        // A path in code, a line and a column after it.
        let c = "// see src/app.rs:42:7 for why";
        let p = link_at(c, 10).unwrap();
        assert_eq!(p.target, path("src/app.rs", Some(42), Some(7)));
        assert_eq!(&c[p.span], "src/app.rs:42:7");
        // An anchor alone is this file's heading.
        assert_eq!(
            link_at("[up](#top)", 2).unwrap().target,
            Target::Path {
                path: String::new(),
                line: None,
                col: None,
                anchor: Some("top".into())
            }
        );
    }

    /// A `file://` URL is the path it names, at the line and column a
    /// tool printed after it or its fragment's line; another host's is
    /// said to be one, and an `https://` URL is still the OS's.
    #[test]
    fn file_urls_are_paths() {
        let l = "file:///tmp/encoder.js:602\n          f[fi++] = PR.windowEvents.id;";
        let link = link_at(l, 12).unwrap();
        assert_eq!(link.target, path("/tmp/encoder.js", Some(602), None));
        assert_eq!(&l[link.span], "file:///tmp/encoder.js:602");
        let at = |l: &str| link_at(l, 9).unwrap().target;
        assert_eq!(
            at("at f (file://localhost/a%20b/x.js:3:9)"),
            path("/a b/x.js", Some(3), Some(9))
        );
        assert_eq!(at("[x](file:///a/x.md#L4)"), path("/a/x.md", Some(4), None));
        assert_eq!(
            at("see file://far.example/a/x.js:3"),
            Target::Elsewhere("file://far.example/a/x.js:3".into())
        );
        assert_eq!(
            at("see https://x.io/a:3"),
            Target::Url("https://x.io/a:3".into())
        );
    }

    #[test]
    fn a_numbered_path_with_spaces_is_one_link_and_one_location() {
        let line = r"warning at C:\my project\bad file.c(2, 11): note";
        let link = link_at(line, line.find("file").unwrap()).unwrap();
        assert_eq!(
            link.target,
            path(r"C:\my project\bad file.c", Some(2), Some(11))
        );
        assert_eq!(&line[link.span], r"C:\my project\bad file.c");
        let line = "  --> src/bad file.c:2:11: see file.c:3";
        assert_eq!(
            line_locations(line).collect::<Vec<_>>(),
            [
                ("src/bad file.c".into(), Some(2), Some(11)),
                ("file.c".into(), Some(3), None),
            ]
        );
        assert_eq!(line_locations("src/a.c:1:2 src/b.c:3:4").count(), 2);
    }

    #[test]
    fn bracketed_diagnostic_consumes_the_whole_filename() {
        let line = "  [my a.ts(2,3)] b.ts(2,3)";
        let first = ("my a.ts".to_owned(), Some(2), Some(3));
        for at in [3, 6, 12] {
            assert_eq!(location_at(line, at).unwrap(), first);
        }
        assert_eq!(
            line_locations(line).collect::<Vec<_>>(),
            [first, ("b.ts".into(), Some(2), Some(3))]
        );
    }

    #[test]
    fn a_delimiter_inside_a_name_does_not_create_a_second_location() {
        for line in ["src/O'Brien.ts:2:3", "src/a(b.ts:2:3"] {
            assert!(line_locations(line).all(|(_, line, _)| line.is_none()));
        }
        assert_eq!(
            line_locations("at charge (src/main.ts:2:3)").next(),
            Some(("src/main.ts".into(), Some(2), Some(3)))
        );
    }

    #[test]
    fn incomplete_parentheses_do_not_hide_a_later_location() {
        let line = "x.c( ".repeat(40000) + "file.c(3, 5)";
        let hits: Vec<_> = line_locations(&line)
            .filter(|(_, line, _)| line.is_some())
            .collect();
        assert_eq!(hits, [("file.c".into(), Some(3), Some(5))]);
    }

    #[test]
    fn locations() {
        let l = "error: x\n  --> src/main.rs:42:7\n";
        let at = l.find("main").unwrap();
        assert_eq!(
            location_at(l, at),
            Some(("src/main.rs".into(), Some(42), Some(7)))
        );
        assert_eq!(
            location_at("see ./a.txt.", 6),
            Some(("./a.txt".into(), None, None))
        );
        assert_eq!(location_at("just words here", 6), None);
        assert_eq!(
            location_at("lib/foo.rb:10: warning", 4),
            Some(("lib/foo.rb".into(), Some(10), None))
        );
        // Windows spellings: a backslash path, and a drive's colon.
        assert_eq!(
            location_at("  --> src\\main.rs:42:7", 8),
            Some(("src\\main.rs".into(), Some(42), Some(7)))
        );
        assert_eq!(
            location_at("at C:\\work\\a.rs:3 here", 6),
            Some(("C:\\work\\a.rs".into(), Some(3), None))
        );
        // tsc's and MSVC's parentheses.
        assert_eq!(
            location_at("src/a.ts(3,5): error TS2322: no", 2),
            Some(("src/a.ts".into(), Some(3), Some(5)))
        );
        assert_eq!(
            location_at("main.c(12): warning C4996", 2),
            Some(("main.c".into(), Some(12), None))
        );
        assert_eq!(
            location_at("see a.ts (the file)", 5),
            Some(("a.ts".into(), None, None))
        );
        // A file URL's path, not one named `file`.
        assert_eq!(
            location_at("at file:///a/x.js:602:11", 9),
            Some(("/a/x.js".into(), Some(602), Some(11)))
        );
    }

    /// A URL with a shell's metacharacters in it reaches the OS's
    /// opener whole, as the one thing it opens: never through `cmd`,
    /// whose `&` ran the rest as a command (and cut the URL there).
    #[test]
    fn urls_are_opened_whole_and_never_run() {
        let line = r#"see https://x.example/?a=1&whoami|more^x%PATH%"q and on"#;
        let at = line.find("x.example").unwrap();
        let Some(Link {
            target: Target::Url(url),
            ..
        }) = link_at(line, at)
        else {
            panic!("no URL at {at}");
        };
        assert_eq!(url, "https://x.example/?a=1&whoami|more^x%PATH%");
        // Handed on whole, with no shell between, by kui's
        // `open_external` (its `system` tests).
    }
}
