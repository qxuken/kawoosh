//! Build and filter selections in the space already used by the command
//! line. The pane draws the draft. Only Keep changes the editing set.
mod build;
use build::{Pieces, Source};
use kawoosh_doc::{BufferId, Version};
use kawoosh_editor::{
    KeyStroke, Lookup, Mode, Prompt, Selections, Spec, ViewId, keymap::parse_notation,
};
use kui_native::{Align, CursorShape, NodeSpec, TextStyle, Ui};

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::icons::{self, KeyStyle};
use crate::msg::Msg;

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![cmd(
        Spec::new("select sequence").alias(&["select build"]).when(&["editor"])
            .doc("build selections from CSV columns, words, numbers, lines or a pattern, or filter multiple selections (<leader>vb)"),
        |k, ctx| k.toggle_sequence(ctx.submission.is_some()),
    )]
}

/// One click target for the command and the complete chord that invokes it.
pub(crate) struct SelectionHint {
    action: &'static str,
    keys: String,
    caps: KeyStyle,
    text: TextStyle,
}

impl SelectionHint {
    pub(crate) fn draw(&self, app: &Kawoosh, ui: &mut Ui<'_>) {
        ui.with_keyed("select sequence", NodeSpec::row().grow_height(), |ui| {
            ui.with(
                NodeSpec::row()
                    .grow_height()
                    .gap(7.)
                    .pad_xy(4., 0.)
                    .radius(4.)
                    .cross_align(Align::Center)
                    .cursor(CursorShape::Pointer)
                    .hover_bg(app.pal.hover)
                    .keep_focus()
                    .label(self.action)
                    .on_click(Msg::Chrome {
                        run: "select sequence".into(),
                    }),
                |ui| {
                    icons::keys(ui, &app.icons.borrow(), &self.keys, &self.caps);
                    ui.text(self.action, self.text);
                },
            );
        });
    }
}

pub(crate) struct Sequencer {
    view: ViewId,
    buffer: BufferId,
    version: Version,
    mode: Mode,
    linewise: bool,
    top: usize,
    left: f32,
    original: Selections,
    bare: bool,
    source: Source,
    pieces: Option<Pieces>,
    preview: Selections,
    primary: usize,
    step: usize,
    // None uses the ordinary every-N filter. Zero shows all CSV fields.
    column: Option<usize>,
    typing_column: bool,
    // Switching to Every refines only the chosen column.
    subset: Option<(usize, Selections)>,
    pattern: String,
    error: Option<&'static str>,
    // A cancelled second stage must leave the builder's Restore intact.
    parent: Option<Box<Sequencer>>,
    applied: bool,
    help: bool,
}

impl Sequencer {
    fn range(&self, b: &kawoosh_doc::Buffer) -> std::ops::Range<usize> {
        let sel = self.original.primary();
        if self.linewise {
            b.line_start(b.line_of(sel.start()))..b.line_range(b.line_of(sel.end())).end
        } else {
            sel.start()..b.next_char(sel.end())
        }
    }

    fn base(&self) -> &Selections {
        if let Some((_, items)) = &self.subset {
            items
        } else {
            self.pieces
                .as_ref()
                .map_or(&self.original, |p| &p.selections)
        }
    }

    fn refresh(&mut self) {
        self.error = None;
        self.preview = self.base().clone();
        if let Some(col) = self.column
            && col > 0
            && let Some(parts) = &self.pieces
        {
            self.preview.items.clear();
            self.preview.items.extend(
                parts
                    .selections
                    .iter()
                    .zip(&parts.columns)
                    .filter_map(|(item, &c)| (c == col).then_some(*item)),
            );
            self.preview.primary = 0;
        } else {
            self.preview.primary = self.primary;
            self.preview.keep_every(self.step);
        }
    }

    fn choose(&mut self, source: Source, pieces: Option<Pieces>) {
        self.subset = None;
        self.source = source;
        self.pieces = pieces;
        self.primary = self.base().primary;
        self.step = 1;
        self.column = (source == Source::Csv).then_some(0);
        self.refresh();
    }

