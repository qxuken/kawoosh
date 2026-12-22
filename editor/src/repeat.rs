//! `.` and macros: the command stream, kept (docs/design/keys.md,
//! mvp.md D4). Every key that ran a command and every run of text
//! typed in insert mode is a [`Step`]; `.` replays the steps of the
//! last change and `q` / `@` a named span of them. A step is not a key:
//! it is the command as it ran — its name, arguments, count and the
//! character it asked for — so a macro survives a remap and replays
//! through the registry the keys went through.

use std::collections::HashMap;

use kawoosh_doc::Buffer;
use unicode_segmentation::UnicodeSegmentation;

use crate::{Selection, View, ViewId};

/// How deep replays nest before one is refused: a macro that plays
/// itself ends here, since no step fails the way vim's motions do.
pub const DEPTH: usize = 100;

/// The steps an outermost replay may run in all, nested ones included.
pub const BUDGET: usize = 100_000;

/// One thing the keys did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A command as it was run — what [`crate::Editor::run`] was given
    /// — and the character a `takes_char` command got after it.
    Command {
        name: String,
        args: Vec<String>,
        count: Option<usize>,
        arg_char: Option<char>,
    },
    /// Text typed in insert mode, the prompt's field included; runs of
    /// it are one step.
    Text(String),
    /// A Visual selection restored without keys. Only dot needs this
    /// step, since the jump itself belongs to the shell.
    Visual(Visual),
}

/// The shape to repeat at each caret, independent of the buffer the
/// jump landed in. A uniform shape works with any number of carets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visual {
    linewise: bool,
    shapes: Vec<Shape>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Shape {
    lines: usize,
    /// Graphemes from the caret, or from the start of the last line
    /// for a selection spanning lines. Visual includes the far end.
    across: usize,
    backwards: bool,
}

impl Visual {
    pub(crate) fn capture(buf: &Buffer, view: &View) -> Self {
        let mut shapes: Vec<_> = view
            .sels
            .iter()
            .map(|s| {
                let last = buf.line_of(s.end());
                let lines = last - buf.line_of(s.start());
                let from = if lines == 0 {
                    s.start()
                } else {
                    buf.line_start(last)
                };
                Shape {
                    lines,
                    across: buf.slice(from..s.end()).graphemes(true).count(),
                    backwards: s.head < s.anchor,
                }
            })
            .collect();
        if shapes.windows(2).all(|pair| pair[0] == pair[1]) {
            shapes.truncate(1);
        }
        Self {
            linewise: view.visual_linewise,
            shapes,
        }
    }

    pub(crate) fn apply(&self, buf: &Buffer, view: &mut View) -> bool {
        if self.shapes.len() != 1 && self.shapes.len() != view.sels.len() {
            return false;
        }
        for (s, shape) in view.sels.items.iter_mut().zip(self.shapes.iter().cycle()) {
            let start = s.head;
            let line = buf.line_of(start);
            let last = (line + shape.lines).min(buf.line_count() - 1);
            let mut end = if last == line {
                start
            } else {
                buf.line_start(last)
            };
            let limit = buf.line_range(last).end;
            for _ in 0..shape.across {
                if end >= limit {
                    break;
                }
                end = buf.next_char(end);
            }
            *s = if shape.backwards {
                Selection::new(end, start)
            } else {
                Selection::new(start, end)
            };
        }
        view.sels.normalize();
        view.goal_col = None;
        view.visual_linewise = self.linewise;
        true
    }
}

/// The stream, kept two ways: the change under way for `.`, and the
/// span `q` is recording.
#[derive(Default)]
pub struct Recorder {
    /// The steps of the change under way: from the first that left
    /// something open on the view — an operator, a character to come,
    /// insert or visual mode, the prompt — to the one that closes it.
    pub(crate) current: Vec<Step>,
    /// The editor view whose keys are building the current change.
    pub(crate) current_view: Option<ViewId>,
    /// The last change, `.`'s.
    pub last_change: Vec<Step>,
    /// A put walk has supplied its own replacement for the current step.
    pub(crate) cycled: bool,
    /// `q`'s register and the steps so far.
    recording: Option<(char, Vec<Step>)>,
    /// A private step makes the entire recording unsafe to replay.
    /// Keep consuming until q so the remaining keystrokes stay in sync.
    discard: bool,
    /// Every macro by its register.
    pub macros: HashMap<char, Vec<Step>>,
    /// The register `@` played last, `@@`'s.
    pub last_played: Option<char>,
    /// How many replays are under way; nothing is recorded inside one,
    /// the step that started it having been.
    pub(crate) depth: usize,
    /// The steps left to the outermost replay.
    pub(crate) budget: usize,
}

impl Recorder {
    /// The register `q` is recording into.
    pub fn recording(&self) -> Option<char> {
        self.recording.as_ref().map(|(c, _)| *c)
    }

    pub fn discarding(&self) -> bool {
        self.recording.is_some() && self.discard
    }

    /// Starts recording into `c`; an upper-case letter appends to its
    /// lower-case register, as vim's does.
    pub(crate) fn start(&mut self, c: char) {
        let (c, append) = match c.is_ascii_uppercase() {
            true => (c.to_ascii_lowercase(), true),
            false => (c, false),
        };
        let steps = match append {
            true => self.macros.get(&c).cloned().unwrap_or_default(),
            false => Vec::new(),
        };
        self.discard = false;
        self.recording = Some((c, steps));
    }

    /// Discard an unfinished recording without overwriting its register.
    pub fn cancel_recording(&mut self) {
        self.recording = None;
    }

    pub(crate) fn private_step(&mut self) {
        self.current.clear();
        if let Some((_, steps)) = &mut self.recording {
            steps.clear();
            self.discard = true;
        }
    }

    /// The register and whether the recording was saved.
    pub(crate) fn stop(&mut self) -> Option<(char, bool)> {
        let (c, steps) = self.recording.take()?;
        if !self.discard {
            self.macros.insert(c, steps);
        }
        Some((c, !self.discard))
    }

    /// A step into the recording, if one is on.
    pub(crate) fn record(&mut self, step: &Step) {
        if !self.discard
            && let Some((_, steps)) = &mut self.recording
        {
            push(steps, step.clone());
        }
    }
}

/// `step` onto `steps`, text joining the text before it.
pub(crate) fn push(steps: &mut Vec<Step>, step: Step) {
    if let (Some(Step::Text(last)), Step::Text(t)) = (steps.last_mut(), &step) {
        last.push_str(t);
        return;
    }
    steps.push(step);
}
