//! Drawing the pane tree: splits with drag dividers, a title bar per
//! pane, the editor pane as rows (kui.md D3), the terminal pane as
//! `cells` (D4), the status strip and the command line (the title bar
//! and the tab strip are `chrome.rs`'s);
//! and the scrolling tab (scrolling-tab.md) as a `scroll_x` row of
//! columns that slide.

use std::collections::HashMap;
use std::ops::Range;

use kawoosh_editor::search;
use kawoosh_editor::{Mode, ViewId};
use kui_native::{
    Align, Dir, Enter, FloatConfig, NodeSpec, Role, Sizing, TextStyle, Ui, Vec2, widgets,
};

use crate::app::{DIVIDER, Kawoosh};
use crate::layout::{Content, Drop, Kind, Node, PaneId, SplitDir, Strip};
use crate::msg::{Along, Msg};
use crate::rows::{self, Caret, Drawn, LineDraw, Window};
use crate::terminals::TermId;
use kawoosh_systems::lsp::DIAG_LAYER;
use kawoosh_systems::ts::{SYNTAX_LAYER, Token};

/// The default `layout.ribbon_ms`: how long the ribbon takes to reach
/// the column a key revealed, and a column its place after a width step
/// or a move, so the two motions a key starts run together.
pub(crate) const DEFAULT_RIBBON_MS: i64 = 80;

/// The configured ribbon and dock-strip transition duration, in ms.
pub(crate) fn ribbon_ms(ed: &kawoosh_editor::Editor) -> f32 {
    ed.settings
        .int("layout.ribbon_ms")
        .unwrap_or(DEFAULT_RIBBON_MS)
        .max(0) as f32
}

/// The contribution slot a pane's title bar declares (docs/design/
/// plugin-extensions.md Decision 3), and the row it is drawn in.
const PANE_SLOT: &str = "kawoosh.pane_title";
const PANE_SLOT_ROW: &str = "pane title slot";

/// Frames on which the focused column is revealed after the strip's
/// shape changed. One: the reveal is read off the model, where the
/// ribbon is going, and the frame that changed it knows that already.
const STRIP_SETTLING: u8 = 1;
/// The band under a strip's columns that its scrollbar lies in while
/// the ribbon has anything to scroll: kui's grabbable gutter (its
/// `SCROLLBAR_HIT_W`), so the thumb sits under the panes' foot rather
/// than over their last row, and a swipe or a press there is the
/// ribbon's.
const STRIP_BAR: f32 = 10.0;
/// The room kui's `reveal` keeps between a node and its scroller's
/// edge.
const REVEAL_MARGIN: f32 = 4.0;

/// Where `zs` / `ze` / `zz` (`strip left` / `right` / `center`) put
/// the focused column in the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripAlign {
    Left,
    Right,
    Center,
}

/// Room a strip keeps past its ends, so `zs` `ze` `zz` can put a
/// column where the ribbon alone could not: a lone column in the
/// middle, the first against the right edge, the last against the
/// left. Fractions of the viewport before the first column and after
/// the last, kept while the tab's columns stay the ones they were
/// made for, in that order; it only grows meanwhile, so a second
/// alignment never pulls the ribbon out from under the first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StripRoom {
    pub tab: u64,
    pub columns: Vec<u64>,
    pub lead: f32,
    pub trail: f32,
}

/// A strip as last drawn, as far as a reveal cares: the tab, the
/// focus and its column, the columns' order and widths in px.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StripShape {
    pub tab: u64,
    pub focused: PaneId,
    pub column: Option<usize>,
    pub columns: Vec<(u64, u32)>,
}

/// A ribbon as last declared, for the frame after: the same tab at
/// the same viewport width and gap eases its widths from it, and its
/// length says how much room a growing ribbon must hold past its end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StripFrame {
    pub tab: u64,
    pub vw: f32,
    pub gap: f32,
    pub length: f32,
}

/// The most completion candidates the command line's strip draws.
const CANDIDATES_SHOWN: usize = 200;

/// A field's line as the engine has it, ready to draw ([`draw_field`]):
/// the line as drawn and, in drawn bytes, its selections and a caret
/// per selection — the primary's head `head`.
#[derive(Clone, Debug)]
pub struct FieldScene {
    pub text: String,
    pub escapes: Vec<Range<usize>>,
    pub selected: Vec<Range<usize>>,
    pub carets: Vec<(Range<usize>, Caret)>,
    pub access: (Option<u32>, Option<u32>),
    pub head: usize,
    /// Insert mode: a bar on kui's blink; else a block.
    pub insert: bool,
    pub ghost: Option<String>,
    pub sel_radius: f32,
    pub pal: crate::Pal,
}

/// A field's line drawn: its selections, and when `keyed` its carets;
/// scrolled sideways under the field as little as keeps the primary
/// caret in view, from where the last frame left it (`Kawoosh::
/// field_line`'s drawing, for the app's fields and a Lua view's alike).
/// The strip's marks on the status line: a column (`md-square_outline`)
/// and the focused one (`md-square`).
pub const STRIP_COLUMN: char = '\u{F0763}';
pub const STRIP_FOCUSED: char = '\u{F0764}';

/// A field's line drawn where it stands, a row `font.line_height`
/// tall, not scrolled: a line of a label edited in place, whose box
/// grows to hold it. Its carets when `keyed`.
pub(crate) fn draw_field_line(
    ui: &mut Ui<'_>,
    key: &str,
    s: &FieldScene,
    keyed: bool,
    font: crate::look::Face,
) {
    let pal = s.pal;
    let (carets, access): (&[(Range<usize>, Caret)], _) = if keyed {
        (&s.carets, s.access)
    } else {
        (&[], (None, None))
    };
    ui.with_keyed(
        key,
        NodeSpec::row()
            .height(font.line_height)
            .cross_align(Align::Center),
        |ui| {
            let _ = rows::emit_line(
                ui,
                font,
                &pal,
                &LineDraw {
                    text: &s.text,
                    selected: &s.selected,
                    hits: &[],
                    flashed: &[],
                    washed: &[],
                    styled: &[],
                    carets,
                    escapes: &s.escapes,
                    caret_on: ui.caret_visible() || !s.insert,
                    access,
                    underlined: &[],
                    trailing: None,
                    trailing_at: None,
                    ghost: None,
                    hints: &[],
                    inserted: &[],
                    before: 0.0,
                    after: 0.0,
                    marks: &[],
                    form: None,
                    band: None,
                    sel_radius: s.sel_radius,
                    text_key: None,
                    icon_font: None,
                    hang: None,
                },
            );
        },
    );
}

pub(crate) fn draw_field(ui: &mut Ui<'_>, s: &FieldScene, keyed: bool, font: crate::look::Face) {
    let pal = s.pal;
    let scroller = ui.child_key("field");
    let geometry = ui.scroll_geometry(scroller);
    // A field's first frame has no geometry to follow the caret by: one
    // more frame, or a line typed before it (a paste, keys faster than
    // frames) waits for the next key to scroll.
    if keyed && geometry.is_none() {
        ui.request_frame_for("field geometry");
    }
    let want = geometry.filter(|_| keyed).map(|g| {
        let style = rows::mono(font, &pal);
        let head = s.head;
        let x0 = ui.measure_text(&s.text[..head], &style, None).width;
        // The bar, or the block's character — a cell past the end.
        let x1 = if s.insert {
            x0 + 2.0
        } else if head < s.text.len() {
            let next = rows::next_char(&s.text, head);
            ui.measure_text(&s.text[..next], &style, None).width
        } else {
            x0 + ui.measure_text(" ", &style, None).width
        };
        let off = g.offset.x;
        if x0 < off {
            x0
        } else if x1 > off + g.rect.w {
            x1 - g.rect.w
        } else {
            off
        }
    });
    let (carets, access): (&[(Range<usize>, Caret)], _) = if keyed {
        (&s.carets, s.access)
    } else {
        (&[], (None, None))
    };
    ui.with_keyed(
        "field",
        NodeSpec::row()
            .grow_width()
            .cross_align(Align::Center)
            .scroll_x()
            .scrollbar(kui_native::ScrollbarMode::Hidden),
        |ui| {
            let _ = rows::emit_line(
                ui,
                font,
                &pal,
                &LineDraw {
                    text: &s.text,
                    selected: &s.selected,
                    hits: &[],
                    flashed: &[],
                    washed: &[],
                    styled: &[],
                    carets,
                    escapes: &s.escapes,
                    caret_on: ui.caret_visible() || !s.insert,
                    access,
                    underlined: &[],
                    trailing: None,
                    trailing_at: None,
                    ghost: s.ghost.as_deref().map(|g| (s.head, g)),
                    hints: &[],
                    inserted: &[],
                    before: 0.0,
                    after: 0.0,
                    marks: &[],
                    form: None,
                    band: None,
                    sel_radius: s.sel_radius,
                    text_key: None,
                    icon_font: None,
                    hang: None,
                },
            );
        },
    );
    if let Some(x) = want {
        ui.set_scroll(scroller, Vec2::new(x, 0.0));
    }
}

impl Kawoosh {
    // ------------------------------------------------------------ view

    /// The selection's corner radius, `editor.selection_radius`: 0 is
    /// square. Above it, a selection's span backgrounds are rounded and
    /// kui joins them across lines into one shape (its F101).
    pub(crate) fn selection_radius(&self) -> f32 {
        self.ed
            .settings
            .get("editor.selection_radius")
            .and_then(kawoosh_editor::Setting::as_float)
            .unwrap_or(0.0)
            .max(0.0) as f32
    }

    /// A field's one line, drawn as a pane's row is (`rows::emit_line`):
    /// its selections, and when `keyed` — the keyboard is on it — a
    /// caret per selection, a bar in insert mode on kui's blink, a
    /// block otherwise, with `ghost` after the primary one. The line
    /// declares the caret, so kui's blink clock runs while the field
    /// has the keyboard; a field without it shows no caret, so one
    /// caret is on the screen at a time. A line wider than the field
    /// scrolls sideways under it, as little as keeps the primary caret
    /// in view, from where the last frame left it.
    pub(crate) fn field_line(
        &self,
        ui: &mut Ui<'_>,
        view: ViewId,
        keyed: bool,
        ghost: Option<&str>,
        font: crate::look::Face,
    ) {
        if let Some(scene) = self.field_scene(view, ghost) {
            draw_field(ui, &scene, keyed, font);
        }
    }

    /// What `field_line` draws of `view`'s field, gathered from the
    /// engine: its line as drawn (tabs, escapes), its selections, a
    /// caret per selection. What a Lua view's field is drawn from too
    /// (`fields::EngineDraw`), which draws without the app at hand.
    pub(crate) fn field_scene(&self, view: ViewId, ghost: Option<&str>) -> Option<FieldScene> {
        let v = self.ed.views.get(view)?;
        let buf = &self.ed.buffers[v.buffer];
        let text = buf.text();
        let drawn = Drawn::new(&text, self.ed.tabstop_in(v.buffer));
        let clip = |o: usize| drawn.to_drawn(o.min(text.len()));
        let caret_kind = if v.mode == Mode::Insert {
            Caret::Bar
        } else {
            Caret::Block
        };
        let mut selected: Vec<Range<usize>> = Vec::new();
        let mut carets: Vec<(Range<usize>, Caret)> = Vec::new();
        let mut access = (None, None);
        let primary = v.sels.primary();
        for s in v.sels.iter() {
            let r = s.range();
            let (rs, re) = if v.mode == Mode::Visual {
                (r.start, buf.next_char(r.end).max(r.end + 1))
            } else {
                (r.start, r.end)
            };
            if rs < re {
                let b = if re > text.len() {
                    drawn.text.len() + 1
                } else {
                    clip(re)
                };
                selected.push(clip(rs)..b);
            }
            let end = if caret_kind == Caret::Block {
                clip(buf.next_char(s.head))
            } else {
                clip(s.head)
            };
            let kind = if caret_kind == Caret::Block && *s != primary {
                Caret::Extra
            } else {
                caret_kind
            };
            carets.push((clip(s.head)..end, kind));
            if *s == primary {
                access.0 = Some(clip(s.head) as u32);
                if !s.is_empty() {
                    access.1 = Some(clip(s.anchor) as u32);
                }
            }
        }
        Some(FieldScene {
            head: clip(primary.head),
            text: drawn.text,
            escapes: drawn.escapes,
            selected,
            carets,
            access,
            insert: v.mode == Mode::Insert,
            ghost: ghost.map(str::to_string),
            sel_radius: self.selection_radius(),
            pal: self.pal,
        })
    }