    pub(crate) fn preview_for(&self, view: ViewId) -> Option<&Selections> {
        (self.view == view
            && !self.applied
            && self.error.is_none()
            && (self.source == Source::Existing || self.pieces.is_some()))
        .then_some(&self.preview)
    }

    pub(crate) fn replaces_lines(&self, view: ViewId) -> bool {
        self.pieces.is_some() && self.preview_for(view).is_some()
    }

    pub(crate) fn pattern_error(&self) -> Option<&'static str> {
        self.error.filter(|_| self.source == Source::Prompt)
    }

    pub(crate) fn status(&self) -> Option<String> {
        if self.error.is_some() {
            return (self.source != Source::Prompt).then(|| "No selection".into());
        }
        if self.source == Source::Choose || (self.source == Source::Prompt && self.pieces.is_none())
        {
            return None;
        }
        Some(format!("{} selected", self.preview.len()))
    }

    pub(crate) fn in_progress(&self) -> bool {
        !self.applied
    }

    pub(crate) fn editing(&self) -> bool {
        !self.applied && self.source != Source::Prompt
    }

    pub(crate) fn show_help(&self) -> bool {
        self.editing() && self.help
    }

    pub(crate) fn help_rows(&self) -> (&'static str, Vec<(&'static str, &'static str)>) {
        let (title, mut rows) = if self.source == Source::Choose {
            (
                "Build selections",
                vec![
                    ("c", "CSV fields"),
                    ("w", "Words"),
                    ("n", "Numbers"),
                    ("l", "Lines"),
                    ("p", "Pattern…"),
                ],
            )
        } else if self.column.is_some() {
            (
                "CSV fields",
                vec![
                    ("1…9", "Type column number"),
                    ("<Left><Right>", "Previous / next column"),
                    ("a", "All fields"),
                    ("e", "Keep every Nth"),
                ],
            )
        } else {
            let mut items = vec![
                ("2…4", "Keep every Nth"),
                ("<Left><Right>", "Move primary"),
                ("a", "All"),
            ];
            if self.source == Source::Csv {
                items.push(("e", "Back to columns"));
            }
            ("Filter selections", items)
        };
        if self.error.is_some() {
            rows.retain(|(key, _)| {
                *key != "e" && (self.column.is_some() || *key != "<Left><Right>")
            });
        }
        if self.source == Source::Choose && self.error.is_some() {
            rows.push(("<BS>", "Clear error"));
        } else if self.pieces.is_some() {
            rows.push(("<BS>", "Selection types"));
        }
        if self.source != Source::Choose && self.error.is_none() {
            rows.push(("<CR>", "Keep selections"));
        }
        rows.push(("<Esc>", "Close help"));
        (title, rows)
    }

    fn line_mode(&self) -> bool {
        self.linewise && self.pieces.is_none()
    }

    fn rotate(&mut self, forward: bool) {
        // Column navigation can correct an invalid column. Primary
        // navigation cannot correct an invalid stride.
        if self.error.is_some() && self.column.is_none() {
            return;
        }
        if let Some(current) = self.column
            && let Some(parts) = &self.pieces
        {
            let columns = &parts.columns;
            let next = if forward {
                columns
                    .iter()
                    .copied()
                    .filter(|&n| n > current)
                    .min()
                    .unwrap_or(0)
            } else {
                columns
                    .iter()
                    .copied()
                    .filter(|&n| current == 0 || n < current)
                    .max()
                    .unwrap_or(0)
            };
            self.column = Some(next);
        } else {
            let n = self.base().len();
            self.primary = (self.primary + if forward { 1 } else { n - 1 }) % n;
        }
        self.refresh();
    }
}

impl Kawoosh {
    pub(crate) fn sequence_available(&self, view: ViewId) -> bool {
        self.keyed_view() == Some(view)
            && self.focused_view() == Some(view)
            && matches!(self.ed.mode(view), Mode::Normal | Mode::Visual)
            && self.ed.pending_op.is_none()
            && self.ed.pending.is_empty()
            && self.ed.count.is_none()
            && self.ed.pending_register.is_none()
            && self.notes.focus.is_none()
            && self.confirm.is_none()
            && !self.diagram_drawn(view)
    }

    pub(crate) fn validate_sequence(&mut self) {
        let Some(s) = &self.sequencer else { return };
        let live = self.focused_view() == Some(s.view)
            && self
                .ed
                .views
                .get(s.view)
                .is_some_and(|v| v.buffer == s.buffer && v.mode == s.mode)
            && self
                .ed
                .buffers
                .get(s.buffer)
                .is_some_and(|b| b.version() == s.version);
        let valid = if s.source == Source::Prompt {
            self.ed.prompt_from() == Some(s.view)
                && self.ed.prompt_kind() == Some(Prompt::Build)
                && self
                    .ed
                    .views
                    .get(s.view)
                    .is_some_and(|v| v.sels == s.original && v.visual_linewise == s.linewise)
        } else {
            let (current, lines) = if s.applied {
                (&s.preview, s.line_mode())
            } else {
                (&s.original, s.linewise)
            };
            (self.sequence_available(s.view)
                || s.applied
                    && (self.ed.prompt_from() == Some(s.view)
                        || !self.ed.pending.is_empty()
                        || self.ed.count.is_some()))
                && self.ed.views.get(s.view).is_some_and(|v| {
                    v.visual_linewise == lines
                        && v.sels.items == current.items
                        && (s.applied || v.sels.primary == current.primary)
                })
        };
        if !live || !valid {
            if s.source == Source::Prompt
                && self.ed.prompt_kind() == Some(Prompt::Build)
                && self.ed.prompt_from() == Some(s.view)
            {
                self.ed.cancel_prompt();
            }
            if live && s.source == Source::Prompt && self.ed.prompt_kind().is_none() {
                self.cancel_sequence();
            } else {
                self.sequencer = None;
            }
        } else if s.source == Source::Prompt
            && let Some(line) = self.ed.prompt_text()
            && line != s.pattern
        {
            self.preview_pattern(&line);
        }
    }

    fn cancel_sequence(&mut self) {
        if let Some(s) = self.sequencer.take() {
            self.ed.cancel_pending_input(s.view);
            let v = &mut self.ed.views[s.view];
            if s.applied {
                v.sels = s.original;
                v.visual_linewise = s.linewise;
                v.visual_bare = s.bare;
                self.ed.restart_change(s.view);
            }
            let v = &mut self.ed.views[s.view];
            v.top = s.top;
            v.left = s.left;
            v.drawn_caret = Some((s.buffer, v.sels.primary().head));
            self.sequencer = s.parent.map(|parent| *parent);
        }
    }

    fn cancel_sequence_recording(&mut self) {
        // Restore also runs through the shell. A macro cannot replay
        // it before the next editor command, so discard the recording.
        if self.ed.recording().is_some() {
            self.ed.repeat.cancel_recording();
            self.notify(
                crate::notify::Level::Warn,
                "Macro recording cancelled · selection previews cannot be recorded",
            );
        }
    }

    fn toggle_sequence(&mut self, named: bool) {
        self.validate_sequence();
        // After building from one range, :select sequence filters the
        // result. The shortcut and button still restore the range.
        // Repeating the command after a filter restores the input set.
        let parent = if named
            && self
                .sequencer
                .as_ref()
                .is_some_and(|s| s.applied && s.source != Source::Existing && s.preview.len() > 1)
        {
            self.sequencer.take().map(Box::new)
        } else if self.sequencer.is_some() {
            self.cancel_sequence_recording();
            self.cancel_sequence();
            return;
        } else {
            None
        };
        let Some(view) = self.focused_view().filter(|&v| self.sequence_available(v)) else {
            self.ed.message = "select text in visual mode first".into();
            return;
        };
        self.ed.cancel_pending_input(view);
        let v = &self.ed.views[view];
        let single = v.sels.len() == 1;
        if single && v.mode != Mode::Visual {
            self.ed.message = "select text with v or V first".into();
            return;
        }
        self.keys_help = None;
        let mut s = Sequencer {
            view,
            buffer: v.buffer,
            version: self.ed.buffers[v.buffer].version(),
            mode: v.mode,
            linewise: v.visual_linewise,
            top: v.top,
            left: v.left,
            original: v.sels.clone(),
            bare: v.visual_bare,
            source: if single {
                Source::Choose
            } else {
                Source::Existing
            },
            pieces: None,
            preview: Selections::default(),
            primary: v.sels.primary,
            step: if single { 1 } else { 2 },
            column: None,
            typing_column: false,
            subset: None,
            pattern: String::new(),
            error: None,
            parent,
            applied: false,
            help: false,
        };
        self.cancel_sequence_recording();
        s.refresh();
        self.sequencer = Some(s);
    }