    /// What a field of lines draws ([`kawoosh_editor::Editor::
    /// open_field_lines`]): [`Self::field_scene`] for each of its lines,
    /// a selection cut at each line's ends, a caret on the line its head
    /// is on — at a line's end when it is on the newline.
    pub(crate) fn field_scene_lines(&self, view: ViewId) -> Vec<FieldScene> {
        let Some(v) = self.ed.views.get(view) else {
            return Vec::new();
        };
        let buf = &self.ed.buffers[v.buffer];
        let text = buf.text();
        let tabstop = self.ed.tabstop_in(v.buffer);
        let insert = v.mode == Mode::Insert;
        let primary = v.sels.primary();
        let mut out = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            let end = start + line.len();
            let drawn = Drawn::new(line, tabstop);
            let clip = |o: usize| drawn.to_drawn(o.clamp(start, end) - start);
            let mut selected = Vec::new();
            let mut carets = Vec::new();
            let mut access = (None, None);
            let mut head = None;
            for s in v.sels.iter() {
                let r = s.range();
                let re = if v.mode == Mode::Visual {
                    buf.next_char(r.end).max(r.end + 1)
                } else {
                    r.end
                };
                // The newline selected: a cell past the line's end.
                let (rs, re) = (r.start.max(start), re.min(end + 1));
                if rs < re {
                    let b = if re > end {
                        drawn.text.len() + 1
                    } else {
                        clip(re)
                    };
                    selected.push(clip(rs)..b);
                }
                if !(start..=end).contains(&s.head) {
                    continue;
                }
                let kind = match (insert, *s == primary) {
                    (true, _) => Caret::Bar,
                    (false, true) => Caret::Block,
                    (false, false) => Caret::Extra,
                };
                let to = if insert {
                    clip(s.head)
                } else {
                    clip(buf.next_char(s.head))
                };
                carets.push((clip(s.head)..to, kind));
                if *s == primary {
                    head = Some(clip(s.head));
                    access.0 = Some(clip(s.head) as u32);
                    if !s.is_empty() {
                        access.1 = Some(clip(s.anchor) as u32);
                    }
                }
            }
            out.push(FieldScene {
                head: head.unwrap_or(0),
                text: drawn.text,
                escapes: drawn.escapes,
                selected,
                carets,
                access,
                insert,
                ghost: None,
                sel_radius: self.selection_radius(),
                pal: self.pal,
            });
            start = end + 1;
        }
        out
    }

    pub(crate) fn command_line(
        &self,
        ui: &mut Ui<'_>,
        hint: Option<crate::sequencer::SelectionHint>,
    ) {
        let pal = self.pal;
        let font = self.chrome.face;
        let small = self.chrome.small;
        let strip_h = self.chrome.strip_h;
        ui.with(
            NodeSpec::row()
                .grow_width()
                .height(strip_h)
                .bg(pal.bg)
                .pad_xy(8.0, 0.0)
                .cross_align(Align::Center),
            |ui| {
                if let (Some(field), Some(kind)) = (self.ed.prompt_view(), self.ed.prompt_kind()) {
                    ui.text(kind.sigil(), rows::mono(font, &pal).color(pal.command));
                    // The prompt's field: the editor's own line, with
                    // the completion's ghost after the caret, and the
                    // candidates as a row — the current one lit —
                    // clipped at the strip's end.
                    if self.ed.prompt_concealed() {
                        ui.text("••••••••", rows::mono(font, &pal).color(pal.command));
                        return;
                    }
                    let ghost = self.cmdline_ghost();
                    self.field_line(ui, field, true, ghost.as_deref(), font);
                    if kind == kawoosh_editor::Prompt::Build
                        && let Some(error) = self.sequencer.as_ref().and_then(|s| s.pattern_error())
                    {
                        ui.text_in_keyed(
                            "pattern error",
                            NodeSpec::row()
                                .max_width(ui.viewport().w * 0.5)
                                .tooltip(error),
                            error,
                            TextStyle::new(small).color(pal.command).ellipsis(),
                        );
                    } else if kind == kawoosh_editor::Prompt::Build && self.key_hints() {
                        let word = if ui.viewport().w >= 44. * small {
                            "Regex · ignores case · Enter to review"
                        } else {
                            "Enter to review"
                        };
                        ui.text_in_keyed(
                            "pattern hint",
                            NodeSpec::row().min_width(kui_native::Min::FIT),
                            word,
                            TextStyle::new(small).color(pal.dim).nowrap(),
                        );
                    }
                    let candidates = self
                        .cmd_completion
                        .as_ref()
                        // After a command's word the row shows before a
                        // letter is typed: its subcommands, what it takes.
                        .filter(|c| c.candidates.len() > 1 && (c.at > c.start || c.start > 0))
                        .map(|c| (c.candidates.clone(), c.index));
                    if let Some((cands, index)) = candidates {
                        // A strip that scrolls, each candidate at its own
                        // width — squeezed to share the row, they were a
                        // few letters each — the current one kept in view
                        // as `<C-n>` `<C-p>` walk it.
                        let mut current = None;
                        ui.with_keyed(
                            "candidates",
                            NodeSpec::row()
                                .grow_width()
                                .height(strip_h)
                                .pad_xy(16.0, 0.0)
                                .gap(12.0)
                                .cross_align(Align::Center)
                                .scroll_x()
                                .scrollbar(kui_native::ScrollbarMode::Hidden),
                            |ui| {
                                for (i, c) in cands.iter().enumerate().take(CANDIDATES_SHOWN) {
                                    let on = i == index;
                                    let color = if on { pal.fg } else { pal.dim };
                                    let key = ui.text_in_indexed(
                                        i as u64,
                                        NodeSpec::row().min_width(kui_native::Min::FIT),
                                        c,
                                        TextStyle::new(small).color(color).nowrap(),
                                    );
                                    if on {
                                        current = Some(key);
                                    }
                                }
                            },
                        );
                        if let Some(key) = current {
                            ui.reveal(key);
                        }
                    }
                    // What is said of the current candidate — a
                    // completer's description, the path a `%` names —
                    // at the strip's end, cut to a third of it.
                    if let Some(detail) = self.cmd_completion.as_ref().and_then(|c| c.detail()) {
                        let room = (ui.viewport().w / 3.0).max(80.0);
                        let style = TextStyle::new(small).color(pal.dim).nowrap().ellipsis();
                        let w = ui.measure_text(detail, &style, None).width.ceil().min(room);
                        ui.text_in(
                            NodeSpec::row().width(w).clip().label("candidate detail"),
                            detail,
                            style,
                        );
                    }
                    // A `:s` being typed: what `<CR>` would change, at
                    // the strip's end, counted up to a bound
                    // (substitute.md Decision 5).
                    if let Some(tally) = self.ed.substitute_tally() {
                        ui.leaf(NodeSpec::row().grow_width());
                        ui.text_in(
                            NodeSpec::row()
                                .min_width(kui_native::Min::FIT)
                                .label("substitute count"),
                            &tally.says(),
                            TextStyle::new(small).color(pal.dim).nowrap(),
                        );
                    } else if let Some(status) = self.ed.search_preview_status() {
                        ui.leaf(NodeSpec::row().grow_width());
                        ui.text_in(
                            NodeSpec::row()
                                .min_width(kui_native::Min::FIT)
                                .label("search preview status"),
                            status,
                            TextStyle::new(small).color(pal.dim).nowrap(),
                        );
                    }
                } else if !self.ed.message.is_empty() {
                    // One line in the strip's fixed height — wrapped, a
                    // long message painted its rest below the window —
                    // the whole of one that is cut on hover (and in
                    // `:messages`).
                    let msg = &self.ed.message;
                    let style = TextStyle::new(small).color(pal.dim).ellipsis();
                    let room = ui.viewport().w - 16.0;
                    let mut spec = NodeSpec::row().grow_width().label("message");
                    if msg.contains('\n') || ui.measure_text(msg, &style, None).width > room {
                        spec = spec.tooltip(msg);
                    }
                    ui.with(spec, |ui| ui.text(msg, style));
                } else if let Some(hint) = hint {
                    hint.draw(self, ui);
                } else if self.terms.copy_hint.is_some() {
                    ui.text_in_keyed(
                        "copy hint",
                        NodeSpec::row().grow_width(),
                        "/ search · q return to terminal",
                        TextStyle::new(small).color(pal.dim).ellipsis(),
                    );
                }
            },
        );
    }

    /// The tab's body: the tree, or the strip.
    pub(crate) fn render_tab(&mut self, ui: &mut Ui<'_>) {
        match self.layout.tab().layout.clone() {
            Kind::Tree(root) => {
                self.culled.clear();
                self.render_node(ui, &root, "");
            }
            Kind::Scroll(strip) => self.render_strip(ui, &strip),
        }
    }

    /// A pane whose column is far off the viewport draws its chrome —
    /// so its rect, its title and its hit region are the ones it
    /// would have — and an empty box where its rows would be. A
    /// screenful of rows is what a pane costs (`render_editor` shapes
    /// and highlights every one); the box is what makes a ribbon of a
    /// hundred columns cost what the two on screen cost. True when it
    /// filled the box, so the caller returns.
    fn culled(&mut self, ui: &mut Ui<'_>, pane: PaneId) -> bool {
        if !self.culled.contains(&pane) {
            return false;
        }
        ui.leaf(NodeSpec::column().fill().bg(self.pal.panel));
        true
    }

    /// Preferred text cells, cell width and room beside the text. The last
    /// column includes its drag handle inside its width.
    pub(crate) fn column_text_metrics(
        &self,
        pane: PaneId,
        face: crate::look::PaneFace,
        handle: f32,
    ) -> (u32, f32, f32) {
        let chrome = 2.0 + handle;
        match self.layout.content(pane) {
            Some(Content::Editor(v)) => {
                let id = self.ed.views[v].buffer;
                let preferred = self
                    .ed
                    .setting_in(id, "max_line_length")
                    .and_then(kawoosh_editor::Setting::as_int)
                    .filter(|n| *n > 0)
                    .unwrap_or(110) as u32;
                let gutter = rows::gutter_w(
                    face.cell.0,
                    self.ed.buffers[id].line_count(),
                    self.marks.any(id),
                    self.ed.blame_width(id),
                );
                (preferred, face.cell.0, gutter + chrome)
            }
            Some(Content::Terminal(_)) => (110, face.grid.0, chrome),
            _ => (110, face.cell.0, chrome),
        }
    }

    /// The strip (scrolling-tab.md Decisions 3 and 4): one `scroll_x`
    /// row per tab — keyed by the tab's `id`, so each keeps the offset
    /// kui retains for it wherever it moves along the row — a keyed column per `Column` at its text width or
    /// viewport fraction, a draggable gap after each — the last
    /// column's too, at its right edge.
    ///
    /// **The ribbon is what moves.** The row declares a `transition`,
    /// so the offset a reveal takes it to is eased over `layout.ribbon_ms`
    /// (kui F80, asked for from here) while the thumb, the wheel and a
    /// swipe — the hand's own, which must never lag a finger — land
    /// whole and drop any leg in flight. A column's width eases with it
    /// — the width, the room at the ribbon's ends and the offset all
    /// `layout.ribbon_ms` on one curve, begun on the frame the key changed
    /// them, the offset read off the model rather than off the frame
    /// before — so a column resized against the viewport's edge keeps
    /// to it (scrolling-tab.md, 2026-10-29). A width is an input to
    /// layout, so the neighbours are laid out from the eased width each
    /// frame and nothing retargets, which `slide` did: no column
    /// carries one, since `slide` eases a node's *viewport* position, so
    /// a column carrying one eases the ribbon's scrolling too — the lag
    /// under the scrollbar's thumb, found 2026-09-22 — and cannot tell
    /// the two apart. A column's place in the order still snaps.
    ///
    /// What is left is a column arriving in a strip already on show: it
    /// comes in from a third of its width away and fades up, the same
    /// `layout.ribbon_ms`, so it lands as the ribbon does. The strip's first
    /// frame (a conversion, a restore, a tab switched to) does neither,
    /// those columns not being arrivals. A closing one goes at once: an
    /// `exit` fade would replay on a tab switch too, kui playing a
    /// ghost whether or not its ancestors survived.
    ///
    /// None of it costs a keystroke: kui hands a key to the sink that
    /// holds focus wherever the frame drew it (its F79, also asked for
    /// from here — before it, a key typed at a column an animation had
    /// not finished moving fell on the floor).
    ///
    /// On a frame the strip's shape changed — the focus, the order, a
    /// width, the tab — the focused column is revealed, so a column
    /// widened at the right edge comes wholly into view; `zs` `ze` `zz`
    /// (`strip left` / `right` / `center`) and `layout.scroll.center`
    /// put it at an edge or in the middle instead.
    pub(crate) fn render_strip(&mut self, ui: &mut Ui<'_>, strip: &Strip) {
        let vw = ui.viewport().w.max(1.0);
        let gap = self.strip_gap();
        let ribbon_ms = ribbon_ms(&self.ed);
        let focused = self.layout.focused();
        let fi = strip.column_of(focused);
        let n = strip.columns.len();
        let widths: Vec<f32> = strip
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut panes = Vec::new();
                c.node.panes(&mut panes);
                panes
                    .into_iter()
                    .map(|pane| {
                        let pf = self.pane_face(ui, pane);
                        let handle = if i + 1 == n { gap } else { 0.0 };
                        let (preferred, cell, chrome) = self.column_text_metrics(pane, pf, handle);
                        c.width.pixels(vw, preferred, cell, chrome)
                    })
                    .fold(120.0, f32::max)
            })
            .collect();
        let on_show = strip
            .columns
            .iter()
            .any(|c| self.strip_known.contains(&c.id));
        let arriving = on_show
            && strip
                .columns
                .iter()
                .any(|c| !self.strip_known.contains(&c.id));
        // The tab's own number, not its place: a tab closed or moved
        // before it leaves its ribbon, its room and its shape as they
        // were, rather than starting over from the left edge and
        // gliding back to the focus.
        let tab = self.layout.tab().id;
        // The shape a reveal answers to, read before the columns are
        // declared: whether they slide this frame is the same
        // question.
        let shape = StripShape {
            tab,
            focused,
            column: fi,
            columns: strip
                .columns
                .iter()
                .zip(&widths)
                .map(|(c, w)| (c.id, *w as u32))
                .collect(),
        };
        if self.strip_seen.as_ref() != Some(&shape) {
            self.strip_seen = Some(shape);
            self.strip_settling = STRIP_SETTLING;
        }
        let settling = self.strip_settling > 0 && self.dragging.is_none();
        // Where each column starts along the ribbon, and how long the
        // columns are, before any room past the ends.
        let lefts: Vec<f32> = widths
            .iter()
            .scan(0.0, |x, w| {
                let at = *x;
                *x += w + gap;
                Some(at)
            })
            .collect();
        let span = widths.iter().sum::<f32>() + gap * n.saturating_sub(1) as f32;
        // Keyed by its tab: each tab's ribbon is its own scroller.
        let strip_key = ui.child_key("strip").index(tab);
        let always = self.ed.settings.str("layout.scroll.center") == Some("always");
        let align = self
            .strip_align
            .take()
            .or(always.then_some(StripAlign::Center));
        // Where an alignment puts column `i`'s left edge in the
        // viewport.
        let edge = |a: StripAlign, i: usize| match a {
            StripAlign::Left => 0.0,
            StripAlign::Right => vw - widths[i],
            StripAlign::Center => (vw - widths[i]) / 2.0,
        };
        // The room past each end that puts column `i` there, which the
        // ribbon's own length may not: the offset it takes is `lead +
        // lefts[i] - edge`, never below zero, and the ribbon must run a
        // viewport past that.
        let needs = |a: StripAlign, i: usize| {
            let at = edge(a, i);
            (at - lefts[i], lefts[i] - at + vw - span)
        };
        let (lead, trail) = if always {
            // Every column centred in its turn: room for all of them,
            // so it does not change as the focus walks.
            (0..n).fold((0.0f32, 0.0f32), |(l, t), i| {
                let (nl, nt) = needs(StripAlign::Center, i);
                (l.max(nl), t.max(nt))
            })
        } else {
            let ids: Vec<u64> = strip.columns.iter().map(|c| c.id).collect();
            let mut room = self
                .strip_room
                .take()
                .filter(|r| r.tab == tab && r.columns == ids)
                .unwrap_or(StripRoom {
                    tab,
                    columns: ids,
                    lead: 0.0,
                    trail: 0.0,
                });
            if let (Some(a), Some(i)) = (align, fi) {
                let (nl, nt) = needs(a, i);
                room.lead = room.lead.max(nl / vw);
                room.trail = room.trail.max(nt / vw);
            }
            // Under a gap drag a scrolled ribbon runs a viewport past
            // its offset whatever its columns come to, the room after
            // the last one taking what a column gives up: a ribbon
            // grown shorter than that is scrolled back under the
            // pointer, and the column's edge moving feeds the width
            // the drag measures.
            let offset = ui.scroll_offset(strip_key).x;
            if offset > 0.5
                && self
                    .dragging
                    .as_deref()
                    .is_some_and(|p| p.starts_with("gap"))
            {
                room.trail = ((offset + vw - span) / vw - room.lead).max(0.0);
            }
            let px = (room.lead * vw, room.trail * vw);
            if room.lead > 0.0 || room.trail > 0.0 {
                self.strip_room = Some(room);
            }
            px
        };
        let (lead, trail) = (lead.max(0.0).round(), trail.max(0.0).round());
        let overflows = lead + span + trail > vw + 0.5;
        // The widths, the room at the ends and the offset a reveal
        // takes the ribbon to ease together, on one clock: all of them
        // `layout.ribbon_ms` on kui's one curve, begun on the frame the key
        // changed them, so every column's edges move as the ribbon
        // does and a column resized against the viewport's edge stays
        // against it. Not under a gap drag, whose width is the hand's,
        // nor on a frame the viewport or the gap changed, nor on a
        // ribbon's first frame: those land whole.
        let length = lead + span + trail;
        let now = ui.now();
        let eases = self.dragging.is_none()
            && self
                .strip_frame
                .is_some_and(|f| f.tab == tab && f.vw == vw && f.gap == gap);
        // kui clamps a scroller's offset, and an eased leg's start,
        // to the content each frame lays out, so a ribbon whose length
        // eases would have the offset cut off its curve: short of a
        // new end it grew to, or dragged back with an end it shrank
        // from. Room past the end, as much as the length moved, keeps
        // either clamp off the leg, and is let go when the ease is
        // over. An arriving column is at its width on its first frame,
        // and needs none.
        let moved = match self.strip_frame {
            Some(f) if eases && !arriving => (length - f.length).abs(),
            _ => 0.0,
        };
        self.strip_frame = Some(StripFrame {
            tab,
            vw,
            gap,
            length,
        });
        let held = self
            .strip_slack
            .filter(|(_, until)| eases && now < *until)
            .map_or(0.0, |(px, _)| px);
        self.strip_slack = (held + moved > 0.0).then(|| {
            let until = if moved > 0.0 {
                now + ribbon_ms as f64 / 1000.0
            } else {
                self.strip_slack.map_or(now, |(_, until)| until)
            };
            (held + moved, until)
        });
        let slack = match self.strip_slack {
            Some((px, until)) => {
                ui.request_frame_at(until);
                px.ceil()
            }
            None => 0.0,
        };
        let ease = |spec: NodeSpec| {
            if eases {
                spec.transition(ribbon_ms)
            } else {
                spec
            }
        };
        // Which columns are worth their rows this frame: the ones the
        // ribbon's offset puts within half a viewport of it, and the
        // focused one wherever it is. Read from the model — the widths
        // and the retained offset — so a column swiped into view has
        // its rows on the frame it arrives, rather than one frame
        // later as a drawn rect would give. Not while anything moves:
        // a sliding column is drawn between two places, and only the
        // one it is going to is known here.
        self.culled.clear();
        if !settling && !arriving {
            // Where the ribbon *is*, which during a glide is not where
            // it is going (kui F80): the geometry answers the drawn
            // offset, and describes the frame before, which the half a
            // viewport of slack covers.
            let key = strip_key;
            let offset = ui
                .scroll_geometry(key)
                .map(|g| g.offset.x)
                .unwrap_or_else(|| ui.scroll_offset(key).x);
            for (i, col) in strip.columns.iter().enumerate() {
                let x0 = lead + lefts[i] - offset;
                let x1 = x0 + widths[i];
                if Some(i) == fi || (x1 > -vw * 0.5 && x0 < vw * 1.5) {
                    continue;
                }
                let mut ps = Vec::new();
                col.node.panes(&mut ps);
                self.culled.extend(ps);
            }
        }
        let row = ui.with_key(
            strip_key,
            NodeSpec::row()
                .fill()
                .scroll_x()
                // The ribbon glides to the column a key reveals (kui's
                // F80, asked for from here); a swipe is the hand's and
                // lands whole.
                .transition(ribbon_ms)
                // The bar in a band of its own under the columns, never
                // over a pane's last row, and only while there is
                // anything to scroll: no empty band under one column.
                .scrollbar(if overflows {
                    kui_native::ScrollbarMode::Visible
                } else {
                    kui_native::ScrollbarMode::Hidden
                })
                .padding(kui_native::Edges {
                    b: if overflows { STRIP_BAR } else { 0.0 },
                    ..Default::default()
                })
                .cross_align(Align::Start)
                .label("strip"),
            |ui| {
                // Declared at no width too, so room that comes or goes
                // eases with the columns.
                let room = |px: f32| ease(NodeSpec::column().width(px).grow_height());
                ui.leaf_keyed("lead", room(lead));
                for (i, col) in strip.columns.iter().enumerate() {
                    let px = widths[i];
                    // A closed column fades where it stood; one that goes
                    // with its strip — a tab switched away, `:layout
                    // tree` — goes at once, its parent gone too (kui
                    // DX19).
                    let mut wrap = NodeSpec::column()
                        .grow_height()
                        .transition(ribbon_ms)
                        .exit(Enter::default().opacity(0.0));
                    if arriving && !self.strip_known.contains(&col.id) {
                        wrap = wrap.enter(Enter::from((px / 3.0).min(200.0), 0.0).opacity(0.0));
                    }
                    // The gap after a column drags its width. The last
                    // column's is inside the column — its width and its
                    // key — so a lone full column is the viewport and
                    // no more, and a reveal brings the handle with it.
                    let last = i + 1 == n;
                    let handle = |ui: &mut Ui<'_>| {
                        widgets::splitter(
                            ui,
                            &format!("gap{}", col.id),
                            Dir::Row,
                            gap,
                            Msg::Split {
                                path: format!("gap{i}"),
                                dir: Along::H,
                                vw: Some(vw),
                            },
                        );
                    };
                    ui.with_keyed(&format!("col{}", col.id), wrap, |ui| {
                        ui.with(ease(NodeSpec::row().width(px).grow_height()), |ui| {
                            ui.with(NodeSpec::column().grow_width().grow_height(), |ui| {
                                self.render_node(ui, &col.node, &format!("{i}/"))
                            });
                            if last {
                                handle(ui);
                            }
                        });
                    });
                    if !last {
                        handle(ui);
                    }
                }
                ui.leaf_keyed("trail", room(trail));
                if slack > 0.0 {
                    ui.leaf_keyed("slack", NodeSpec::column().width(slack).grow_height());
                }
            },
        );
        self.strip_known.extend(strip.columns.iter().map(|c| c.id));
        // Asked on the frame the shape changed, from the widths and
        // the room this frame declares, so the ribbon's leg starts with
        // the widths' and on their curve; a column in view asks for no
        // move. Not under a gap drag: the offset moving under the
        // pointer would feed the width it is measuring.
        if settling || align.is_some() {
            self.strip_settling = self.strip_settling.saturating_sub(1);
            if let Some(i) = fi {
                let at = ui.scroll_offset(row).x;
                let x = match align {
                    Some(a) => lead + lefts[i] - edge(a, i),
                    // A column the viewport has no room around — a
                    // full one — is put where it fits, and stays: kui's
                    // reveal wants `REVEAL_MARGIN` clear at both of a
                    // node's edges, which such a column has at one or
                    // the other, so every reveal took it to the edge
                    // the last one left — the ribbon a little to the
                    // side each time the keyboard moved inside the
                    // column.
                    None if widths[i] + 2.0 * REVEAL_MARGIN > vw => {
                        lead + lefts[i] - edge(StripAlign::Center, i)
                    }
                    // kui's reveal, read off the model: it would
                    // measure the rects the last frame laid out, from
                    // before a width step, and aim the ribbon at where
                    // the column was rather than where it is going.
                    None => {
                        let x0 = lead + lefts[i] - REVEAL_MARGIN;
                        let x1 = lead + lefts[i] + widths[i] + REVEAL_MARGIN;
                        if x0 < at {
                            x0
                        } else if x1 > at + vw {
                            x1 - vw
                        } else {
                            at
                        }
                    }
                };
                // No further than the ribbon's new end, so a ribbon
                // that came out shorter eases back with its widths
                // rather than being cut back whole by kui's clamp —
                // at once, or when the room held past the end goes.
                let x = x.min(length - vw).max(0.0);
                if x != at {
                    ui.set_scroll(row, Vec2::new(x, 0.0));
                }
            }
        }
    }

    /// Where the keyboard is along a strip, for the status line: a
    /// mark per column, the focused one filled — Nerd Fonts' squares,
    /// drawn a cell each in `font.icons` (completion.md Decision 9) —
    /// so a column off the viewport is not out of mind. Empty for a
    /// tree.
    pub(crate) fn strip_marks(&self) -> String {
        let Some(s) = self.layout.tab().strip() else {
            return String::new();
        };
        let at = s.column_of(self.layout.tab().focused);
        (0..s.columns.len())
            .map(|i| {
                if Some(i) == at {
                    STRIP_FOCUSED
                } else {
                    STRIP_COLUMN
                }
            })
            .collect()
    }

    /// The gap between a strip's columns (`layout.gap`, px; the
    /// divider's width by default).
    pub(crate) fn strip_gap(&self) -> f32 {
        self.ed
            .settings
            .int("layout.gap")
            .map(|g| g.clamp(0, 64) as f32)
            .unwrap_or(DIVIDER)
    }

    pub(crate) fn render_node(&mut self, ui: &mut Ui<'_>, node: &Node, path: &str) {
        match node {
            Node::Pane(id) => self.render_pane(ui, *id),
            Node::Split { dir, ratio, a, b } => {
                let spec = match dir {
                    SplitDir::H => NodeSpec::row(),
                    SplitDir::V => NodeSpec::column(),
                };
                let ratio = ratio.clamp(0.1, 0.9);
                let grow = |f: f32| match dir {
                    SplitDir::H => NodeSpec::column().width(Sizing::Grow(f)).grow_height(),
                    SplitDir::V => NodeSpec::column().grow_width().height(Sizing::Grow(f)),
                };
                ui.with(spec.fill(), |ui| {
                    ui.with_keyed("a", grow(ratio), |ui| {
                        self.render_node(ui, a, &format!("{path}a"))
                    });
                    let (along, name) = match dir {
                        SplitDir::H => (Dir::Row, Along::H),
                        SplitDir::V => (Dir::Column, Along::V),
                    };
                    widgets::splitter(
                        ui,
                        "divider",
                        along,
                        DIVIDER,
                        Msg::Split {
                            path: path.to_string(),
                            dir: name,
                            vw: None,
                        },
                    );
                    ui.with_keyed("b", grow(1.0 - ratio), |ui| {
                        self.render_node(ui, b, &format!("{path}b"))
                    });
                });
            }
        }
    }

    pub(crate) fn render_pane(&mut self, ui: &mut Ui<'_>, pane: PaneId) {
        // A span a pane on kui's recording, named by its kind — names are
        // a recording's to keep, and a buffer's or a title's are without
        // end; a Lua pane by its view, which a plugin named.
        let name = match self.layout.content(pane) {
            Some(Content::Editor(_)) => "pane: editor".to_string(),
            Some(Content::Terminal(_)) => "pane: terminal".to_string(),
            Some(Content::Lua(n)) => format!("pane: lua {n}"),
            Some(Content::Undo) => "pane: undo".to_string(),
            Some(Content::Memory) => "pane: memory".to_string(),
            None => "pane".to_string(),
        };
        let span = ui.core().span_begin(&name);
        self.render_pane_inner(ui, pane);
        ui.core().span_end(span);
    }

    fn render_pane_inner(&mut self, ui: &mut Ui<'_>, pane: PaneId) {
        let title_bar = crate::perf::Laps::begin(ui.core(), "title bar");
        let pal = self.pal;
        let focused = self.layout.focused() == pane;
        let content = self.layout.content(pane);
        let (name, modified) = match &content {
            Some(Content::Editor(v)) => {
                let b = self.ed.buffer_of(*v);
                (b.name.clone(), b.modified)
            }
            Some(Content::Terminal(t)) => {
                let title = self.term_title(*t);
                // Echo off at a prompt: a password is being typed
                // (docs/design/secrets.md Decision 4).
                let password = self.terms.map.get(t).is_some_and(|t| t.password_prompt());
                (
                    if password {
                        format!("password · {title}")
                    } else {
                        title
                    },
                    false,
                )
            }
            Some(Content::Lua(n)) => (n.clone(), false),
            // Named for the buffer it follows.
            Some(Content::Undo) => (
                match self.undo.view.filter(|v| self.ed.views.contains_key(*v)) {
                    Some(v) => format!("undo · {}", self.ed.buffer_of(v).name),
                    None => "undo".into(),
                },
                false,
            ),
            Some(Content::Memory) => ("memory".into(), false),
            None => ("?".into(), false),
        };
        // A dock task of another project than the one in front says
        // whose it is (workspaces.md Decision 9).
        let name = match self.dock_project(pane) {
            Some(p) => format!("{p} · {name}"),
            None => name,
        };
        // The symbols the caret is in, after the name (breadcrumbs.md).
        let crumbs = match &content {
            Some(Content::Editor(v)) => self.crumbs_of(*v),
            _ => Vec::new(),
        };
        let width = self.layout.rects.get(&pane).map_or(0.0, |r| r.w - 2.0);
        // The way to the pane's key legend, at the bar's end, for a pane
        // whose view draws one (icons.md Decision 7): `⌥/ keys`, or
        // `⌥/ hide keys` while its rows carry it whole.
        let legend = self
            .legends
            .borrow()
            .has(pane)
            .then(|| self.legend_full(pane));
        // A pane goes where its title bar is dragged: in the tab, in
        // the dock, or from one into the other (`Layout::move_pane`).
        let dragged = self.pane_drag.is_some_and(|(p, _, _)| p == pane);
        let drop = self
            .pane_drag
            .and_then(|(p, x, y)| self.layout.drop_at(x, y).filter(|(t, _)| *t != p))
            .filter(|(t, _)| *t == pane)
            .map(|(_, d)| d);
        // The close button, at the bar's very end, drawn while the pointer
        // is on the bar and no other time, the focused pane's as any
        // other's; its room is kept, so nothing in the bar moves when it
        // comes. The bar, its crumbs, its legend hint and the button are
        // one hover group: the pointer is on one of them at a time, and
        // the button must stay while the pointer goes to it. None on the
        // launcher alone, which does not close, nor under a pane's drag.
        let group = title_group(pane);
        let closable = self.layout.visible_panes().len() > 1 || self.launcher_pane() != Some(pane);
        let close_shown = closable
            && self.pane_drag.is_none()
            && ui.is_group_hovered(NodeSpec::hover_group_id(&group));
        ui.with_key(
            ui.child_key("pane").index(pane),
            NodeSpec::column()
                .fill()
                .bg(pal.panel)
                .clip()
                // One frame for every pane, focused or not: the focus is
                // the title bar's (its band and its bright name). An
                // accent frame met the strip's scrollbar and the last
                // row's underlines along the pane's foot, and read as a
                // glitch there.
                .border(1.0, pal.border)
                // Inside the frame, as the sizes below (`r.w - 2.0`)
                // reckon: kui's border insets nothing, so the title bar
                // painted over it while rows without a background let
                // it show — a divider wider beside the rows than
                // beside the title.
                .pad(1.0)
                .on_layout(Msg::Layout { pane }),
            |ui| {
                // The title bar: a click focuses, a drag moves the pane.
                let mut title = NodeSpec::row()
                    .grow_width()
                    .height(self.chrome.pane_title_h)
                    .bg(if dragged {
                        pal.accent.with_alpha(0.3)
                    } else if focused {
                        pal.strip
                    } else {
                        pal.bg
                    })
                    .pad_xy(8.0, 0.0)
                    .gap(6.0)
                    .cross_align(Align::Center)
                    .on_click(Msg::Title { pane })
                    // The pane's menu whatever the pane holds; its body
                    // has its own (an editor's, a terminal's), or kui's
                    // over a Lua view's fields and text (`menus.rs`).
                    .on_context_menu(Msg::PaneMenu { pane, title: true })
                    .on_menu(Msg::Menu)
                    .keep_focus()
                    .hover_group(&group)
                    .label(name.as_str());
                title = title.on_drag(Msg::PaneDrag { pane }).cursor(if dragged {
                    kui_native::CursorShape::Grabbing
                } else {
                    kui_native::CursorShape::Grab
                });
                ui.with(title, |ui| {
                    // One line whatever the name: in the bar's fixed
                    // height a wrapped name painted its second line
                    // over the pane's rows. A path is cut to its room
                    // first, as the status line cuts one; the ellipsis
                    // takes what still does not fit.
                    let style = TextStyle::new(self.chrome.small)
                        .color(if focused { pal.fg } else { pal.dim })
                        .ellipsis();
                    let dot = if modified { 18.0 } else { 0.0 };
                    // The innermost crumb keeps a little of the room.
                    let reserve = crumbs.last().map_or(0.0, |c| {
                        ui.measure_text("›", &style, None).width
                            + 12.0
                            + ui.measure_text(&c.name, &style, None).width.min(80.0)
                    });
                    let hint_style = TextStyle::new(self.chrome.small).color(pal.faint);
                    let hint = legend.map_or(0.0, |full| {
                        let word = if full { "hide keys" } else { "keys" };
                        ui.measure_text(word, &hint_style, None).width + 48.0
                    });
                    let side = (self.chrome.small * 1.3).round();
                    let close = if closable { side + 6.0 } else { 0.0 };
                    // The plugins' contributions to the bar (docs/design/
                    // plugin-extensions.md Decision 3), as wide as they
                    // were laid out last frame.
                    let slot_w = if self.scripting.contributed.contains(PANE_SLOT) {
                        ui.layout_of(ui.child_key(PANE_SLOT_ROW))
                            .map_or(0.0, |r| r.w + 6.0)
                    } else {
                        0.0
                    };
                    let hint = hint + close + slot_w;
                    let name_room = width - 16.0 - dot - reserve - hint;
                    let name = fit_title(&name, |s| {
                        ui.measure_text(s, &style, None).width <= name_room
                    });
                    ui.text(&name, style);
                    if modified {
                        let set = self.icons.borrow();
                        crate::icons::icon(ui, &set, "dot", self.chrome.small, pal.command);
                    }
                    if !crumbs.is_empty() {
                        let room =
                            width - 16.0 - ui.measure_text(&name, &style, None).width - dot - hint;
                        self.breadcrumbs(ui, pane, &crumbs, room, focused);
                    }
                    let contributed = self.scripting.contributed.contains(PANE_SLOT);
                    if legend.is_some() || closable || contributed {
                        ui.leaf(NodeSpec::row().grow_width());
                    }
                    let kind = match &content {
                        Some(Content::Editor(_)) => "editor",
                        Some(Content::Terminal(_)) => "terminal",
                        Some(Content::Lua(_)) => "lua",
                        Some(Content::Undo) => "undo",
                        Some(Content::Memory) => "memory",
                        None => "",
                    };
                    self.contributed(
                        ui,
                        PANE_SLOT_ROW,
                        PANE_SLOT,
                        vec![
                            ("pane", kui_native::Value::Int(pane as i64)),
                            ("kind", kui_native::Value::from(kind)),
                            ("focused", kui_native::Value::Bool(focused)),
                        ],
                        6.0,
                    );
                    if let Some(full) = legend {
                        crate::legends::toggle(
                            ui,
                            &self.icons.borrow(),
                            pane,
                            full,
                            &crate::legends::LegendStyle {
                                keys: crate::icons::KeyStyle::new(
                                    TextStyle::new(self.chrome.small).color(pal.dim),
                                    pal.border,
                                ),
                                words: hint_style,
                                hover: pal.hover,
                            },
                            Some(&title_group(pane)),
                            self.legend_key(pane),
                        );
                    }
                    if close_shown {
                        // Its own colour under the pointer alone: a
                        // group's hover lights every member.
                        let on = ui.is_hovered(ui.child_key("close"));
                        let mut close = crate::icons::icon_box(side)
                            .radius(3.0)
                            .hover_group(&group)
                            .cursor(kui_native::CursorShape::Default)
                            .on_click(Msg::PaneClose { pane })
                            .label("close pane");
                        if on {
                            close = close.bg(pal.hover);
                        }
                        ui.with_keyed("close", close, |ui| {
                            crate::icons::icon(
                                ui,
                                &self.icons.borrow(),
                                "close",
                                self.chrome.small.round(),
                                if on { pal.fg } else { pal.dim },
                            );
                        });
                    } else if closable {
                        // Its room, kept.
                        ui.leaf(NodeSpec::row().size(side, side));
                    }
                });
                // Where the dragged pane would land here: the whole pane
                // for a swap, the half on the side it would take.
                if let Some(drop) = drop {
                    let (x, y, w, h) = match drop {
                        Drop::Swap => (Align::Start, Align::Start, 1.0, 1.0),
                        Drop::Left => (Align::Start, Align::Start, 0.5, 1.0),
                        Drop::Right => (Align::End, Align::Start, 0.5, 1.0),
                        Drop::Up => (Align::Start, Align::Start, 1.0, 0.5),
                        Drop::Down => (Align::Start, Align::End, 1.0, 0.5),
                    };
                    ui.leaf_keyed(
                        "drop",
                        NodeSpec::column()
                            .float(FloatConfig::parent().inside(x, y))
                            .width(Sizing::Percent(w))
                            .height(Sizing::Percent(h))
                            .bg(pal.accent.with_alpha(0.25))
                            .border(2.0, pal.accent)
                            .label("drop"),
                    );
                }
                title_bar.end(ui.core());
                // The keys' view in the mode its drawing wants: pane mode
                // on a canvas, normal on one a canvas left (`:bd`) — as
                // drawn, before any key, so the status says it.
                if let Some(Content::Editor(v)) = &content
                    && focused
                    && self.ed.prompt_view().is_none()
                {
                    self.canvas_mode(*v);
                }
                match &content {
                    // A `.kdraw` buffer drawn as its diagram (`canvas.rs`).
                    Some(Content::Editor(v)) if self.diagram_drawn(*v) => {
                        if !self.culled(ui, pane) {
                            self.render_canvas(ui, pane, *v, focused);
                        }
                    }
                    // A buffer wearing a header (`headers.rs`): the view
                    // over the text, the keys the field's while it has one.
                    Some(Content::Editor(v)) => match self.header_of(*v).cloned() {
                        Some(h) => {
                            let up = focused && self.header_keyed(pane);
                            self.render_header(ui, pane, &h, up);
                            self.render_editor(ui, pane, *v, focused && !up);
                        }
                        None => self.render_editor(ui, pane, *v, focused),
                    },
                    Some(Content::Terminal(t)) => self.render_terminal(ui, pane, *t, focused),
                    Some(Content::Lua(n)) => self.render_lua_pane(ui, pane, n, focused),
                    Some(Content::Undo) => self.render_undo(ui, pane, focused),
                    Some(Content::Memory) => self.render_memory(ui, pane, focused),
                    None => {}
                }
            },
        );
    }

    pub(crate) fn render_terminal(
        &mut self,
        ui: &mut Ui<'_>,
        pane: PaneId,
        id: TermId,
        focused: bool,
    ) {
        if self.culled(ui, pane) {
            return;
        }
        let mut laps = crate::perf::Laps::begin(ui.core(), "terminal: fit");
        let pal = self.pal;
        // The pane's face: the window's, or its own size
        // (pane-settings.md Decision 4); the grid's cell with it.
        let pf = self.pane_face(ui, pane);
        let font = pf.face;
        let pad = 4.0;
        let (w, h) = self
            .layout
            .rects
            .get(&pane)
            .map(|r| {
                (
                    r.w - 2.0 - 2.0 * pad,
                    r.h - self.chrome.pane_title_h - 2.0 - 2.0 * pad,
                )
            })
            .unwrap_or((800.0, self.body_h - self.chrome.pane_title_h));
        self.fit_terminal(id, w, h);
        laps.to(ui.core(), "terminal: images");
        // Kitty's images on its screen (`term_images.rs`).
        let shown = self.term_image_boxes(ui, id);
        laps.to(ui.core(), "terminal: screen copy");
        let Some(term) = self
            .terms
            .map
            .get(&id)
            .filter(|_| !self.terms.preparing(id))
        else {
            // A reserved terminal is already the focused pane while its
            // project environment loads. Its keys must reach the input
            // queue rather than the editor sink that was here before.
            let tag = Msg::Term { pane };
            let sink = ui.with_keyed(
                "term",
                NodeSpec::column()
                    .fill()
                    .pad(pad)
                    .clip()
                    .on_key(tag.clone())
                    .key_up()
                    .modifier_keys()
                    .on_focus(tag.clone())
                    .on_click(tag)
                    .focus_ring(kui_native::Color::TRANSPARENT)
                    .cursor(kui_native::CursorShape::Text)
                    .label("terminal"),
                |_| {},
            );
            if focused {
                self.focus_sink(ui, sink);
            }
            laps.end(ui.core());
            return;
        };
        // The palette is the frame's (`sync_term_palettes`).
        let private = self.private_terminal(id);
        // A pane that changes privacy must not inherit a native selection.
        let grid_key = if private { "private cells" } else { "cells" };
        let mut screen = term.screen();
        if private && let Some(sel) = self.terms.selection_for(id) {
            for row in 0..screen.rows {
                if let Some((lo, hi)) = sel.cols_on(screen.origin_line + row as u64, screen.cols) {
                    let base = row * screen.cols;
                    for cell in &mut screen.cells[base + lo..base + hi] {
                        cell.bg = pal.select.to_hex();
                    }
                }
            }
        }
        laps.to(ui.core(), "terminal: links");
        let cursor = screen.cursor.map(|(r, c, shape)| {
            (
                r,
                c,
                shape,
                if focused {
                    pal.accent
                } else {
                    pal.accent.with_alpha(0.4)
                },
            )
        });
        let grid = kui_native::CellGrid {
            rows: screen.rows,
            cols: screen.cols,
            cells: &screen.cells,
            style: rows::mono(font, &pal),
            cursor,
            origin_line: screen.origin_line,
        };
        let tag = Msg::Term { pane };
        // A program reporting the mouse gets drags as reports and no cell
        // selection — unless shift is held, the terminal convention for
        // "my selection, not yours".
        // ⌘ is kawoosh's on the mouse whatever the program asked
        // (terminal-keys.md Decision 6): a report has no bit for it, so a
        // ⌘-click was a plain click to the program and never a link.
        let reporting = term.wants_mouse() && !self.mods.shift && !self.mods.super_key;
        let drag_tag = Msg::TermMouse { pane };
        // Scrolled away from the prompt: a scrollbar down the right edge,
        // the thumb where the view is in the history, and a badge with
        // what lies below and the way back.
        let (offset, history, rows_n) = (term.display_offset(), term.history_size(), screen.rows);
        // A page up and a short pause. Track the row being read rather
        // than the distance from the end, which grows as output arrives.
        let show_end = focused && offset > 0 && {
            let view = self.ed.pane_view();
            self.term_end_available(id, view)
        };
        let mut offer_copy = false;
        if focused && !self.terms.used_copy_mode {
            let top = history.saturating_sub(offset);
            if offset == 0
                || offset + 1 < rows_n
                || term.is_alt_screen()
                || term.password_prompt()
                || self.terms.escape.is_some()
                || self.ed.prompt_view().is_some()
                || self.term_raw(id)
                || !self.ed.settings.bool("whichkey").unwrap_or(true)
            {
                self.terms.copy_pause = None;
            } else {
                let until = match self.terms.copy_pause {
                    Some((t, row, until)) if t == id && row == top => until,
                    _ => ui.now() + 0.5,
                };
                self.terms.copy_pause = Some((id, top, until));
                if ui.now() < until {
                    ui.request_frame_at(until);
                } else {
                    let view = self.ed.pane_view();
                    offer_copy = self.term_escape_key().as_deref() != Some("<C-X>")
                        && self.normal_key_runs(view, "<C-S-x>", "scrollback");
                }
            }
        }
        let sink = ui.with_keyed(
            "term",
            NodeSpec::column()
                .fill()
                .pad(pad)
                .clip()
                .on_key(tag.clone())
                // Releases and the modifier keys alone too, for kitty's
                // keyboard protocol (terminal-keys.md Decision 5): a
                // program that pushed no flags hears neither.
                .key_up()
                .modifier_keys()
                // A press in the grid starts a selection, not a click,
                // and takes kui's keyboard here: the pane follows it
                // (`on_event_with`'s `focus`).
                .on_focus(tag.clone())
                // A click past the grid's last cell focuses too.
                .on_click(tag.clone())
                // The pane's title bar shows where the keys are; kui's
                // ring around a focused sink (kui C93) would say it twice.
                .focus_ring(kui_native::Color::TRANSPARENT)
                .cursor(kui_native::CursorShape::Text)
                .label("terminal"),
            |ui| {
                self.terms.grids.insert(id, ui.child_key(grid_key));
                // The grid is a selection scope, and a node's own click
                // claims the press before a drag-select can start: it
                // takes clicks only while ⌘ or ctrl is held, for the
                // path under the pointer — a plain click reaches the
                // column around it, which focuses the pane.
                // The wheel is the history's, up and down only: a
                // sideways swipe over the grid goes on to the strip
                // (kui F107's `scroll_axes`, roadmap step 62).
                let mut spec = NodeSpec::column()
                    .on_scroll(tag.clone())
                    .scroll_axes(kui_native::ScrollAxes::Y)
                    .on_layout(Msg::TermGrid);
                // A link opened leaves the keys on the sink: a grid with a
                // click is a Tab stop, which a press would focus (kui
                // C135), and the shell's Enter and Space would be its.
                if self.mods.ctrl || self.mods.super_key {
                    spec = spec.on_click(tag.clone()).keep_focus();
                }
                // With ⌘ (ctrl) held, the link under the pointer is
                // underlined and the pointer a hand — what a click there
                // opens: a URL, or a path that names something that
                // exists (`links.rs`).
                let hover = (!reporting && (self.mods.ctrl || self.mods.super_key))
                    .then(|| {
                        let r = ui.layout_of(ui.child_key(grid_key))?;
                        let p = ui.core().cursor()?;
                        let (cw, ch) = pf.grid;
                        let inside = p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h;
                        if !inside || cw <= 0.0 || ch <= 0.0 {
                            return None;
                        }
                        let row = ((p.y - r.y) / ch) as usize;
                        let col = ((p.x - r.x) / cw) as usize;
                        (row < screen.rows)
                            .then(|| self.location_cells(id, row, col))
                            .flatten()
                    })
                    .flatten();
                laps.to(ui.core(), "terminal: cells");
                // Not reporting, a right-click is the terminal's menu, on
                // the grid itself so its Select All is the grid's
                // (`menus.rs`).
                spec = if reporting {
                    spec.on_drag(drag_tag)
                } else {
                    let spec = if private {
                        spec.on_drag(Msg::TermSelect { pane })
                            .on_click(tag.clone())
                            .keep_focus()
                    } else {
                        spec.selectable()
                    };
                    spec.on_context_menu(Msg::PaneMenu { pane, title: false })
                        .on_menu(Msg::Menu)
                };
                // The other buttons: the middle one pastes, and while a
                // program reports the mouse every button is its — the
                // secondary one too, which is a context menu otherwise.
                spec = spec
                    .on_button(Msg::TermButton { pane })
                    .buttons(if reporting {
                        kui_native::Buttons::ALL
                    } else {
                        kui_native::Buttons::MIDDLE
                    });
                // A program's link (OSC 8) says where it goes while
                // hovered, at the grid's foot, as a browser's status
                // does: its text need not be its address.
                let target = hover.as_ref().and_then(|(_, uri)| uri.clone());
                // Kitty's images: a float is a layer over the in-flow
                // tree and the floats before it, so an image under the
                // text (`z < 0`) opens before the grid, and the grid is
                // then a float itself, at its place, to paint over it.
                let image = |ui: &mut Ui<'_>, s: &crate::term_images::Shown| {
                    ui.image(
                        s.id,
                        NodeSpec::column()
                            .float(FloatConfig::parent().offset(pad + s.x, pad + s.y))
                            .size(s.w, s.h),
                    );
                };
                if shown.iter().any(|s| s.under) {
                    for s in shown.iter().filter(|s| s.under) {
                        image(ui, s);
                    }
                    spec = spec.float(FloatConfig::parent().offset(pad, pad));
                }
                match hover {
                    Some((rows, _)) => {
                        let mut cells = screen.cells.clone();
                        for (row, cols) in rows.iter().filter(|(r, _)| *r < screen.rows) {
                            let at = row * screen.cols;
                            for c in cols.start.min(screen.cols)..cols.end.min(screen.cols) {
                                cells[at + c].flags |= kui_native::cells::flags::UNDERLINE;
                            }
                        }
                        let lit = kui_native::CellGrid {
                            cells: &cells,
                            ..grid
                        };
                        ui.cells_keyed(
                            grid_key,
                            &lit,
                            spec.cursor(kui_native::CursorShape::Pointer),
                        );
                    }
                    None => ui.cells_keyed(grid_key, &grid, spec),
                }
                laps.end(ui.core());
                for s in shown.iter().filter(|s| !s.under) {
                    image(ui, s);
                }
                if let Some(uri) = &target {
                    ui.text_in_keyed(
                        "link target",
                        NodeSpec::row()
                            .float(
                                FloatConfig::parent()
                                    .inside(Align::Start, Align::End)
                                    .offset(6.0, -6.0),
                            )
                            .max_width((screen.cols as f32 * pf.grid.0 * 0.8).max(160.0))
                            .pad_xy(8.0, 3.0)
                            .radius(4.0)
                            .bg(pal.strip)
                            .border(1.0, pal.border)
                            .label("link target"),
                        uri,
                        TextStyle::new(self.chrome.small)
                            .color(pal.dim)
                            .max_lines(1)
                            .ellipsis(),
                    );
                }
                if offset > 0 && history > 0 {
                    let total = (history + rows_n) as f32;
                    let thumb = (h * rows_n as f32 / total).max(16.0).min(h);
                    let above = (h - thumb) * (1.0 - offset as f32 / history as f32);
                    ui.with_keyed(
                        "scrollbar",
                        NodeSpec::column()
                            .float(FloatConfig::parent().inside(Align::End, Align::Start))
                            .width(8.0)
                            .height(Sizing::Percent(1.0))
                            .cursor(kui_native::CursorShape::Default)
                            .on_drag(Msg::TermBar { pane })
                            .label("scrollbar"),
                        |ui| {
                            ui.leaf(NodeSpec::column().height(above));
                            ui.leaf(
                                NodeSpec::column()
                                    .size(6.0, thumb)
                                    .radius(3.0)
                                    .bg(pal.dim.with_alpha(0.6)),
                            );
                        },
                    );
                    let below = offset;
                    let small = TextStyle::new(self.chrome.small).color(pal.dim).nowrap();
                    let caps = crate::icons::KeyStyle::new(small, pal.border);
                    let mut label =
                        format!("{below} line{} below", if below == 1 { "" } else { "s" });
                    if show_end {
                        label.push_str(" ·");
                    }
                    // Leave the existing badge and its hit target anchored at the right.
                    if offer_copy && target.is_none() {
                        let right = ui.measure_text(&label, &small, None).width
                            + crate::icons::keys_width(ui, "<S-End>", &caps)
                            + self.chrome.small
                            + 54.0;
                        let cue = "Copy mode to search";
                        let width = ui.measure_text(cue, &small, None).width
                            + crate::icons::keys_width(ui, "<C-S-x>", &caps)
                            + 32.0;
                        if right + width <= w {
                            ui.with_keyed(
                                "search output",
                                NodeSpec::row()
                                    .float(
                                        FloatConfig::parent()
                                            .inside(Align::End, Align::End)
                                            .offset(-right, -6.0),
                                    )
                                    .pad_xy(8.0, 3.0)
                                    .radius(4.0)
                                    .bg(pal.strip)
                                    .border(1.0, pal.border)
                                    .cursor(kui_native::CursorShape::Pointer)
                                    .on_click(Msg::TermCopy { pane })
                                    .keep_focus()
                                    .label("search output")
                                    .gap(4.0)
                                    .cross_align(Align::Center),
                                |ui| {
                                    ui.text(cue, small);
                                    crate::icons::keys(ui, &self.icons.borrow(), "<C-S-x>", &caps);
                                },
                            );
                        }
                    }
                    ui.with_keyed(
                        "lines below",
                        NodeSpec::row()
                            .float(
                                FloatConfig::parent()
                                    .inside(Align::End, Align::End)
                                    .offset(-14.0, -6.0),
                            )
                            .pad_xy(8.0, 3.0)
                            .radius(4.0)
                            .bg(pal.strip)
                            .border(1.0, pal.border)
                            .cursor(kui_native::CursorShape::Pointer)
                            .on_click(Msg::TermBottom { pane })
                            .keep_focus()
                            .label("lines below")
                            .gap(4.0)
                            .cross_align(Align::Center),
                        |ui| {
                            let set = self.icons.borrow();
                            crate::icons::icon(ui, &set, "arrow-down", self.chrome.small, pal.dim);
                            ui.text(&label, small);
                            if show_end {
                                crate::icons::keys(ui, &set, "<S-End>", &caps);
                            }
                        },
                    );
                }
            },
        );
        if focused {
            self.focus_sink(ui, sink);
        }
    }

    pub(crate) fn render_editor(
        &mut self,
        ui: &mut Ui<'_>,
        pane: PaneId,
        view: ViewId,
        focused: bool,
    ) {
        if self.culled(ui, pane) {
            return;
        }
        let mut laps = crate::perf::Laps::begin(ui.core(), "editor: scroll");
        let pal = self.pal;
        // The pane's face: the window's, or its own size
        // (pane-settings.md Decision 4).
        let pf = self.pane_face(ui, pane);
        let font = pf.face;
        let height = self
            .layout
            .rects
            .get(&pane)
            .map(|r| r.h - self.chrome.pane_title_h - 2.0)
            .unwrap_or(self.body_h - self.chrome.pane_title_h)
            - self.header_height(pane, view);
        let rows_n = ((height / font.line_height).floor().max(1.0)) as usize;
        let scrolloff_set = self
            .pane_value(pane, "scrolloff")
            .and_then(|v| v.as_int())
            .map(|n| n.max(0) as usize)
            .unwrap_or(3);
        self.ed.views[view].scrolloff = Some(scrolloff_set);
        let scrolloff = scrolloff_set.min(rows_n / 2);
        let tabstop = self.ed.tabstop_in(self.ed.views[view].buffer);
        // The long lines' cell indexes, out of `self` for the rows below
        // (which borrow the buffer) and back at the end.
        let mut cells = std::mem::take(&mut self.line_cells);
        let mode = if focused {
            self.ed.mode(view)
        } else {
            Mode::Normal
        };
        let linewise = self.ed.views[view].visual_linewise
            && !self
                .sequencer
                .as_ref()
                .is_some_and(|s| s.replaces_lines(view));
        let blink_on = ui.caret_visible();
        let buf_id = self.ed.views[view].buffer;
        // What is secret in it, drawn as `•` (docs/design/secrets.md).
        let masks = self.pane_masks(view, mode);
        // The server's inlay hints, while `lsp.inlay_hints` is on.
        let inlay = self.inlay_hints_of(buf_id);
        // What plugins painted (`kawoosh.buf.paint`), where its text is
        // now: read below, once the lines drawn are known.
        self.settle_paints(buf_id);
        let mut washes = Vec::new();
        // A merge's conflicts, each side washed in its colour
        // (docs/design/vcs.md Decision 11): every one, wherever it is —
        // they are few, and the rows clip.
        if !self.ed.is_multi(buf_id) {
            washes.extend(self.conflict_washes(buf_id, 0..usize::MAX));
        }
        // The markdown buffer drawn rendered (markdown.md): its rows are
        // as tall as they wrap to, so it scrolls by what they measured.
        // Render masked Markdown through the regular folded rows too. A
        // pre-rendered table or image would otherwise bypass its source masks.
        let md = masks.is_empty() && self.markdown_rendered(buf_id);
        // Soft wrap (wrap.md): a code or prose pane wrapped at its width,
        // on the rendered rows' own path — rows as tall as they wrap to,
        // numbers inside them, the pane scrolling by what they
        // measured, no sideways scroll. `tall` is either.
        let wrap = if md { None } else { self.soft_wrap(pane, view) };
        let tall = md || wrap.is_some();
        // A rendered pane that does not wrap (`markdown.wrap` off): its
        // rows as long as their lines, still as tall as they measure,
        // and the pane scrolling sideways as a code pane does, the
        // numbers kept at its left edge.
        let md_wrap = md && self.md_wraps(pane);
        let sideways = !tall || md && !md_wrap;
        if wrap.is_some() {
            self.ed.views[view].left = 0.0;
        }
        // The length from which a line is drawn from its window alone
        // rather than whole: kui's own chunk threshold, or wrapping, the
        // cap a line still wraps under (`rows::WRAP_LINE_BYTES`).
        let long_at = if wrap.is_some() {
            rows::WRAP_LINE_BYTES
        } else {
            rows::LONG_LINE_BYTES
        };
        // Whether the view scrolls to its caret this frame: when its
        // caret moved since it was last drawn — a jump sent to it — and
        // in the pane the keys are in, after a key typed there unless
        // the wheel moved it since. Not when the pane changed size
        // under it: the picker opened below shortens it and leaves its
        // text still.
        let caret = (
            buf_id,
            self.sequencer
                .as_ref()
                .and_then(|s| s.preview_for(view))
                .unwrap_or(&self.ed.views[view].sels)
                .primary()
                .head,
        );
        // Not while the command line previews a `:s` over it: the
        // preview takes the view to a match out of sight and back, and
        // the caret it leaves alone would pull it back on each key
        // (substitute.md Decision 5).
        let follow = (self.ed.views[view].drawn_caret != Some(caret)
            || focused && self.follow_caret)
            && !self.ed.substitute_previewing(view);
        self.ed.views[view].drawn_caret = Some(caret);
        let mut md_last = None;
        let mut md_anchored = None;
        if tall {
            let width = self.layout.rects.get(&pane).map_or(0.0, |r| r.w);
            let (last, anchored) = self.md_follow(ui, view, height, width, follow, pane);
            md_last = Some(last);
            md_anchored = anchored;
        }

        // Scroll the caret into view — a few lines, in the app.
        if !tall {
            let line_count = self.ed.buffers[buf_id].line_count();
            let head_line = self.ed.buffers[buf_id].line_of(caret.1);
            let v = &mut self.ed.views[view];
            v.rows = rows_n;
            // A jump far off the screen — more than half of it away, a
            // definition, a search's next file — puts the line in the
            // middle, as vim does; a step keeps the least scroll.
            let far = head_line + rows_n / 2 < v.top || head_line >= v.top + rows_n + rows_n / 2;
            // Not past the end: `G` shows the last line at the bottom,
            // and scrolloff's margin stops there too — the frame after a
            // jump must not scroll again. The wheel and `zt` may still
            // leave the view further down; the caret does not pull it
            // back.
            let end_top = line_count.saturating_sub(rows_n);
            if follow && far {
                v.top = head_line.saturating_sub(rows_n / 2).min(end_top);
            } else if follow {
                if head_line < v.top + scrolloff {
                    v.top = head_line.saturating_sub(scrolloff);
                }
                if head_line + scrolloff >= v.top + rows_n {
                    let want = (head_line + scrolloff + 1)
                        .saturating_sub(rows_n)
                        .min(end_top);
                    v.top = v.top.max(want);
                }
            }
            v.top = v.top.min(line_count.saturating_sub(1));
        }
        laps.to(ui.core(), "editor: rendered rows");

        // The rendered rows, worked out before the frame borrows the
        // buffer — an image among them is asked for here — each with
        // the image it shows when it is one and it has been read.
        let mut md_rows: HashMap<usize, crate::markdown::Ahead> = HashMap::new();
        // Each table row's table, by its first line.
        let mut md_tables: HashMap<usize, usize> = HashMap::new();
        // A table's rows as their cells are drawn.
        let mut md_cells: HashMap<usize, rows::TableRow> = HashMap::new();
        // How many columns each table has, by its first line.
        let mut md_columns: HashMap<usize, usize> = HashMap::new();
        // Each table's widest cells, by its first line, as rows drawn
        // 0px tall in each block of it (`rows::table_ghost`): its columns
        // are the whole table's, whatever of it is in sight and whichever
        // row the caret has as its source — without them `j` and `k`
        // through a table moved every column its widest cell was on, and
        // a scroll through it every column (2026-10-08). Each: the cells
        // and their drawn text.
        let mut md_ghosts: HashMap<usize, Vec<(rows::TableRow, String)>> = HashMap::new();
        // A pane not drawn before has no rect: the window's width, which
        // the next frame corrects, rather than none.
        let width_guess = (self
            .layout
            .rects
            .get(&pane)
            .map_or(ui.viewport().w, |r| r.w)
            - rows::gutter_w(
                pf.cell.0,
                self.ed.buffers[buf_id].line_count(),
                self.marks.any(buf_id),
                self.ed.blame_width(buf_id),
            )
            - 2.0)
            .max(0.0);
        // The markdown buffer's own rows only: a wrapped code pane has
        // `md_last` too, for the scroll by measured heights.
        if let Some(last) = md_last.filter(|_| md) {
            let style = self.markdown_style(ui.theme().is_dark());
            let v = &self.ed.views[view];
            let buf = &self.ed.buffers[buf_id];
            // Where the carets are, and what of the lines around them is
            // their source (`markdown.reveal`, as the pane reads it).
            let reveal = self
                .pane_value(pane, "markdown.reveal")
                .and_then(|v| v.as_str().map(str::to_string));
            let carets = crate::markdown::Carets::of(
                &self.ed,
                view,
                self.md_shown.get(&view),
                reveal.as_deref(),
            );
            let buffers = &self.ed.buffers;
            self.md_table_cache
                .retain(|id, _| buffers.contains_key(*id));
            let cache = self.md_table_cache.entry(buf_id).or_default();
            let mut tables = cache.tables(buf, tabstop);
            for ln in md_anchored.map_or(v.top, |a| a.from)..last {
                let (r, _) = carets.line(buf, ln, &style, tabstop, &mut tables);
                if let Some(first) = r.table_first {
                    md_tables.insert(ln, first);
                }
                md_rows.insert(ln, (r, Vec::new()));
            }
            // What was shown as source around the carets, for the next
            // frame to carry through what is typed meanwhile.
            let line_start = |ln: usize| buf.line_start(ln);
            let ranges: Vec<Range<usize>> = md_rows
                .iter()
                .flat_map(|(ln, (r, _))| {
                    let at = line_start(*ln);
                    r.revealed.iter().map(move |x| at + x.start..at + x.end)
                })
                .collect();
            if ranges.is_empty() {
                self.md_shown.remove(&view);
            } else {
                self.md_shown.insert(
                    view,
                    crate::markdown::Shown {
                        buffer: buf_id,
                        version: buf.version(),
                        ranges,
                    },
                );
            }
            // Each table in sight, the whole of it: worked out once while
            // the buffer holds (`markdown::TableCache`).
            let firsts: std::collections::HashSet<usize> = md_tables.values().copied().collect();
            let table_widths: Vec<(usize, crate::markdown::TableWidths)> = firsts
                .into_iter()
                .map(|first| (first, cache.widths(buf, first, &style, tabstop).clone()))
                .collect();
            let slow = cache.slow(self.md_slow_tables);
            let dir = buf.path.as_deref().and_then(kawoosh_systems::fs::parent);
            // An image as read: kui's id and its size, else its alt (and
            // why it failed) — asked for if it was not.
            let image = |k: &mut Self, dest: &str, alt: &str| {
                let name = if alt.is_empty() { dest } else { alt };
                match k.markdown_image(dir.as_deref(), dest) {
                    Some(crate::markdown::Image::Ready { id, w, h }) => {
                        Ok((*id, *w as f32, *h as f32))
                    }
                    Some(crate::markdown::Image::Failed(why)) => Err(format!("{name} ({why})")),
                    _ => Err(name.to_string()),
                }
            };
            // Each row's images.
            let wanted: Vec<(usize, Vec<(String, String)>)> = md_rows
                .iter()
                .filter(|(_, (r, _))| !r.images.is_empty())
                .map(|(ln, (r, _))| (*ln, r.images.clone()))
                .collect();
            for (ln, images) in wanted {
                let got = images
                    .iter()
                    .map(|(dest, alt)| image(self, dest, alt))
                    .collect();
                if let Some(e) = md_rows.get_mut(&ln) {
                    e.1 = got;
                }
            }
            // An image at most its column's share of the pane.
            let cell_w = pf.cell.0;
            let max_w = |columns: usize| {
                let n = columns.max(1) as f32;
                ((width_guess - 16.0 - n * 2.0 * cell_w - (n + 1.0)) / n).max(40.0)
            };
            // Each table's ghosts: its widest texts in a row, and its
            // widest images in another when it has any.
            for (first, w) in table_widths {
                let mut drawn = String::new();
                let cells = w
                    .widest
                    .iter()
                    .map(|s| {
                        let at = drawn.len();
                        drawn.push_str(s);
                        rows::TableCell::Text(at..drawn.len())
                    })
                    .collect();
                let row = |cells| rows::TableRow {
                    columns: w.columns,
                    cells,
                    delimiter: false,
                    height: font.line_height,
                    wrap: false,
                    pad: cell_w,
                    rule: pal.dim,
                };
                let mut ghosts = vec![(row(cells), drawn)];
                if !w.images.is_empty() {
                    let max_w = max_w(w.columns);
                    let mut cells: Vec<rows::TableCell> =
                        vec![rows::TableCell::Text(0..0); w.columns];
                    // An image read over an alt, the wider either way.
                    let width = |c: &rows::TableCell| match c {
                        rows::TableCell::Image(Ok((_, w, _))) => (2, *w),
                        rows::TableCell::Image(Err(alt)) => (1, alt.chars().count() as f32),
                        rows::TableCell::Text(_) => (0, 0.0),
                    };
                    for (j, dest, alt) in &w.images {
                        let got =
                            rows::TableCell::Image(image(self, dest, alt).map(|(id, w, h)| {
                                let s = (max_w / w).min(1.0);
                                (id, w * s, h * s)
                            }));
                        if let Some(c) = cells.get_mut(*j)
                            && width(&got) > width(c)
                        {
                            *c = got;
                        }
                    }
                    ghosts.push((row(cells), String::new()));
                }
                md_ghosts.insert(first, ghosts);
            }
            // A table's rows as cells.
            let table_row =
                |r: &crate::markdown::Rendered,
                 img: &[Result<(kui_native::ImageId, f32, f32), String>]| {
                    let max_w = max_w(r.columns);
                    let cells: Vec<rows::TableCell> = r
                        .cells
                        .iter()
                        .map(|c| match c {
                            crate::markdown::Cell::Text(t) => rows::TableCell::Text(t.clone()),
                            crate::markdown::Cell::Image(i) => {
                                rows::TableCell::Image(match img.get(*i) {
                                    Some(Ok((id, w, h))) => {
                                        let s = (max_w / w).min(1.0);
                                        Ok((*id, w * s, h * s))
                                    }
                                    Some(Err(alt)) => Err(alt.clone()),
                                    None => Err(String::new()),
                                })
                            }
                        })
                        .collect();
                    let tallest = cells
                        .iter()
                        .filter_map(|c| match c {
                            rows::TableCell::Image(Ok((_, _, h))) => {
                                Some(h + 2.0 * rows::TABLE_IMAGE_PAD)
                            }
                            _ => None,
                        })
                        .fold(font.line_height, f32::max);
                    rows::TableRow {
                        columns: r.columns,
                        cells,
                        delimiter: r.delimiter,
                        height: tallest,
                        wrap: md_wrap,
                        pad: cell_w,
                        rule: pal.dim,
                    }
                };
            for (ln, (r, img)) in &md_rows {
                if r.grid() {
                    md_cells.insert(*ln, table_row(r, img));
                }
            }
            // A table each edit reads again for too long: once a buffer,
            // the way out offered — markdown as its source while it is
            // edited, `:markdown toggle` again to have it back.
            if let Some((rows, spent)) = slow
                && self.md_slow_offered.insert(buf_id)
            {
                let name = self.ed.buffers[buf_id].name.clone();
                self.notify_with(
                    crate::notify::Note::new(
                        crate::notify::Level::Info,
                        format!(
                            "{name}: a table of {rows} rows is read again on each edit ({:.1} ms) \
                             — markdown drawn as its source is quicker to edit",
                            spent.as_secs_f64() * 1e3
                        ),
                    )
                    .source("markdown")
                    .show(crate::notify::Show::Toast)
                    .action("Show source", "markdown toggle")
                    .ttl(crate::notify::Ttl::After(
                        std::time::Duration::from_secs(15),
                    )),
                );
            }
            md_columns = tables.columns;
        }
        let md_cell_h: HashMap<usize, f32> = md_cells.iter().map(|(l, t)| (*l, t.height)).collect();
        // The completion's popup rows, built (and masked) before the
        // frame borrows the view: once a change, the rows on show alone.
        let popup_of = if focused {
            self.completion_popup(view)
        } else {
            None
        };
        let v = &self.ed.views[view];
        laps.to(ui.core(), "editor: decorations");
        let buf = &self.ed.buffers[buf_id];
        let search = self.ed.visible_search().map(|s| s.re.clone());
        // The last yank's ranges, while they are washed (`sync_flash`
        // ends it; an edit since makes the ranges another text's).
        let flash: Vec<Range<usize>> = self
            .ed
            .flash
            .as_ref()
            .filter(|f| f.buffer == buf_id && f.version == buf.version())
            .filter(|f| f.at.elapsed() < crate::app::FLASH)
            .map(|f| f.ranges.clone())
            .unwrap_or_default();
        // One caret on the screen: the view the keyboard is on. A pane
        // whose keyboard is on the prompt draws none — while a search
        // prompt previews, the match it landed on is drawn as a
        // selection instead (vim's IncSearch). Visual already paints
        // the exact selection through the first character of the hit.
        let keyed = focused && self.ed.prompt_view().is_none();
        let previewing = focused
            && mode != Mode::Visual
            && matches!(
                self.ed.prompt_kind(),
                Some(kawoosh_editor::Prompt::Search { .. })
            )
            && self.ed.prompt_from() == Some(view);
        // The first line drawn: the view's top, or above it the rows a
        // tall pane stacks up from its caret's (`markdown::Anchored`).
        let top = md_anchored.map_or(v.top, |a| a.from);
        let mut left = if sideways { v.left } else { 0.0 };
        // How far the column could scroll last frame, and this frame's,
        // kept after it.
        let mut left_room = None;
        let last = md_last.unwrap_or((top + rows_n).min(buf.line_count()));
        // The paints of the lines drawn, over the syntax; their washes
        // under the conflicts'.
        let drawn = buf.line_start(top.min(last))..if last < buf.line_count() {
            buf.line_start(last)
        } else {
            buf.len()
        };
        // A `:s` being typed over this view (substitute.md Decision 1):
        // what it would do in the lines drawn, its matches drawn in place
        // of the search's.
        let subst = self.ed.substitute_preview(view, drawn.clone());
        let search = search.filter(|_| subst.is_none());
        let (subst_edits, replacing) = match &subst {
            Some(p) => (p.edits.as_slice(), p.replacing),
            None => (&[][..], false),
        };
        let visible_bytes = drawn.len();
        let (painted, behind, paint_marks) = self.paints_in(buf_id, drawn);
        let snippet_marks = self.snippet_marks(view);
        washes.splice(0..0, behind);
        let sels = self
            .sequencer
            .as_ref()
            .and_then(|s| s.preview_for(view))
            .unwrap_or(&v.sels);
        let primary = sels.primary();
        // The accessible selection describes what Cut takes. An exclusive
        // endpoint after a newline belongs to the next row, even when
        // neither visible caret touches it.
        let span = if mode == Mode::Visual {
            kawoosh_editor::commands::visual_span(buf, &primary, linewise)
        } else {
            primary.range()
        };
        // The accessibility tree contains only rendered rows. When the
        // selected newline ends the viewport, its next row has no node
        // to host the endpoint. Use the visible line end in that case.
        let end = if !span.is_empty()
            && last > top
            && last < buf.line_count()
            && span.end == buf.line_start(last)
        {
            buf.line_range(last - 1).end
        } else {
            span.end
        };
        // A linewise selection ending at EOF instead owns the
        // preceding newline, which can sit just above the viewport.
        let start = if mode == Mode::Visual
            && linewise
            && top > 0
            && top < last
            && span.start == buf.line_range(top - 1).end
        {
            buf.line_start(top)
        } else {
            span.start
        };
        let (anchor, head) = if primary.head < primary.anchor {
            (end, start)
        } else {
            (start, end)
        };
        let cur_line = buf.line_of(primary.head);
        let relative = self.pane_bool(pane, "relativenumber") == Some(true);
        let mut numbers = rows::Numbers::of(buf, cur_line, relative);
        // A multibuffer's lines are its files': each drawn line's source
        // and line there — the gutter's number, and where its colours
        // and squiggles are read from (docs/design/search.md Decision 9).
        use kawoosh_editor::MultiLine;
        let from_files: Vec<MultiLine> = if self.ed.is_multi(buf_id) {
            self.ed.multi_lines(buf_id, top..last)
        } else {
            Vec::new()
        };
        if !from_files.is_empty() {
            let file_line = |l: &MultiLine| match l {
                MultiLine::File(_, n) => Some(*n),
                _ => None,
            };
            numbers.files = Some((top, from_files.iter().map(file_line).collect()));
            numbers.headers = from_files
                .iter()
                .map(|l| matches!(l, MultiLine::Header(_)))
                .collect();
            self.multis
                .visible
                .extend(from_files.iter().filter_map(|l| match l {
                    MultiLine::File(s, _) => Some(*s),
                    _ => None,
                }));
        }
        // The hunks' signs beside their lines (docs/design/vcs.md
        // Decision 2) — a multibuffer's excerpt lines their sources' —
        // and, in a multibuffer, an added or changed line washed in its
        // sign's colour, so a review reads as a diff. A staged line's
        // sign (Decision 12) is the same drawn faint, its wash fainter,
        // where no unstaged sign stands.
        // Not while `vcs.signs` is off, as the pane reads it.
        let staged_alpha = crate::vcs::STAGED_ALPHA;
        let signs_on = self.pane_signs_on(pane);
        let mut signs: HashMap<usize, (kawoosh_editor::Sign, kui_native::Color, f32)> =
            HashMap::new();
        if signs_on {
            signs.extend(
                self.staged_signs_of(buf_id, top, &from_files)
                    .into_iter()
                    .map(|(ln, s)| (ln, (s, self.sign_color(s), staged_alpha))),
            );
            signs.extend(
                self.signs_of(buf_id, top, &from_files)
                    .into_iter()
                    .map(|(ln, s)| (ln, (s, self.sign_color(s), 1.0))),
            );
        }
        if !from_files.is_empty() {
            use kawoosh_editor::Sign;
            for (ln, (s, c, strength)) in &signs {
                if matches!(s, Sign::Added | Sign::Modified) && *ln < buf.line_count() {
                    washes.push((buf.line_range(*ln), c.with_alpha(0.12 * strength)));
                }
            }
        }
        let signs: HashMap<usize, (kawoosh_editor::Sign, kui_native::Color)> = signs
            .into_iter()
            .map(|(ln, (s, c, strength))| {
                let c = if strength < 1.0 {
                    c.with_alpha(strength)
                } else {
                    c
                };
                (ln, (s, c))
            })
            .collect();
        // The places a list marked on its files, drawn in that list
        // alone: another multibuffer on the same lines is not the list.
        let places_here =
            self.is_list(buf_id) && self.locations.layer == Some(crate::lists::PLACES_LAYER);
        // The multibuffer's gaps in a colour of their own, as painted.
        let gap_paints: Vec<(Range<usize>, kui_native::Color)> = self
            .ed
            .multi_paints(buf_id)
            .into_iter()
            .filter(|(r, _)| r.end > buf.line_start(top))
            .filter_map(|(r, c)| Some((r, self.paint_color(c, ui.theme().is_dark())?)))
            .collect();
        // The marks' letters beside their lines (docs/design/marks.md).
        let letters = self.marks.letters(buf_id, top..last);
        let title = buf.name.clone();
        let dark = ui.theme().is_dark();
        let diag_colors = [pal.dim, pal.danger, pal.command, pal.dim, pal.faint];
        // The notes on the rows drawn (`kawoosh.buf.annotate`): each
        // on the tracked line it was put on, wherever the line is now
        // (`Runtime::notes_on`, as of this frame's publish) — none once
        // the line is deleted. A listing of forty thousand lines notes
        // them all, and draws forty.
        let annotated: std::collections::HashMap<usize, String> = self
            .scripting
            .rt
            .as_ref()
            .map(|rt| rt.notes_on(buf_id, buf.version(), top..last))
            .unwrap_or_default();
        // A column of notes — a listing's sizes — starts past the
        // buffer's widest line, measured (`rows::NoteColumns`), while
        // the widest note drawn still fits after it
        // (`rows::note_column_at`).
        let aligned = self
            .scripting
            .rt
            .as_ref()
            .is_some_and(|rt| rt.notes_aligned(buf_id));
        let note_column = if aligned {
            let mut columns = std::mem::take(&mut self.note_columns);
            let at = columns.widest(ui, font, &pal, (buf_id, buf), tabstop, pf.cell.0);
            self.note_columns = columns;
            let style = rows::mono(font, &pal);
            let note = annotated
                .values()
                .map(|t| match t.is_ascii() {
                    true => t.len() as f32 * pf.cell.0,
                    false => ui.measure_text(t, &style, None).width,
                })
                .fold(0.0, f32::max);
            Some((at, note))
        } else {
            self.note_columns.forget(buf_id);
            None
        };
        // The completion's ghost, as `completion.ghost` says this frame
        // (completion.md Decision 2): a borrowed suffix, nothing made.
        let display = self.completion_display(view).filter(|_| focused);
        let ghost_of = display.as_ref().and_then(|d| d.ghost.as_ref());
        let ghost = ghost_of.map(|g| g.text());
        // Its popup and its panel (Decisions 2 and 10), hung from the
        // caret's row at the word's start: the rows on show alone, built
        // once a change; the selection's text alone.
        let popup_of = popup_of.filter(|_| display.as_ref().is_some_and(|d| d.popup));
        // One panel (Decision 10): the candidate's documentation while
        // the popup is walked, a signature otherwise.
        let info = self.info_panel(view).filter(|_| focused);
        let panel_is_signature = info.as_ref().is_some_and(|(_, sig)| *sig);
        let panel_of = info.map(|(p, _)| p);
        // From the word's start while a completion shows; a signature
        // alone hangs from its call.
        let hang_at = if popup_of.is_some() || (panel_of.is_some() && !panel_is_signature) {
            self.completion.session.as_ref().map(|s| s.anchor.start)
        } else if panel_of.is_some() {
            self.signature_hang(view)
        } else {
            None
        };
        let hang_mark = std::cell::Cell::new(None);
        let icon_font = self.icons.borrow().font;
        // Whether a row drew it: its keys hold only for a ghost that is
        // on the screen (`Kawoosh::ghost_shown`).
        let mut ghost_drawn = false;
        let caret_kind = if mode == Mode::Insert {
            Caret::Bar
        } else {
            Caret::Block
        };
        // The token colours, once: a minified line has ten thousand runs.
        let token_colors: Vec<Option<kui_native::Color>> = Token::ALL
            .iter()
            .map(|t| self.syntax_color_for(*t, dark))
            .collect();
        // And their styles, as a row's marks — none for a plain token,
        // so a buffer of plain runs pays nothing (themes.md Decision 6).
        let token_marks: Vec<Option<rows::Mark>> = Token::ALL
            .iter()
            .map(|t| {
                let st = self.syntax_style_for(*t, dark);
                (st != crate::themes::Style::PLAIN).then_some(rows::Mark {
                    bold: st.bold,
                    italic: st.italic,
                    underline: st.underline,
                    strike: st.strike,
                    color: None,
                    bg: None,
                    mono: false,
                    icon: false,
                    underline_color: None,
                })
            })
            .collect();
        let any_styled = token_marks.iter().any(Option::is_some);
        let tag = Msg::Editor { pane };
        let cell_w = pf.cell.0;
        let marked = self.marks.any(buf_id);
        let gutter = rows::gutter_w(
            cell_w,
            buf.line_count(),
            marked,
            self.ed.blame_width(buf_id),
        );
        // The blame column's rows (docs/design/vcs.md Decision 7): a
        // run's label on its first line, past a mark's cell.
        let blames: HashMap<usize, (String, f32)> = self
            .ed
            .blame_labels(buf_id, top..last)
            .into_iter()
            .filter(|(_, (_, first))| *first)
            .map(|(ln, (s, _))| (ln, (s, if marked { cell_w } else { 0.0 })))
            .collect();
        // The lines column's width, for the sideways follow and the
        // window a long line is sliced to: the pane's less the gutter
        // and its border (the window's, for a pane not drawn before).
        let width = (self
            .layout
            .rects
            .get(&pane)
            .map_or(ui.viewport().w, |r| r.w)
            - gutter
            - 2.0)
            .max(0.0);
        let note_column = note_column.map(|(at, note)| rows::note_column_at(at, note, width));
        // The pane's size in the editor's cells, for a plugin that
        // renders to fit it (`kawoosh.pane_size`; `man.lua`'s width) —
        // once the pane is laid out: the window's width, which a pane
        // drawn the first time is sliced to, is not the pane's, and a
        // page read into a column just made was rendered to it.
        if let Some(rt) = &self.scripting.rt
            && self.layout.rects.contains_key(&pane)
        {
            let height = self
                .layout
                .rects
                .get(&pane)
                .map_or(0.0, |r| (r.h - self.chrome.pane_title_h).max(0.0));
            rt.note_pane(
                pane,
                kawoosh_lua::PaneGeom {
                    width,
                    height,
                    cols: (width / cell_w.max(1.0)).floor() as usize,
                    rows: rows_n,
                },
            );
        }
        // Whole rows can report the cell from their laid-out spans
        // before set_scroll below. Windowed lines need the offset before
        // the first slice, even if the caret is on a different row.
        let follow_row = follow
            && !tall
            && (top..last).contains(&cur_line)
            && (visible_bytes < long_at
                || !(top..last).any(|ln| buf.line_range(ln).len() >= long_at));
        let mut row_scratch = std::mem::take(&mut self.row_scratch);
        let mut row_cell = None;
        let reveal_offset = |left: f32, x0: f32, x1: f32| {
            let margin = (cell_w * 3.0).min(width / 4.0);
            // Consecutive logical boundaries can straddle an entire
            // bidi run. Keep the leading edge visible if both cannot fit.
            let (x0, x1) = if (x1 - x0).abs() > width - 2.0 * margin {
                (x0, x0)
            } else {
                (x0.min(x1), x0.max(x1))
            };
            if x0 - margin < left {
                Some((x0 - margin).max(0.0))
            } else if width > 0.0 && x1 + margin > left + width {
                Some(x1 + margin - width)
            } else {
                None
            }
        };
        let mut revealed = false;
        if follow && !tall && !follow_row {
            let range = buf.line_range(cur_line);
            let head_rel = primary.head.clamp(range.start, range.end) - range.start;
            let window = Window {
                left,
                width,
                cell_w,
            };
            let index = (range.len() >= rows::LONG_LINE_BYTES)
                .then(|| cells.get(buf_id, buf, &range, tabstop).clone());
            let (drawn, (c0, c1)) =
                crate::secrets::masked_line(buf, range.clone(), tabstop, &masks, head_rel)
                    .unwrap_or_else(|| {
                        Drawn::for_line(
                            buf,
                            range.clone(),
                            tabstop,
                            Some(window),
                            head_rel,
                            index.as_ref(),
                        )
                    });
            let head = drawn.to_drawn(head_rel);
            let style = rows::mono(font, &pal);
            let long = range.len() >= rows::LONG_LINE_BYTES;
            let (x0, x1) = if long {
                (c0 as f32 * cell_w, c1 as f32 * cell_w)
            } else {
                let x0 = ui.measure_text(&drawn.text[..head], &style, None).width;
                let x1 = if head < drawn.text.len() {
                    let next = rows::next_char(&drawn.text, head);
                    ui.measure_text(&drawn.text[..next], &style, None).width
                } else {
                    x0
                };
                (x0, x1)
            };
            // Past the end, the newline's cell: every unwrapped row keeps
            // one (`rows::emit_line`), the bar standing in it too.
            let x1 = if head_rel >= range.len() {
                x0 + ui.measure_text(" ", &style, None).width
            } else {
                x1
            };
            if let Some(offset) = reveal_offset(left, x0, x1) {
                left = offset;
                revealed = true;
            }
        }
        // A rendered pane that does not wrap follows its caret sideways
        // the same way, measured in the row's own face and size: its
        // text starts past the number kept in the row. A table's row is
        // its block's to follow.
        if follow
            && sideways
            && tall
            && let Some((r, _)) = md_rows.get(&cur_line)
        {
            let range = buf.line_range(cur_line);
            let head = r
                .drawn
                .to_drawn(primary.head.clamp(range.start, range.end) - range.start)
                .min(r.drawn.text.len());
            let mut style = rows::mono(font, &pal);
            style.size = font.size * r.scale;
            if let Some(family) = self.prose.filter(|_| !r.mono) {
                style = style.family(family);
            }
            let x0 = ui.measure_text(&r.drawn.text[..head], &style, None).width;
            let next = if head < r.drawn.text.len() {
                rows::next_char(&r.drawn.text, head)
            } else {
                head
            };
            let space = ui.measure_text(" ", &style, None).width;
            let x1 = ui.measure_text(&r.drawn.text[..next], &style, None).width
                + if next == head { space } else { 0.0 };
            // Never past the line's end and its newline's cell: kui
            // clamps the scroll to the content, and the numbers kept at
            // the pane's edge are placed by this offset, not kui's.
            let end = ui.measure_text(&r.drawn.text, &style, None).width + space;
            let margin = (cell_w * 3.0).min(width / 4.0);
            if x0 - margin < left {
                left = (x0 - margin).max(0.0);
                revealed = true;
            } else if width > 0.0 && x1 + margin > left + width {
                left = ((x1 + margin).min(end) - width).max(0.0);
                revealed = true;
            }
        }

        laps.to(ui.core(), "editor: rows");
        // Each tall row drawn: its line, what it drew
        // (`Heights::stamp`), and its height last frame when it has one.
        let mut md_seen: Vec<(usize, u64, Option<f32>)> = Vec::new();
        // A wrapped row's line, its text node's key and its drawn text:
        // what `gj` `gk` ask kui about next frame (wrap.rs).
        let mut wrap_seen: Vec<(usize, kui_native::Key, rows::Drawn)> = Vec::new();
        // The caret's row's key in a tall pane, for the next frame to find
        // where it was drawn (`markdown::Anchor`).
        let mut caret_row: Option<kui_native::Key> = None;
        let mut lines_key: Option<kui_native::Key> = None;
        let sink = ui.with_keyed(
            "editor",
            NodeSpec::row()
                .fill()
                .clip()
                .on_key(tag.clone())
                // The pane's title bar shows where the keys are; kui's
                // ring around a focused sink (kui C93) would say it twice.
                .focus_ring(kui_native::Color::TRANSPARENT)
                .on_drag(tag.clone())
                // Up and down only: sideways is the text column's while
                // it has room that way (kui F118) and else the strip's,
                // which a pane taking both axes here never let reach it.
                .on_scroll(tag.clone())
                .scroll_axes(kui_native::ScrollAxes::Y)
                // The secondary button is the editor's menu, claimed
                // rather than asked for (`on_context_menu`) so its press
                // comes with the row and byte it landed on: the caret
                // goes there first (`menus.rs`).
                .on_button(Msg::EditButton { pane })
                .on_menu(Msg::Menu)
                .buttons(kui_native::Buttons::SECONDARY)
                .cursor(kui_native::CursorShape::Text)
                .role(Role::MultilineTextInput)
                .label(title.as_str()),
            |ui| {
                // A rendered pane's numbers are in its rows, each as tall
                // as its row; a wrapped one's too.
                if !tall {
                    ui.with_keyed(
                        "gutter",
                        // The padding is each row's, so a header's band
                        // runs across the gutter into the text's.
                        NodeSpec::column()
                            .width(gutter)
                            .grow_height()
                            .role(Role::None),
                        |ui| {
                            for ln in top..last {
                                rows::gutter_row(
                                    ui,
                                    font,
                                    &pal,
                                    &numbers,
                                    ln,
                                    letters.get(&ln).copied(),
                                    signs.get(&ln).copied(),
                                    blames.get(&ln).map(|(s, x)| (s.as_str(), *x)),
                                );
                            }
                        },
                    );
                }
                // The column scrolls sideways under a line wider than the
                // pane, at an offset the view owns (`left`, as `top`):
                // the wheel over it reaches the app through `on_scroll`
                // — a kui scroll container under the pointer would take
                // the notch itself, both axes, and `top` would never
                // hear it — and the app hands the offset back each frame.
                let sel_radius = self.selection_radius();
                let lines_spec = NodeSpec::column().fill().on_scroll(tag.clone());
                let lines = ui.with_keyed(
                    "lines",
                    if tall && sideways {
                        // A rendered pane that does not wrap: its rect
                        // as a tall pane's, and sideways as a code
                        // pane's.
                        lines_spec.scroll_x().clip().on_layout(Msg::Lines)
                    } else if tall {
                        // Its rect, for the next frame to find the
                        // caret's row in it (`markdown::Anchor`). Rows
                        // as tall as they wrap to have no sideways
                        // scroll: a swipe that way is a table's, or the
                        // strip's.
                        lines_spec
                            .scroll_axes(kui_native::ScrollAxes::Y)
                            .clip()
                            .on_layout(Msg::Lines)
                    } else {
                        lines_spec.scroll_x()
                    },
                    |ui| {
                        let mut previous = None;
                        let mut styled = Vec::new();
                        let mut syntax_marks = Vec::new();
                        // One row: its drawn text, the selections, carets, hits, the
                        // runs and what follows it; `in_table` for a row in a
                        // table's scrolling block, which draws its number
                        // outside the block and does not wrap.
                        // `edges` is the height of a table's edges drawn
                        // with the row, counted in what it measures.
                        let mut emit = |ui: &mut Ui<'_>, ln: usize, in_table: bool, edges: f32| {
                            let range = buf.line_range(ln);
                            let window = Window {
                                left,
                                width,
                                cell_w,
                            };
                            let md_row = md_rows.remove(&ln);
                            let (drawn, md_row) = match md_row {
                                Some((r, img)) => {
                                    let crate::markdown::Rendered {
                                        drawn,
                                        marks,
                                        scale,
                                        code,
                                        mono,
                                        rule,
                                        images: _,
                                        table: _,
                                        table_first: _,
                                        columns: _,
                                        cells: _,
                                        delimiter: _,
                                        wrap,
                                        revealed: _,
                                    } = r;
                                    (drawn, Some((marks, scale, code, mono, rule, wrap, img)))
                                }
                                None => {
                                    let long = range.len() >= long_at;
                                    let index =
                                        long.then(|| cells.get(buf_id, buf, &range, tabstop));
                                    let (drawn, _) = crate::secrets::masked_line(
                                        buf,
                                        range.clone(),
                                        tabstop,
                                        &masks,
                                        0,
                                    )
                                    .unwrap_or_else(|| {
                                        Drawn::for_line_reusing(
                                            buf,
                                            range.clone(),
                                            tabstop,
                                            long.then_some(window),
                                            0,
                                            index,
                                            previous.take(),
                                        )
                                    });
                                    (drawn, None)
                                }
                            };
                            let clip = |o: usize| {
                                drawn.to_drawn(o.clamp(range.start, range.end) - range.start)
                            };
                            // The runs of the drawn slice alone: a long
                            // line's window, not its ten thousand runs.
                            let src = drawn.src_range();
                            let src = range.start + src.start..range.start + src.end;
                            // Where the colours and squiggles are read:
                            // the buffer, or for a multibuffer's excerpt
                            // line the file's, `shift` bytes on.
                            let (runs_buf, runs_id, shift) = match from_files.get(ln - top) {
                                Some(MultiLine::File(sid, sline)) => {
                                    match self.ed.buffers.get(*sid) {
                                        Some(sb) => (
                                            sb,
                                            *sid,
                                            sb.line_start(*sline) as isize - range.start as isize,
                                        ),
                                        None => (buf, buf_id, 0),
                                    }
                                }
                                _ => (buf, buf_id, 0),
                            };
                            let there = |r: &Range<usize>| {
                                (r.start as isize + shift).max(0) as usize
                                    ..(r.end as isize + shift).max(0) as usize
                            };
                            let here = |o: usize| (o as isize - shift).max(0) as usize;
                            let mut selected: Vec<Range<usize>> = Vec::new();
                            let mut carets: Vec<(Range<usize>, Caret)> = Vec::new();
                            let on_row = |at| keyed && (range.start..=range.end).contains(&at);
                            let access = (
                                on_row(head).then(|| clip(head) as u32),
                                (anchor != head && on_row(anchor)).then(|| clip(anchor) as u32),
                            );
                            for s in sels.intersecting(range.clone()) {
                                let (rs, re) = shown(buf, s, mode, linewise);
                                if rs < re && rs <= range.end && re > range.start {
                                    let a = clip(rs);
                                    let b = if re > range.end {
                                        drawn.text.len() + 1
                                    } else {
                                        clip(re)
                                    };
                                    if a < b {
                                        selected.push(a..b);
                                    }
                                }
                                let head_line = buf.line_of(s.head);
                                if head_line == ln && keyed {
                                    // Inside a mask the caret is the whole
                                    // stand-in: a byte of it has no place of
                                    // its own, and a caret drawn zero wide
                                    // was not drawn at all.
                                    let masked = crate::secrets::mask_at(&masks, s.head);
                                    let end = match masked {
                                        Some(m) if caret_kind == Caret::Block => clip(m.end),
                                        _ if caret_kind == Caret::Block => {
                                            clip(buf.next_char(s.head))
                                        }
                                        _ => clip(s.head),
                                    };
                                    let kind = if caret_kind == Caret::Block && *s != primary {
                                        Caret::Extra
                                    } else {
                                        caret_kind
                                    };
                                    let start = masked.map_or(clip(s.head), |m| clip(m.start));
                                    // On a byte a rendered row folded away
                                    // (`markdown.reveal = "none"`) the block
                                    // stands on the next character shown.
                                    let end = if end <= start
                                        && caret_kind == Caret::Block
                                        && md_row.is_some()
                                    {
                                        drawn.text[start.min(drawn.text.len())..]
                                            .chars()
                                            .next()
                                            .map_or(start, |c| start + c.len_utf8())
                                    } else {
                                        end
                                    };
                                    carets.push((start..end, kind));
                                }
                            }
                            // The search's matches in the drawn slice, found
                            // now: a few kilobytes of regex per row, and
                            // nothing kept for the rows off screen.
                            let mut hits: Vec<Range<usize>> = match &search {
                                Some(re) => search::hits_in(buf.tree(), re, src.clone())
                                    .into_iter()
                                    .map(|r| clip(r.start)..clip(r.end.min(range.end)))
                                    .filter(|r| r.start < r.end)
                                    .collect(),
                                None => Vec::new(),
                            };
                            // A list's places on an excerpt's line, drawn as
                            // the search's matches (docs/design/lists.md
                            // Decision 4): the file's layer, where it is now.
                            if runs_id != buf_id && places_here {
                                hits.extend(
                                    runs_buf
                                        .runs(crate::lists::PLACES_LAYER, there(&src))
                                        .iter()
                                        .map(|r| {
                                            clip(here(r.range.start))
                                                ..clip(here(r.range.end).min(range.end))
                                        })
                                        .filter(|r| r.start < r.end),
                                );
                            }
                            // A `:s`'s matches: washed as hits while it
                            // is the pattern alone, struck once the
                            // replacement is begun, with it after each.
                            let in_row = |r: &Range<usize>| {
                                r.start < range.end.max(range.start + 1) && r.end > range.start
                            };
                            let mut struck: Vec<(Range<usize>, rows::Mark)> = Vec::new();
                            for (r, _) in subst_edits.iter().filter(|(r, _)| in_row(r)) {
                                let r = clip(r.start.max(range.start))..clip(r.end.min(range.end));
                                if r.start >= r.end {
                                    continue;
                                }
                                if replacing {
                                    struck.push((
                                        r,
                                        rows::Mark {
                                            strike: true,
                                            color: Some(pal.danger),
                                            ..Default::default()
                                        },
                                    ));
                                } else {
                                    hits.push(r);
                                }
                            }
                            let inserted_text: Vec<(usize, String)> = if replacing {
                                subst_edits
                                    .iter()
                                    .filter(|(r, t)| {
                                        !t.is_empty() && r.end >= range.start && r.end <= range.end
                                    })
                                    .map(|(r, t)| {
                                        let shown = t
                                            .replace('\r', "")
                                            .replace('\n', "⏎")
                                            .replace('\t', &" ".repeat(tabstop));
                                        (clip(r.end), shown)
                                    })
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            let inserted: Vec<(usize, &str)> = inserted_text
                                .iter()
                                .map(|(b, t)| (*b, t.as_str()))
                                .collect();
                            if previewing && ln == cur_line {
                                let at = clip(primary.head);
                                if let Some(h) = hits.iter().find(|h| h.start == at) {
                                    selected.push(h.clone());
                                }
                            }
                            let flashed: Vec<Range<usize>> = flash
                                .iter()
                                .filter(|r| r.start < range.end && r.end > range.start)
                                .map(|r| clip(r.start.max(range.start))..clip(r.end.min(range.end)))
                                .filter(|r| r.start < r.end)
                                .collect();
                            // First matching paint wins. A plugin overrides a gap's
                            // own colour, which overrides the default for its kind.
                            styled.clear();
                            syntax_marks.clear();
                            for (r, color) in painted.iter().chain(&gap_paints) {
                                if r.start < range.end && r.end > range.start {
                                    let a = clip(r.start.max(range.start));
                                    let b = clip(r.end.min(range.end));
                                    if a < b {
                                        styled.push((a..b, *color));
                                    }
                                }
                            }
                            match from_files.get(ln - top) {
                                Some(MultiLine::Header(_)) => {
                                    styled.push((0..drawn.text.len(), pal.accent))
                                }
                                Some(MultiLine::Gap) => {
                                    styled.push((0..drawn.text.len(), pal.faint))
                                }
                                _ => {}
                            }
                            // A folded value can span many syntax tokens. Paint the
                            // stand-in as a value even before the parser answers.
                            for m in masks.iter().filter(|m| in_row(m)) {
                                let token = if drawn.text.trim_start().starts_with('#') {
                                    Token::Comment
                                } else {
                                    Token::String
                                };
                                let color = token_colors[token as usize].unwrap_or(pal.fg);
                                styled.push((clip(m.start)..clip(m.end), color));
                            }
                            // Paint and font style come from the same ordered token
                            // stream. Clip once and preserve earlier paint priority.
                            runs_buf.visit_runs(SYNTAX_LAYER, there(&src), |run| {
                                let a = clip(here(run.range.start));
                                let b = clip(here(run.range.end).min(range.end));
                                if a >= b {
                                    return;
                                }
                                let token = run.style as usize;
                                if let Some(&Some(color)) = token_colors.get(token) {
                                    styled.push((a..b, color));
                                }
                                if any_styled && let Some(&Some(mark)) = token_marks.get(token) {
                                    syntax_marks.push((a..b, mark));
                                }
                            });
                            syntax_marks.extend(struck);
                            // A live snippet's fields not reached yet,
                            // faintly underlined (completion.md Decision 7).
                            syntax_marks.extend(
                                snippet_marks
                                    .iter()
                                    .filter(|r| r.start < range.end && r.end > range.start)
                                    .map(|r| {
                                        let r = clip(r.start.max(range.start))
                                            ..clip(r.end.min(range.end));
                                        let m = rows::Mark {
                                            underline: true,
                                            underline_color: Some(pal.dim),
                                            ..Default::default()
                                        };
                                        (r, m)
                                    })
                                    .filter(|(r, _)| r.start < r.end),
                            );
                            syntax_marks.extend(
                                paint_marks
                                    .iter()
                                    .filter(|(r, _)| r.start < range.end && r.end > range.start)
                                    .map(|(r, m)| {
                                        (
                                            clip(r.start.max(range.start))
                                                ..clip(r.end.min(range.end)),
                                            *m,
                                        )
                                    })
                                    .filter(|(r, _)| r.start < r.end),
                            );
                            let washed: Vec<(Range<usize>, kui_native::Color)> = washes
                                .iter()
                                .filter(|(r, _)| r.start < range.end && r.end > range.start)
                                .map(|(r, c)| {
                                    (
                                        clip(r.start.max(range.start))..clip(r.end.min(range.end)),
                                        *c,
                                    )
                                })
                                .filter(|(r, _)| r.start < r.end)
                                .collect();
                            let diags = runs_buf.runs(DIAG_LAYER, there(&range));
                            let underlined: Vec<(Range<usize>, kui_native::Color)> = diags
                                .iter()
                                .filter_map(|r| {
                                    let a = clip(here(r.range.start));
                                    let b = clip(here(r.range.end).min(range.end));
                                    let c = diag_colors[(r.style as usize).min(4)];
                                    (a < b).then_some((a..b, c))
                                })
                                .collect();
                            // The worst on the row, not the first: a hint
                            // before an error on one line says the lesser.
                            // A list that writes its own notes under the
                            // lines (lists.md Decision 3) draws none. One
                            // over several lines says it on its first,
                            // underlined on the rest.
                            let row_start = there(&range).start;
                            let trailing = diags
                                .iter()
                                .filter(|r| r.range.start >= row_start)
                                .filter(|_| runs_id == buf_id || gap_paints.is_empty())
                                .min_by_key(|r| r.style)
                                .and_then(|r| {
                                    // The first line: the rest is `<C-e>`'s.
                                    let m = self.ed.diagnostics.get(runs_id, r.tag)?.first_line();
                                    Some((m, diag_colors[(r.style as usize).min(4)]))
                                })
                                .or_else(|| annotated.get(&ln).map(|t| (t.as_str(), pal.dim)));
                            // A note, not a diagnostic's message: one
                            // of the buffer's column when it has one.
                            let on_note = trailing.is_some_and(|(t, _)| {
                                annotated
                                    .get(&ln)
                                    .is_some_and(|n| std::ptr::eq(n.as_str(), t))
                            });
                            let ghost_here = ghost
                                .filter(|_| ln == cur_line)
                                .map(|g| (clip(primary.head), g));
                            let row_hints: Vec<(usize, &str)> = inlay
                                .iter()
                                .filter(|(o, _)| *o >= range.start && *o <= range.end)
                                .map(|(o, l)| (clip(*o), l.as_str()))
                                .collect();
                            // A rendered row: its form — its size, its
                            // wrap at the column's width less its number,
                            // the code's panel, a rule, an image.
                            let label = if tall {
                                format!("md{ln}")
                            } else {
                                String::new()
                            };
                            if tall && !in_table && ln == cur_line {
                                caret_row = Some(ui.child_key(&label));
                            }
                            let joined: Vec<(Range<usize>, rows::Mark)>;
                            let (marks, form) = match &md_row {
                                Some((marks, scale, code, mono, rule, wrap, img)) => {
                                    // A prose row's face, where there is one
                                    // (`font.prose`): not a code block's, a
                                    // table's or the caret's source line.
                                    let family = self.prose.filter(|_| !*mono);
                                    let stamp = crate::markdown::Heights::stamp(
                                        &drawn.text,
                                        (
                                            scale.to_bits(),
                                            *code,
                                            *rule,
                                            img.len(),
                                            in_table,
                                            family.is_some(),
                                            md_wrap,
                                        ),
                                    );
                                    // Drawn otherwise last frame: kui's
                                    // layout under the key is that text's.
                                    let stale =
                                        self.md_heights.get(&view).and_then(|k| k.stamps.get(&ln))
                                            != Some(&stamp);
                                    md_seen.push((
                                        ln,
                                        stamp,
                                        ui.layout_of(ui.child_key(&label)).map(|r| r.h + edges),
                                    ));
                                    // Images side by side, each at most its
                                    // share of the row, by aspect — `width`
                                    // is the text's, the gutter already out.
                                    let n = img.len().max(1) as f32;
                                    let max_w = ((width - 16.0 - 8.0 * (n - 1.0)) / n).max(40.0);
                                    let form = rows::RowForm {
                                        key: label,
                                        scale: *scale,
                                        family,
                                        stale,
                                        room: width,
                                        // Wrapping, a table's cells wrap
                                        // in their columns too.
                                        wrap: md_wrap.then_some(if in_table {
                                            kui_native::TextWrap::BreakSpaces
                                        } else {
                                            *wrap
                                        }),
                                        bg: code.then_some(pal.strip),
                                        // A table's rows that do not wrap
                                        // have their numbers in a column
                                        // beside the block that scrolls.
                                        gutter: (!in_table || md_wrap)
                                            .then(|| (gutter, numbers.label(ln), ln == cur_line)),
                                        gutter_at: if in_table {
                                            // Left of the table, its row's
                                            // in-flow children its cells.
                                            Some(rows::GutterAt {
                                                x: -gutter,
                                                kept: false,
                                            })
                                        } else {
                                            (!md_wrap).then_some(rows::GutterAt {
                                                x: left,
                                                kept: true,
                                            })
                                        },
                                        sign: signs.get(&ln).copied(),
                                        blame: blames.get(&ln).cloned(),
                                        rule: *rule,
                                        images: img
                                            .iter()
                                            .map(|i| match i {
                                                Ok((id, w, h)) => {
                                                    let s = (max_w / w).min(1.0);
                                                    Ok((*id, w * s, h * s))
                                                }
                                                Err(alt) => Err(alt.clone()),
                                            })
                                            .collect(),
                                        fit: in_table && !md_wrap,
                                        table: md_cells.remove(&ln).filter(|_| in_table),
                                    };
                                    (marks.as_slice(), Some(form))
                                }
                                // A code row wrapped (wrap.md): the
                                // plain row's text at the face's size,
                                // wrapped at the column's width less its
                                // number — a line too long to draw whole
                                // (`long_at`) in its window instead, one
                                // row tall, its number still in the row:
                                // a wrapping pane has no gutter column.
                                None => match wrap {
                                    Some(w) => {
                                        let stamp =
                                            crate::markdown::Heights::stamp(&drawn.text, ());
                                        let stale = self
                                            .md_heights
                                            .get(&view)
                                            .and_then(|k| k.stamps.get(&ln))
                                            != Some(&stamp);
                                        md_seen.push((
                                            ln,
                                            stamp,
                                            ui.layout_of(ui.child_key(&label)).map(|r| r.h),
                                        ));
                                        let long = range.len() >= long_at;
                                        let form = rows::RowForm {
                                            key: label,
                                            scale: 1.0,
                                            family: None,
                                            stale,
                                            // Before a column of notes,
                                            // where `emit_line` wraps it.
                                            room: note_column.filter(|_| on_note).unwrap_or(width),
                                            wrap: (!long).then_some(w),
                                            bg: None,
                                            gutter: Some((
                                                gutter,
                                                numbers.label(ln),
                                                ln == cur_line,
                                            )),
                                            gutter_at: None,
                                            sign: signs.get(&ln).copied(),
                                            blame: blames.get(&ln).cloned(),
                                            rule: false,
                                            images: Vec::new(),
                                            fit: false,
                                            table: None,
                                        };
                                        (&[][..], Some(form))
                                    }
                                    None => (&[][..], None),
                                },
                            };
                            let text_key = std::cell::Cell::new(None);
                            // A rendered row's marks and the syntax's, both.
                            let marks = if syntax_marks.is_empty() {
                                marks
                            } else if marks.is_empty() {
                                syntax_marks.as_slice()
                            } else {
                                joined = marks
                                    .iter()
                                    .cloned()
                                    .chain(syntax_marks.iter().cloned())
                                    .collect();
                                joined.as_slice()
                            };
                            let output = rows::emit_line_with(
                                &mut row_scratch,
                                ui,
                                font,
                                &pal,
                                &LineDraw {
                                    text: &drawn.text,
                                    selected: &selected,
                                    hits: &hits,
                                    flashed: &flashed,
                                    washed: &washed,
                                    styled: &styled,
                                    carets: &carets,
                                    escapes: &drawn.escapes,
                                    caret_on: blink_on || mode != Mode::Insert,
                                    access,
                                    underlined: &underlined,
                                    trailing,
                                    trailing_at: note_column.filter(|_| on_note),
                                    ghost: ghost_here,
                                    hints: &row_hints,
                                    inserted: &inserted,
                                    before: drawn.before_cols as f32 * cell_w,
                                    after: drawn.after_cols as f32 * cell_w,
                                    marks,
                                    form: form.as_ref(),
                                    // A file's header across the column.
                                    band: matches!(
                                        from_files.get(ln - top),
                                        Some(MultiLine::Header(_))
                                    )
                                    .then_some(pal.strip),
                                    sel_radius,
                                    // A tall row's text, for `gj` `gk`; a
                                    // table's rows do not wrap.
                                    text_key: (tall && !in_table).then_some(&text_key),
                                    icon_font,
                                    hang: hang_at
                                        .filter(|_| ln == cur_line)
                                        .map(|at| (clip(at), &hang_mark)),
                                },
                                (follow_row && ln == cur_line).then(|| clip(primary.head)),
                            );
                            ghost_drawn |= output.ghost;
                            if output.cell.is_some() {
                                row_cell = output.cell;
                            }
                            if let Some(k) = text_key.get() {
                                wrap_seen.push((ln, k, drawn));
                            } else {
                                previous = Some(drawn);
                            }
                        };
                        // Lines `from..to`: a row each, a table's rows in
                        // its block.
                        let mut span = |ui: &mut Ui<'_>, from: usize, to: usize| {
                            let mut ln = from;
                            while ln < to {
                                let Some(&table) = md_tables.get(&ln) else {
                                    emit(ui, ln, false, 0.0);
                                    ln += 1;
                                    continue;
                                };
                                // A table: its rows in a block that scrolls
                                // sideways on its own (the wheel's `dx`, the
                                // caret), its numbers in a column beside it.
                                let first = ln;
                                while ln < to && md_tables.get(&ln) == Some(&table) {
                                    ln += 1;
                                }
                                // Its rules above and below, when its first
                                // row and its last are in sight.
                                let lh = font.line_height;
                                let columns = md_columns.get(&table).copied().unwrap_or(0);
                                let top = first == table;
                                let bottom = !crate::markdown::is_table_line(buf, ln);
                                let grid: Vec<bool> =
                                    (first..ln).map(|l| md_cell_h.contains_key(&l)).collect();
                                let heights: Vec<f32> = (first..ln)
                                    .map(|l| md_cell_h.get(&l).copied().unwrap_or(lh))
                                    .collect();
                                let edge = |ui: &mut Ui<'_>| {
                                    ui.leaf(NodeSpec::row().height(1.0));
                                };
                                ui.with(
                                    NodeSpec::row()
                                        .grow_width()
                                        .height(Sizing::Fit)
                                        .min_height(kui_native::Min::FIT),
                                    |ui| {
                                        // Wrapping, each row has its number
                                        // beside it (`rows::GutterAt`): a
                                        // row's height is what its cells
                                        // wrap to, known after the frame.
                                        // Not wrapping, a column of them,
                                        // kept at the pane's left edge
                                        // while the pane scrolls sideways.
                                        let numbers_spec = NodeSpec::column()
                                            .width(gutter)
                                            .height(Sizing::Fit)
                                            .role(Role::None);
                                        let numbers_spec = if md_wrap {
                                            None
                                        } else if sideways {
                                            ui.leaf(NodeSpec::row().width(gutter));
                                            Some(
                                                numbers_spec
                                                    .bg(pal.panel)
                                                    .float(FloatConfig::parent().offset(left, 0.0)),
                                            )
                                        } else {
                                            Some(numbers_spec)
                                        };
                                        if let Some(numbers_spec) = numbers_spec {
                                            ui.with(numbers_spec, |ui| {
                                                if top {
                                                    edge(ui);
                                                }
                                                for (l, h) in (first..ln).zip(&heights) {
                                                    ui.with(
                                                        NodeSpec::row()
                                                            .grow_width()
                                                            .height(*h)
                                                            .pad_xy(12.0, 0.0)
                                                            .main_align(Align::End)
                                                            .cross_align(Align::Start),
                                                        |ui| {
                                                            let color = if l == cur_line {
                                                                pal.dim
                                                            } else {
                                                                pal.faint
                                                            };
                                                            ui.text(
                                                                &numbers.label(l),
                                                                rows::mono(font, &pal).color(color),
                                                            );
                                                        },
                                                    );
                                                }
                                                if bottom {
                                                    edge(ui);
                                                }
                                            });
                                        } else {
                                            ui.leaf(NodeSpec::row().width(gutter));
                                        }
                                        // Wrapping, the table is held to the
                                        // pane's width, its columns
                                        // compressed into it and their
                                        // texts wrapped; else it is as wide
                                        // as its columns, and the pane
                                        // scrolls sideways over it as over
                                        // a long line.
                                        let block_spec = NodeSpec::column()
                                            .height(Sizing::Fit)
                                            .min_height(kui_native::Min::FIT);
                                        let block_spec = if md_wrap {
                                            block_spec
                                                .grow_width()
                                                .min_width(kui_native::Min::px(0.0))
                                        } else {
                                            block_spec.width(Sizing::Fit)
                                        };
                                        ui.with_key(
                                            ui.child_key("tbl").index(table as u64),
                                            block_spec,
                                            |ui| {
                                                // A kui table: its rows' cells
                                                // line up, whatever is in them.
                                                // The caret's row is its source,
                                                // a child of the table and not
                                                // a row of it.
                                                ui.with(
                                                    NodeSpec::table()
                                                        .width(if md_wrap {
                                                            Sizing::GROW
                                                        } else {
                                                            Sizing::Fit
                                                        })
                                                        .min_width(if md_wrap {
                                                            kui_native::Min::px(0.0)
                                                        } else {
                                                            kui_native::Min::AUTO
                                                        })
                                                        .height(Sizing::Fit)
                                                        .min_height(kui_native::Min::FIT),
                                                    |ui| {
                                                        // The whole table's widest
                                                        // cells, 0px tall.
                                                        for (t, drawn) in md_ghosts
                                                            .get(&table)
                                                            .into_iter()
                                                            .flatten()
                                                        {
                                                            rows::table_ghost(
                                                                ui, font, &pal, t, drawn,
                                                            );
                                                        }
                                                        if top {
                                                            rows::table_edge(ui, columns, pal.dim);
                                                        }
                                                        for (l, cells) in (first..ln).zip(&grid) {
                                                            let mut edges = 0.0;
                                                            if l == first && top {
                                                                edges += 1.0;
                                                            }
                                                            if l + 1 == ln && bottom {
                                                                edges += 1.0;
                                                            }
                                                            if *cells {
                                                                emit(ui, l, true, edges);
                                                            } else {
                                                                // One line: the caret's source,
                                                                // or a row with no cells (`|`),
                                                                // which draws nothing and is
                                                                // still its number's height.
                                                                // Wrapping, the table's
                                                                // width, which its text wraps
                                                                // at; else as wide as it is.
                                                                let one = NodeSpec::column()
                                                                    .height(lh)
                                                                    .min_height(
                                                                        kui_native::Min::FIT,
                                                                    );
                                                                ui.with(
                                                                    if md_wrap {
                                                                        one.grow_width().min_width(
                                                                            kui_native::Min::px(
                                                                                0.0,
                                                                            ),
                                                                        )
                                                                    } else {
                                                                        one
                                                                    },
                                                                    |ui| emit(ui, l, true, edges),
                                                                );
                                                            }
                                                        }
                                                        if bottom {
                                                            rows::table_edge(ui, columns, pal.dim);
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    },
                                );
                            }
                        };
                        // A tall pane has the box and its float every
                        // frame, empty while nothing is anchored: kui
                        // stacks a float above all that opened before
                        // it, and one that came and went with the
                        // anchor came back over a menu or a toast put
                        // up in between, the rows above the caret
                        // drawn across it (2026-10-04).
                        let anchored = md_anchored
                            .map(|a| (a.y, a.line))
                            .or(tall.then_some((0.0, top)));
                        match anchored {
                            // The rows above the caret's stacked up from
                            // it: a box as tall as its row's place, and in
                            // it a float by its bottom edge, which grows
                            // upward and is cut at the pane's top.
                            Some((y, line)) => {
                                ui.with_keyed(
                                    "above",
                                    NodeSpec::column()
                                        .grow_width()
                                        .height(y)
                                        .min_height(kui_native::Min::px(y)),
                                    |ui| {
                                        ui.with_keyed(
                                            "lines above",
                                            NodeSpec::column()
                                                .grow_width()
                                                .height(Sizing::Fit)
                                                .min_height(kui_native::Min::FIT)
                                                .float(
                                                    FloatConfig::parent()
                                                        .inside(Align::Start, Align::End),
                                                ),
                                            |ui| span(ui, top, line),
                                        );
                                    },
                                );
                                span(ui, line, last);
                            }
                            None => span(ui, top, last),
                        }
                    },
                );
                lines_key = Some(lines);
                // The offset lands in this frame's positions; the clamp
                // is against last frame's content (a resize is one frame
                // late), and what the wheel pushed past it comes back.
                // Not a reveal's: that is the caret's, measured this
                // frame, on a line or at a cell the frame before may not
                // have drawn — clamped to that, the caret stood past the
                // edge until a frame more (2026-10-01). kui's layout
                // clamps it to this frame's content, and the next frame's
                // clamp brings the view's number to that.
                if sideways {
                    if let Some((x0, x1)) = row_cell
                        && let Some(offset) = reveal_offset(left, x0, x1)
                    {
                        left = offset;
                        revealed = true;
                    }
                    if let Some(geo) = ui.scroll_geometry(lines) {
                        if !revealed {
                            left = left.min(geo.max_offset.x);
                        }
                        left_room = Some(geo.max_offset.x);
                    }
                    ui.set_scroll(lines, Vec2::new(left, 0.0));
                }
            },
        );
        // The completion's popup and its panel (Decisions 2 and 10),
        // hung from the mark the caret's row left at the word's start:
        // under the row, or over it where the pane's foot leaves too
        // little room below and more above — the mark where it was last
        // frame, else where its line falls.
        let mut popup_drawn = false;
        let mut panel_drawn = false;
        if let Some(mark) = hang_mark.get() {
            let lh = font.line_height;
            let title_h = self.chrome.pane_title_h;
            let rows = popup_of.as_ref().map_or(0, |p| p.rows.len());
            let need = crate::completion_view::popup_height(rows, lh);
            let (above, room, left, over, below) = match self.layout.rects.get(&pane).copied() {
                Some(p) => {
                    let (x, y) = ui.layout_of(mark).map_or(
                        (
                            p.x,
                            p.y + title_h + cur_line.saturating_sub(top) as f32 * lh,
                        ),
                        |a| (a.x, a.y),
                    );
                    let below = p.y + p.h - (y + lh);
                    let over = y - (p.y + title_h);
                    (
                        below < need && over > below,
                        (p.x + p.w - x - 4.0).max(0.0),
                        (x - p.x - 2.0).max(0.0),
                        over,
                        below,
                    )
                }
                None => (false, width, 0.0, f32::MAX, 0.0),
            };
            let icons = self.icons.borrow();
            crate::completion_view::draw(
                ui,
                &pal,
                font,
                &icons,
                popup_of.as_deref(),
                panel_of.as_deref(),
                crate::completion_view::Place {
                    anchor: mark,
                    lh,
                    above,
                    room,
                    left,
                    over,
                    below,
                },
            );
            popup_drawn = popup_of.is_some();
            panel_drawn = panel_of.is_some();
        }
        laps.to(ui.core(), "editor: heights");
        self.ed.views[view].left = left;
        match left_room {
            Some(room) => self.left_max.insert(view, room),
            None => self.left_max.remove(&view),
        };
        self.line_cells = cells;
        self.row_scratch = row_scratch.recycle();
        if focused {
            self.ghost_shown = ghost_drawn;
            self.popup_shown = popup_drawn;
            self.panel_shown = panel_drawn;
            self.signature_shown = panel_drawn && panel_is_signature;
        }
        // The rendered rows' heights as kui laid them out last frame: a
        // row that measured otherwise than the pane scrolled by asks
        // for a frame more, which scrolls by what it measured.
        if tall {
            self.wrap_rows.insert(view, wrap_seen);
        } else {
            self.wrap_rows.remove(&view);
        }
        self.drawn_top.insert(view, top);
        match caret_row.zip(lines_key).filter(|_| tall) {
            Some((row, lines)) => {
                self.md_anchor.insert(
                    view,
                    crate::markdown::Anchor {
                        buffer: buf_id,
                        version: self.ed.buffers[buf_id].version(),
                        head: self.ed.views[view].sels.primary().head,
                        row,
                        lines,
                    },
                );
            }
            None => {
                self.md_anchor.remove(&view);
            }
        }
        if tall {
            // A row's layout last frame is its height only when the row
            // under its key drew the same then: after a buffer switched
            // or lines went in above, the key was another line's. A row
            // not measured yet asks for the frame that measures it.
            let known = self.md_heights.entry(view).or_default();
            let mut moved = false;
            let mut stamps = HashMap::with_capacity(md_seen.len());
            for (ln, stamp, h) in md_seen {
                let same = known.stamps.get(&ln) == Some(&stamp);
                match h.filter(|_| same) {
                    Some(h) => {
                        if known.by_line.get(&ln).is_none_or(|k| (k - h).abs() > 0.5) {
                            moved = true;
                        }
                        known.by_line.insert(ln, h);
                    }
                    // Once per row drawn anew, not every frame for a
                    // row kui has no layout of.
                    None => moved |= !same,
                }
                stamps.insert(ln, stamp);
            }
            known.stamps = stamps;
            if moved {
                ui.request_frame_for("markdown heights");
            }
        }
        laps.end(ui.core());
        if focused {
            self.focus_sink(ui, sink);
        }
    }
}

/// The bytes selection `s` shows as selected in `mode`: a linewise visual
/// selection its whole lines with their newlines, a charwise one through
/// the char under its end, any other its range.
fn shown(
    buf: &kawoosh_doc::Buffer,
    s: &kawoosh_editor::Selection,
    mode: Mode,
    linewise: bool,
) -> (usize, usize) {
    let r = s.range();
    if mode == Mode::Visual && linewise {
        (
            buf.line_start(buf.line_of(r.start)),
            buf.line_range(buf.line_of(r.end)).end + 1,
        )
    } else if mode == Mode::Visual {
        (r.start, buf.next_char(r.end).max(r.end + 1))
    } else {
        (r.start, r.end)
    }
}

/// A pane's name fitted as far as `fits` allows: whole when it fits;
/// else a path in it — after a lead such as `dir: ` or `undo · ` — cut
/// as the status line cuts one ([`fit_path`](crate::statusline::fit_path)),
/// the lead kept; else as it is, for the title's ellipsis to cut.
pub(crate) fn fit_title(name: &str, mut fits: impl FnMut(&str) -> bool) -> String {
    use std::path::is_separator;
    if fits(name) {
        return name.to_string();
    }
    let Some(sep) = name.find(is_separator) else {
        return name.to_string();
    };
    let lead = [": ", " · "]
        .iter()
        .filter_map(|l| name[..sep].rfind(l).map(|at| at + l.len()))
        .max()
        .unwrap_or(0);
    let (head, rest) = name.split_at(lead);
    let (dirs, last) = crate::statusline::fit_path(head, rest, &mut fits);
    format!("{dirs}{last}")
}

/// The hover group of pane `pane`'s title bar: the bar and what is in
/// it, whose hover shows the pane's close button.
pub(crate) fn title_group(pane: PaneId) -> String {
    format!("pane-title{pane}")
}

#[cfg(test)]
mod tests {
    use super::fit_title;

    #[test]
    fn a_long_name_is_cut_as_a_path_behind_its_lead() {
        let at = |n: usize| move |s: &str| s.chars().count() <= n;
        let sep = std::path::MAIN_SEPARATOR;
        let name = format!("dir: {sep}Users{sep}q{sep}projects{sep}kawoosh{sep}worktrees");
        assert_eq!(fit_title(&name, at(100)), name, "whole when it fits");
        assert_eq!(
            fit_title(&name, at(25)),
            format!("dir: {sep}U{sep}q{sep}p{sep}k{sep}worktrees")
        );
        let undo = format!("undo · src{sep}deep{sep}file.rs");
        assert_eq!(
            fit_title(&undo, at(20)),
            format!("undo · s{sep}d{sep}file.rs")
        );
        // Nothing to cut: the ellipsis's.
        assert_eq!(
            fit_title("a long terminal title", at(5)),
            "a long terminal title"
        );
    }
}