    pub(crate) fn sequence_restore_count(&self) -> Option<usize> {
        self.sequencer
            .as_ref()
            .filter(|s| s.applied)
            .map(|s| s.original.len())
    }

    // The command field owns IME and history. The builder owns matches
    // so typing a pattern and pressing Enter cannot commit a partial set.
    fn preview_pattern(&mut self, line: &str) {
        let Some(s) = self.sequencer.as_mut() else {
            return;
        };
        let range = s.range(&self.ed.buffers[s.buffer]);
        s.pattern = line.into();
        match build::build(&self.ed.buffers[s.buffer], range, Source::Pattern, line) {
            Ok(parts) => s.choose(Source::Prompt, Some(parts)),
            Err(e) => {
                s.pieces = None;
                s.error = Some(e);
            }
        }
    }

    pub(crate) fn sequence_pattern_submitted(
        &mut self,
        view: ViewId,
        line: &str,
        private: bool,
        concealed: bool,
    ) {
        let Some(s) = self
            .sequencer
            .as_ref()
            .filter(|s| s.source == Source::Prompt && s.view == view)
        else {
            return;
        };
        if self
            .ed
            .views
            .get(view)
            .is_none_or(|v| v.buffer != s.buffer || v.sels != s.original)
            || self
                .ed
                .buffers
                .get(s.buffer)
                .is_none_or(|b| b.version() != s.version)
        {
            self.sequencer = None;
            return;
        }
        if line.is_empty() || s.pattern != line {
            self.preview_pattern(line);
        }
        let s = self.sequencer.as_mut().unwrap();
        if s.pieces.is_none() {
            let field = self.ed.open_prompt(view, Prompt::Build);
            self.ed.buffers[self.ed.views[field].buffer].private |= private;
            if concealed {
                self.ed.conceal_prompt();
            }
            self.ed.set_prompt_text(line);
        } else {
            s.pattern.clear();
            s.source = Source::Pattern;
        }
    }

    pub(crate) fn sequence_key(&mut self, key: &KeyStroke) -> bool {
        if self.sequencer.is_none() {
            return false;
        }
        self.sequence_input(&key.notation(), true)
    }

    pub(crate) fn sequence_input(&mut self, key: &str, typed: bool) -> bool {
        self.validate_sequence();
        let hints = self.key_hints();
        let Some(s) = self.sequencer.as_mut() else {
            return false;
        };
        if s.source == Source::Prompt {
            if key == "<C-c>" {
                self.ed.cancel_prompt();
                self.cancel_sequence();
                return true;
            }
            return false;
        }
        if s.applied {
            return false;
        }
        // Consecutive typed digits name one column, even when it is
        // missing. A button picks its own column in a single click.
        let append = std::mem::replace(
            &mut s.typing_column,
            typed && s.column.is_some() && key.len() == 1 && key.as_bytes()[0].is_ascii_digit(),
        );
        let was_help = std::mem::take(&mut s.help) && hints;
        if key == "?" && hints {
            s.help = !was_help;
            return true;
        }
        if was_help && key == "<Esc>" {
            return true;
        }
        if matches!(key, "<Esc>" | "<C-c>") {
            self.cancel_sequence();
            return true;
        }
        if s.source == Source::Choose {
            let source = match key {
                "<BS>" => {
                    s.error = None;
                    return true;
                }
                "c" => Source::Csv,
                "w" => Source::Words,
                "n" => Source::Numbers,
                "l" => Source::Lines,
                "p" => {
                    s.source = Source::Prompt;
                    self.ed.message.clear();
                    s.error = None;
                    self.ed.open_prompt(s.view, Prompt::Build);
                    return true;
                }
                _ => return true,
            };
            let range = s.range(&self.ed.buffers[s.buffer]);
            match build::build(&self.ed.buffers[s.buffer], range, source, "") {
                Ok(pieces) => s.choose(source, Some(pieces)),
                Err(error) => s.error = Some(error),
            }
            return true;
        }
        match key {
            "<CR>" if s.error.is_none() => {
                self.ed.set_mode(s.view, s.mode);
                let v = &mut self.ed.views[s.view];
                v.sels.clone_from(&s.preview);
                v.visual_linewise = s.line_mode();
                v.goal_col = None;
                self.ed.restart_change(s.view);
                s.parent = None;
                s.applied = true;
            }
            "<BS>" if s.pieces.is_some() => s.choose(Source::Choose, None),
            ")" | "<Right>" => s.rotate(true),
            "(" | "<Left>" => s.rotate(false),
            "e" if s.source == Source::Csv && s.error.is_none() => {
                if let Some(col) = s.column.take() {
                    s.subset = Some((col, s.preview.clone()));
                } else {
                    s.column = s.subset.take().map(|(col, _)| col);
                }
                s.primary = 0;
                s.step = 1;
                s.refresh();
            }
            "a" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "0" => {
                let n = key.parse::<usize>().unwrap_or(0);
                if s.column.is_some() {
                    let columns = &s.pieces.as_ref().unwrap().columns;
                    let previous = s.column.unwrap_or_default();
                    let n = if key == "a" {
                        0
                    } else if typed && append {
                        previous.saturating_mul(10).saturating_add(n)
                    } else {
                        n
                    };
                    s.column = Some(n);
                    if key == "a" || columns.contains(&n) {
                        s.refresh();
                    } else {
                        s.error = Some("Empty column");
                    }
                } else if key == "a" || (1..=4).contains(&n) {
                    s.step = n.max(1);
                    s.refresh();
                } else {
                    s.error = Some("Choose 1–4");
                }
            }
            _ => {}
        }
        true
    }
    pub(crate) fn builder_action(&self, view: ViewId) -> &'static str {
        if self.sequence_restore_count() == Some(1) {
            "Restore original range"
        } else if self.sequence_restore_count().is_some() {
            "Restore original selections"
        } else if self.ed.views[view].sels.len() > 1 {
            "Filter selections…"
        } else {
            "Build selections…"
        }
    }

    // A message or prompt always wins. Fall back to the usual status
    // action if the entire shortcut and label cannot fit together.
    pub(crate) fn selection_hint(&self, ui: &mut Ui<'_>) -> Option<SelectionHint> {
        if !self.key_hints()
            || !self.ed.message.is_empty()
            || self.ed.prompt_view().is_some()
            || self.sequencer.as_ref().is_some_and(Sequencer::in_progress)
        {
            return None;
        }
        let view = self.focused_view()?;
        let keys = self.builder_shortcut(view)?;
        let action = self.builder_action(view);
        // The idle hint sits between regular text and muted chrome.
        let quiet = |color: kui_native::Color| color.mix(self.pal.dim, 0.45);
        let text = TextStyle::new(self.chrome.small)
            .color(quiet(self.pal.fg))
            .nowrap();
        let caps = KeyStyle::new(text.color(quiet(self.pal.accent)), self.pal.border);
        let width = icons::keys_width(ui, &keys, &caps).ceil()
            + ui.measure_text(action, &text, None).width.ceil();
        // Command row insets, button padding and the gap between keys and action.
        (width + 16. + 8. + 7. <= ui.viewport().w).then_some(SelectionHint {
            action,
            keys,
            caps,
            text,
        })
    }

    pub(crate) fn builder_shortcut(&self, view: ViewId) -> Option<String> {
        if !self.key_hints()
            || self.ed.awaiting_char()
            || self.ed.mode(view) != Mode::Visual
            || !self.sequence_available(view)
        {
            return None;
        }
        let keys = format!("{}vb", self.ed.keymap.leader());
        self.shortcut_runs(view, Mode::Visual, &keys, "select sequence")
            .then_some(keys)
    }

    fn shortcut_runs(&self, view: ViewId, mode: Mode, keys: &str, name: &str) -> bool {
        let lookup = |keys: &[String]| match self.ed.lookup_keys(view, mode, keys) {
            Lookup::None if mode == Mode::Visual => self.ed.lookup_keys(view, Mode::Normal, keys),
            hit => hit,
        };
        let keys = parse_notation(keys);
        // A bare nonzero digit starts a count ahead of keymap prefixes.
        // F12 belongs to the shell before editor dispatch.
        if keys.first().is_some_and(|k| {
            k.eq_ignore_ascii_case("<F12>")
                || (keys.len() > 1 && matches!(k.as_bytes(), [b'1'..=b'9']))
        }) {
            return false;
        }
        (1..keys.len()).all(|i| matches!(lookup(&keys[..i]), Lookup::Prefix))
            && matches!(lookup(&keys),Lookup::Exact(bs) if self.ed.pick_binding(view,&bs).is_ok_and(|b| b.line()==name))
    }

    /// A shortcut only when the live maps agree. The rotation is relative
    /// to the original primary, which need not be the first selection.
    fn sequence_keys(&self, s: &Sequencer) -> Option<String> {
        let bound = |keys, name| self.shortcut_runs(s.view, s.mode, keys, name);
        let count = |n: usize| {
            let digits = n.to_string();
            let bound = matches!(self.ed.lookup_keys(s.view,s.mode,&[digits[..1].to_owned()]),Lookup::Exact(bs) if self.ed.pick_binding(s.view,&bs).is_ok());
            (!bound && n <= 1_000_000).then_some(digits)
        };
        let action = format!("{}ve", self.ed.keymap.leader());
        if !bound(&action, "select every") {
            return None;
        }
        let mut out = String::new();
        let n = s.original.len();
        let distance = (s.primary + n - s.original.primary) % n;
        if distance > 0 {
            let (steps, key, cmd) = if distance <= n / 2 {
                (distance, ")", "cursor rotate")
            } else {
                (n - distance, "(", "cursor rotate back")
            };
            if !bound(key, cmd) {
                return None;
            }
            if steps > 1 {
                out.push_str(&count(steps)?);
            }
            out.push_str(key);
        }
        if s.step != 2 {
            out.push_str(&count(s.step)?);
        }
        out.push_str(&action);
        Some(out)
    }

    pub(crate) fn sequence_bar(&self, ui: &mut Ui<'_>) -> bool {
        let Some(s) = self.sequencer.as_ref().filter(|s| s.editing()) else {
            return false;
        };
        let pal = self.pal;
        let small = TextStyle::new(self.chrome.small).nowrap();
        let width = ui.viewport().w;
        let hints = self.key_hints();
        let short = width < self.chrome.small * if hints { 51. } else { 44. };
        let tiny = width < self.chrome.small * 30.;
        let height = self.chrome.strip_h;
        let max_column = s
            .column
            .and(s.pieces.as_ref())
            .map(|pieces| pieces.column_count)
            .unwrap_or(0);
        let stepper = max_column > if short { 3 } else { 6 };
        let button = |ui: &mut Ui<'_>, id: &str, text: &str, key: &str, active: bool| {
            let label = match key {
                "<Esc>" if s.show_help() => "close help",
                "?" if s.show_help() => "hide selection help",
                _ => id,
            };
            let mut spec = NodeSpec::row()
                .label(label)
                .height(height - 2.)
                .pad_xy(if tiny { 3. } else { 6. }, 0.)
                .cross_align(Align::Center)
                .main_align(Align::Center)
                .radius(4.)
                .cursor(CursorShape::Pointer)
                .on_click(Msg::Sequence {
                    key: key.to_owned(),
                })
                .keep_focus()
                .tooltip(&format!("{label}  {key}"));
            if !stepper && matches!(key, "a" | "1" | "2" | "3" | "4" | "5" | "6") {
                spec = spec.role(kui_native::Role::Radio).checked(active);
            }
            if active {
                spec = spec.bg(pal.select).border(1., pal.accent);
            } else {
                spec = spec.hover_bg(pal.hover);
            }
            let color = if id == "keep selections" {
                pal.accent
            } else {
                pal.fg
            };
            if !hints {
                ui.with_keyed(id, spec, |ui| {
                    let icon = match key {
                        "<Left>" | "<BS>" => Some("arrow-left"),
                        "<Right>" => Some("arrow-right"),
                        _ => None,
                    };
                    if let Some(icon) = icon {
                        icons::icon(ui, &self.icons.borrow(), icon, self.chrome.small, color);
                    }
                    if !text.is_empty() {
                        ui.text(text, small.color(color));
                    }
                });
                return;
            }
            let word = match key {
                "<Left>" | "<Right>" | "?" => "",
                "<BS>" if short => "",
                "<BS>" => text,
                "<Esc>" if short || s.source == Source::Choose => "",
                "<Esc>" if s.help => "Close help",
                "<Esc>" => "Cancel",
                "<CR>" if tiny => "",
                "<CR>" => "Keep",
                "e" if tiny => "",
                _ if key.chars().all(|c| c.is_ascii_digit()) && key != "1" => "",
                _ if text == key => "",
                _ => text,
            };
            ui.with_keyed(
                id,
                spec.gap(4.).pad_xy(
                    if tiny {
                        1.
                    } else if short {
                        3.
                    } else {
                        5.
                    },
                    0.,
                ),
                |ui| {
                    let style = KeyStyle::new(
                        small.color(if active { pal.fg } else { pal.accent }),
                        pal.border,
                    );
                    icons::keys(ui, &self.icons.borrow(), key, &style);
                    if !word.is_empty() {
                        ui.text(word, small.color(color));
                    }
                },
            );
        };
        let help = |ui: &mut Ui<'_>| {
            if hints {
                button(ui, "selection help", "?", "?", s.help);
            }
        };
        ui.with_keyed(
            "selection sequencer",
            NodeSpec::row()
                .grow_width()
                .height(height)
                .pad_xy(6., 0.)
                .gap(if tiny { 1. } else { 3. })
                .cross_align(Align::Center)
                .bg(pal.bg)
                .keep_focus(),
            |ui| {
                if s.source == Source::Choose {
                    if let Some(error) = s.error {
                        ui.text_in_keyed(
                            "selection error",
                            NodeSpec::row()
                                .max_width((width - 120.).max(20.))
                                .tooltip(error),
                            error,
                            small.color(pal.command).ellipsis(),
                        );
                        button(ui, "try again", "Back", "<BS>", false);
                    } else {
                        if !short {
                            ui.text("Select", small.color(pal.dim));
                        }
                        for (label, key) in [
                            ("CSV fields", "c"),
                            ("Words", "w"),
                            ("Numbers", "n"),
                            ("Lines", "l"),
                            ("Pattern…", "p"),
                        ] {
                            let text = if tiny {
                                match key {
                                    "c" => "CSV",
                                    "n" => "Nums",
                                    "p" => "Pat…",
                                    _ => label,
                                }
                            } else {
                                label
                            };
                            button(ui, label, text, key, false);
                        }
                    }
                    ui.leaf(NodeSpec::row().grow_width());
                    help(ui);
                    button(ui, "cancel sequence", "Esc", "<Esc>", false);
                    return;
                }
                if s.pieces.is_some() {
                    let title = match s.source {
                        Source::Words => "Words",
                        Source::Numbers => "Numbers",
                        Source::Lines => "Lines",
                        Source::Csv => "CSV fields",
                        Source::Pattern => "Pattern",
                        _ => unreachable!(),
                    };
                    button(
                        ui,
                        "back to selection types",
                        if short { "" } else { title },
                        "<BS>",
                        false,
                    );
                }
                if let Some(column) = s.column {
                    let group = NodeSpec::row()
                        .grow_height()
                        .cross_align(Align::Center)
                        .gap(if tiny { 1. } else { 3. });
                    let group = if stepper {
                        let label = if let Some(error) = s.error {
                            error.to_string()
                        } else if column == 0 {
                            "CSV all columns".to_string()
                        } else {
                            format!("CSV column {column} of {max_column}")
                        };
                        group.role(kui_native::Role::Group).label(label.as_str())
                    } else {
                        group.role(kui_native::Role::RadioGroup).label("CSV column")
                    };
                    ui.with(group, |ui| {
                        button(
                            ui,
                            "all fields",
                            "All",
                            "a",
                            column == 0 && s.error.is_none(),
                        );
                        if !tiny || hints {
                            ui.text(if tiny { "Col" } else { "Column" }, small.color(pal.dim));
                        }
                        let cols = &s.pieces.as_ref().unwrap().columns;
                        let max = max_column;
                        if !stepper {
                            for i in 1..=max {
                                if cols.contains(&i) {
                                    let num = i.to_string();
                                    button(ui, &format!("column {i}"), &num, &num, column == i);
                                }
                            }
                        } else {
                            button(ui, "previous column", "", "<Left>", false);
                            let width = ui
                                .measure_text(&"8".repeat(max.to_string().len()), &small, None)
                                .width
                                .ceil();
                            let num = if column == 0 {
                                "–".into()
                            } else {
                                column.to_string()
                            };
                            ui.text_in_keyed(
                                "column index",
                                NodeSpec::row().width(width),
                                &num,
                                small.color(pal.fg),
                            );
                            button(ui, "next column", "", "<Right>", false);
                        }
                    });
                    if s.error.is_none() {
                        button(
                            ui,
                            "every nth",
                            if tiny { "E…" } else { "Every…" },
                            "e",
                            false,
                        );
                    }
                } else {
                    if s.source == Source::Csv && s.error.is_none() {
                        let label = match &s.subset {
                            Some((col, _)) if *col > 0 => format!("Col {col}"),
                            _ => "Columns".to_string(),
                        };
                        button(
                            ui,
                            "by column",
                            if tiny { "C…" } else { &label },
                            "e",
                            false,
                        );
                    }

                    if hints {
                        ui.text("Every", small.color(pal.dim));
                    }
                    ui.with(
                        NodeSpec::row()
                            .grow_height()
                            .cross_align(Align::Center)
                            .gap(if tiny { 1. } else { 3. })
                            .role(kui_native::Role::RadioGroup)
                            .label("Selection stride"),
                        |ui| {
                            for (step, label) in [(1, "All"), (2, "2nd"), (3, "3rd"), (4, "4th")] {
                                let key = if hints && step == 1 {
                                    "a".into()
                                } else {
                                    step.to_string()
                                };
                                button(ui, label, label, &key, s.step == step);
                            }
                        },
                    );
                    if !short {
                        ui.text("primary", small.color(pal.dim));
                    }
                    if s.error.is_none() {
                        button(ui, "previous primary", "", "<Left>", false);
                    }
                    let width = ui
                        .measure_text(
                            &format!("#{}", "8".repeat(s.base().len().to_string().len())),
                            &small,
                            None,
                        )
                        .width
                        .ceil();
                    ui.text_in_keyed(
                        "primary",
                        NodeSpec::row().width(width),
                        &format!("#{}", s.primary + 1),
                        small.color(pal.fg),
                    );
                    if s.error.is_none() {
                        button(ui, "next primary", "", "<Right>", false);
                    }
                }
                ui.leaf(NodeSpec::row().grow_width());
                if hints
                    && s.error.is_none()
                    && s.source == Source::Existing
                    && s.step != 1
                    && width > self.chrome.small * 61.
                    && let Some(keys) = self.sequence_keys(s)
                {
                    let caps = KeyStyle::new(small.color(pal.dim), pal.border);
                    if icons::keys_width(ui, &keys, &caps) < width * 0.24 {
                        ui.text("Next time", small.color(pal.dim));
                        icons::keys(ui, &self.icons.borrow(), &keys, &caps);
                    }
                }
                help(ui);
                button(
                    ui,
                    "cancel sequence",
                    if short { "Esc" } else { "Esc  Cancel" },
                    "<Esc>",
                    false,
                );
                if let Some(error) = s.error {
                    ui.text(error, small.color(pal.command));
                } else {
                    button(ui, "keep selections", "Keep", "<CR>", false);
                }
            },
        );
        true
    }
}
