//! The icon set and the key caps (docs/design/icons.md): every
//! picture-like element — a close button, a fold, a done mark, a key —
//! drawn with kui's vectors in a box of its own instead of set as a
//! glyph, which sits wherever its face's metrics put it.
//!
//! An icon is data, [`Part`]s in a box of side 1, `y` down; one
//! function ([`resolve`]) turns a shape at a size into what is drawn,
//! and both the chrome ([`icon`]) and a Lua view (`kawoosh.icon`, built
//! by [`lua_door`]) draw that. The set is one, shared: a user's
//! `kawoosh.icons.close = { … }` is the tab's close button too.
//!
//! Keys are caps: [`caps`] reads the keymap's notation (`<C-w>j`) into
//! one cap a key, its modifiers and named keys as icons, and [`keys`]
//! / [`legend_items`] draw them; boot.lua's `ctx.keys` and `ctx.legend`
//! draw the same from Lua with [`CAP`]'s measures.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use kawoosh_editor::keymap::{LEADER, parse_notation};
use kui_native::{Align, Color, FontFamily, FontId, NodeSpec, Stroke, TextStyle, Ui, Vec2};

/// One piece of an icon, in a box of side 1, `y` down.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// A round-capped line through the points; `width` a share of the
    /// side (1 px at least); `curve` a smooth curve through them.
    Stroke {
        points: Vec<[f32; 2]>,
        width: f32,
        curve: bool,
    },
    /// A filled outline, up to eight points (kui's polygon).
    Fill { points: Vec<[f32; 2]> },
    /// A disc of radius `r`, centred.
    Dot { r: f32 },
    /// A character centred in the box at `scale` of its side: the way
    /// out to a font's picture (a Nerd Font's).
    Glyph { text: String, scale: f32 },
}

pub type Shape = Vec<Part>;

/// A stroke's width, as a share of the side, unless a part says.
pub const STROKE: f32 = 0.1;
/// The most points kui's polygon takes.
pub const FILL_MAX: usize = 8;

/// The set's names, in the order `kawoosh.icon_names()` lists them.
pub const NAMES: &[&str] = &[
    "close",
    "check",
    "dot",
    "chevron-right",
    "chevron-left",
    "chevron-up",
    "chevron-down",
    "folded",
    "unfolded",
    "arrow-up",
    "arrow-down",
    "download",
    "arrow-left",
    "arrow-right",
    "return",
    "tab",
    "backspace",
    "delete",
    "ctrl",
    "alt",
    "shift",
    "cmd",
    "missing",
];

/// The kinds of things a candidate or a symbol is, each with its icon:
/// Nerd Fonts' codicons, VS Code's own glyphs (completion.md Decision
/// 9). LSP's completion kinds and symbol kinds share the names (a
/// space in one, `enum member`, is a `-` here); `word`, `symbol`,
/// `type` and `macro` are kawoosh's own — a buffer's word, an outline's
/// name of no kind it knows. In the set as icons of their own, so
/// `kawoosh.icons.function = { … }` is every function's.
pub const KINDS: &[(&str, char)] = &[
    ("text", '\u{EA93}'),
    ("method", '\u{EA8C}'),
    ("function", '\u{EA8C}'),
    ("constructor", '\u{EA8C}'),
    ("field", '\u{EB5F}'),
    ("variable", '\u{EA88}'),
    ("class", '\u{EB5B}'),
    ("interface", '\u{EB61}'),
    ("module", '\u{EA8B}'),
    ("property", '\u{EB65}'),
    ("unit", '\u{EA96}'),
    ("value", '\u{EA95}'),
    ("enum", '\u{EA95}'),
    ("keyword", '\u{EB62}'),
    ("snippet", '\u{EB66}'),
    ("color", '\u{EB5C}'),
    ("file", '\u{EB60}'),
    ("reference", '\u{EB36}'),
    ("folder", '\u{EA83}'),
    ("enum-member", '\u{EB5E}'),
    ("constant", '\u{EB5D}'),
    ("struct", '\u{EA91}'),
    ("event", '\u{EA86}'),
    ("operator", '\u{EB64}'),
    ("type-parameter", '\u{EA92}'),
    ("namespace", '\u{EA8B}'),
    ("package", '\u{EB29}'),
    ("string", '\u{EB8D}'),
    ("number", '\u{EA90}'),
    ("boolean", '\u{EA8F}'),
    ("array", '\u{EA8A}'),
    ("object", '\u{EA8B}'),
    ("key", '\u{EA93}'),
    ("null", '\u{EA8F}'),
    ("word", '\u{EA93}'),
    ("symbol", '\u{EB63}'),
    ("type", '\u{EA92}'),
    ("macro", '\u{EB63}'),
];

/// The icon of a kind as a source or a server names it — `enum
/// member`, `Function` — or `symbol`'s for one the table lacks.
pub fn kind_icon(kind: &str) -> String {
    let name = kind.trim().to_ascii_lowercase().replace(' ', "-");
    if KINDS.iter().any(|(k, _)| *k == name) {
        name
    } else {
        "symbol".into()
    }
}

/// The family every glyph kawoosh draws itself is set in when
/// `font.icons` names none it has (fonts.md Decision 6).
pub const ICONS_FAMILY: &str = "Symbols Nerd Font Mono";

fn line(points: &[[f32; 2]]) -> Part {
    Part::Stroke {
        points: points.to_vec(),
        width: STROKE,
        curve: false,
    }
}

fn fill(points: &[[f32; 2]]) -> Part {
    Part::Fill {
        points: points.to_vec(),
    }
}

/// A ring of twelve sides about `c`: a loop of ⌘, as round as a
/// stroke this small shows.
fn ring(c: [f32; 2], r: f32) -> Part {
    let pts: Vec<[f32; 2]> = (0..=12)
        .map(|k| {
            let a = k as f32 * std::f32::consts::TAU / 12.0;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect();
    line(&pts)
}

/// The shipped shape of `name`, or none for a name the set lacks.
pub fn default_shape(name: &str) -> Option<Shape> {
    Some(match name {
        "close" => vec![
            line(&[[0.3, 0.3], [0.7, 0.7]]),
            line(&[[0.3, 0.7], [0.7, 0.3]]),
        ],
        "check" => vec![line(&[[0.22, 0.52], [0.42, 0.72], [0.78, 0.32]])],
        "dot" => vec![Part::Dot { r: 0.22 }],
        "chevron-right" => vec![line(&[[0.4, 0.25], [0.62, 0.5], [0.4, 0.75]])],
        "chevron-left" => vec![line(&[[0.6, 0.25], [0.38, 0.5], [0.6, 0.75]])],
        "chevron-up" => vec![line(&[[0.25, 0.6], [0.5, 0.38], [0.75, 0.6]])],
        "chevron-down" => vec![line(&[[0.25, 0.4], [0.5, 0.62], [0.75, 0.4]])],
        "folded" => vec![fill(&[[0.36, 0.24], [0.7, 0.5], [0.36, 0.76]])],
        "unfolded" => vec![fill(&[[0.24, 0.36], [0.76, 0.36], [0.5, 0.7]])],
        "arrow-up" => vec![
            line(&[[0.5, 0.82], [0.5, 0.2]]),
            line(&[[0.27, 0.43], [0.5, 0.2], [0.73, 0.43]]),
        ],
        "arrow-down" => vec![
            line(&[[0.5, 0.18], [0.5, 0.8]]),
            line(&[[0.27, 0.57], [0.5, 0.8], [0.73, 0.57]]),
        ],
        "download" => vec![
            line(&[[0.5, 0.1], [0.5, 0.61]]),
            line(&[[0.28, 0.4], [0.5, 0.62], [0.72, 0.4]]),
            line(&[[0.1, 0.64], [0.1, 0.88], [0.9, 0.88], [0.9, 0.64]]),
        ],
        "arrow-left" => vec![
            line(&[[0.82, 0.5], [0.2, 0.5]]),
            line(&[[0.43, 0.27], [0.2, 0.5], [0.43, 0.73]]),
        ],
        "arrow-right" => vec![
            line(&[[0.18, 0.5], [0.8, 0.5]]),
            line(&[[0.57, 0.27], [0.8, 0.5], [0.57, 0.73]]),
        ],
        "return" => vec![
            line(&[[0.78, 0.22], [0.78, 0.62], [0.22, 0.62]]),
            line(&[[0.4, 0.44], [0.22, 0.62], [0.4, 0.8]]),
        ],
        "tab" => vec![
            line(&[[0.16, 0.5], [0.72, 0.5]]),
            line(&[[0.52, 0.3], [0.72, 0.5], [0.52, 0.7]]),
            line(&[[0.84, 0.26], [0.84, 0.74]]),
        ],
        "backspace" => vec![
            line(&[
                [0.1, 0.5],
                [0.34, 0.24],
                [0.9, 0.24],
                [0.9, 0.76],
                [0.34, 0.76],
                [0.1, 0.5],
            ]),
            line(&[[0.5, 0.4], [0.7, 0.6]]),
            line(&[[0.5, 0.6], [0.7, 0.4]]),
        ],
        "delete" => vec![
            line(&[
                [0.9, 0.5],
                [0.66, 0.24],
                [0.1, 0.24],
                [0.1, 0.76],
                [0.66, 0.76],
                [0.9, 0.5],
            ]),
            line(&[[0.3, 0.4], [0.5, 0.6]]),
            line(&[[0.3, 0.6], [0.5, 0.4]]),
        ],
        "ctrl" => vec![line(&[[0.26, 0.6], [0.5, 0.34], [0.74, 0.6]])],
        "alt" => vec![
            line(&[[0.14, 0.32], [0.38, 0.32], [0.62, 0.7], [0.86, 0.7]]),
            line(&[[0.6, 0.32], [0.86, 0.32]]),
        ],
        "shift" => vec![line(&[
            [0.5, 0.16],
            [0.84, 0.5],
            [0.66, 0.5],
            [0.66, 0.82],
            [0.34, 0.82],
            [0.34, 0.5],
            [0.16, 0.5],
            [0.5, 0.16],
        ])],
        "cmd" => vec![
            line(&[[0.38, 0.28], [0.38, 0.72]]),
            line(&[[0.62, 0.28], [0.62, 0.72]]),
            line(&[[0.28, 0.38], [0.72, 0.38]]),
            line(&[[0.28, 0.62], [0.72, 0.62]]),
            ring([0.28, 0.28], 0.1),
            ring([0.72, 0.28], 0.1),
            ring([0.28, 0.72], 0.1),
            ring([0.72, 0.72], 0.1),
        ],
        "missing" => vec![line(&[
            [0.22, 0.22],
            [0.78, 0.22],
            [0.78, 0.78],
            [0.22, 0.78],
            [0.22, 0.22],
        ])],
        kind => {
            let (_, c) = KINDS.iter().find(|(k, _)| *k == kind)?;
            vec![Part::Glyph {
                text: c.to_string(),
                scale: 1.0,
            }]
        }
    })
}

/// The set: the shipped shapes and the user's over them, and the
/// colour an icon is drawn in when its caller names none.
pub struct Icons {
    own: BTreeMap<String, Shape>,
    /// The theme's foreground, as the frame last set it.
    pub fg: Color,
    /// The family every glyph is set in (`font.icons`, completion.md
    /// Decision 9) — never the text's, so a patched `font.family`
    /// cannot draw its own at its own width — and its name, which a
    /// Lua view's text names it by.
    pub font: Option<FontId>,
    pub family: String,
    /// A glyph's advance in that family as a share of its size: a
    /// glyph is set so its advance is the box's side, one cell where
    /// the box is a cell (Symbols Nerd Font Mono's are an em).
    pub advance: f32,
    /// The editor face's cell as a share of its size: an icon a cell
    /// wide at a text's size is that share of it.
    pub cell: f32,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            own: BTreeMap::new(),
            fg: crate::palette::Pal::default().fg,
            font: None,
            family: ICONS_FAMILY.into(),
            advance: 1.0,
            cell: 0.5,
        }
    }
}

pub type Shared = Rc<RefCell<Icons>>;

impl Icons {
    /// `name`'s shape: the user's, else the shipped one, else
    /// `missing`'s, so a name the set lacks is seen.
    pub fn shape(&self, name: &str) -> Shape {
        self.own
            .get(name)
            .cloned()
            .or_else(|| default_shape(name))
            .unwrap_or_else(|| self.shape("missing"))
    }

    /// Whether `name` is in the set, shipped or the user's.
    pub fn has(&self, name: &str) -> bool {
        self.own.contains_key(name) || default_shape(name).is_some()
    }

    /// Replaces `name`'s shape; `None` puts the shipped one back.
    pub fn define(&mut self, name: &str, shape: Option<Shape>) {
        match shape {
            Some(s) => {
                self.own.insert(name.to_string(), s);
            }
            None => {
                self.own.remove(name);
            }
        }
    }

    /// `name` at `size`: [`resolve`]'s, a glyph set so its advance is
    /// at most the side (`advance`), never past its box.
    pub fn resolve(&self, name: &str, size: f32) -> Vec<Prim> {
        let mut prims = resolve(&self.shape(name), size);
        for p in &mut prims {
            if let Prim::Glyph { size, .. } = p {
                *size /= self.advance.max(0.1);
            }
        }
        prims
    }

    /// One cell of the editor's face at text size `size`: the side of
    /// an icon's box beside that text (completion.md Decision 9).
    pub fn cell_at(&self, size: f32) -> f32 {
        (size * self.cell).round().max(1.0)
    }

    /// The text style a glyph is set in at `size`: the icons' family,
    /// its line the glyph's size, so the em box is the line's and the
    /// glyph sits in the middle of the box it is centred in.
    pub fn glyph_style(&self, size: f32, color: Color) -> TextStyle {
        let s = TextStyle::new(size).line_height(size).color(color).nowrap();
        match self.font {
            Some(id) => s.family(FontFamily::Custom(id)),
            None => s,
        }
    }

    /// Every name: the shipped ones, then the user's own.
    pub fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = NAMES
            .iter()
            .copied()
            .chain(KINDS.iter().map(|(k, _)| *k))
            .map(|s| s.to_string())
            .collect();
        for k in self.own.keys() {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }
}

/// What a shape is drawn as in a box of side `size`, in the box's
/// space: what the chrome draws and what `kawoosh.icon` returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Line {
        points: Vec<Vec2>,
        width: f32,
        curve: bool,
    },
    Poly {
        points: Vec<Vec2>,
    },
    Dot {
        d: f32,
    },
    Glyph {
        text: String,
        size: f32,
    },
}

/// A shape at `size`: points scaled into the box, a stroke 1 px at the
/// least.
pub fn resolve(shape: &Shape, size: f32) -> Vec<Prim> {
    let at = |p: &[f32; 2]| Vec2::new(p[0] * size, p[1] * size);
    shape
        .iter()
        .map(|p| match p {
            Part::Stroke {
                points,
                width,
                curve,
            } => Prim::Line {
                points: points.iter().map(at).collect(),
                width: (width * size).max(1.0),
                curve: *curve,
            },
            Part::Fill { points } => Prim::Poly {
                points: points.iter().take(FILL_MAX).map(at).collect(),
            },
            Part::Dot { r } => Prim::Dot {
                d: (2.0 * r * size).max(1.0),
            },
            Part::Glyph { text, scale } => Prim::Glyph {
                text: text.clone(),
                size: scale * size,
            },
        })
        .collect()
}

/// An icon's box: a square of `size`, what is in flow (a dot, a glyph)
/// centred in it. A caller adds its key, click and label.
pub fn icon_box(size: f32) -> NodeSpec {
    NodeSpec::row()
        .size(size, size)
        .main_align(Align::Center)
        .cross_align(Align::Center)
}

/// Draws `name` into the box open now, which is `size` square.
pub fn draw(ui: &mut Ui<'_>, icons: &Icons, name: &str, size: f32, color: Color) {
    for p in icons.resolve(name, size) {
        match p {
            Prim::Line {
                points,
                width,
                curve,
            } => {
                let mut s = Stroke::new(width, color);
                if curve {
                    s = s.curve();
                }
                ui.polyline(&points, s, NodeSpec::row());
            }
            Prim::Poly { points } => ui.polygon(&points, NodeSpec::row().bg(color)),
            Prim::Dot { d } => {
                ui.leaf(NodeSpec::row().size(d, d).radius(d / 2.0).bg(color));
            }
            Prim::Glyph { text, size } => {
                ui.text(&text, icons.glyph_style(size, color));
            }
        }
    }
}

/// `name` in a box of its own, `size` square, in the row open now.
pub fn icon(ui: &mut Ui<'_>, icons: &Icons, name: &str, size: f32, color: Color) {
    ui.with(icon_box(size), |ui| draw(ui, icons, name, size, color));
}

/// An install or update keeps the same space as its state changes.
#[derive(Clone, Copy)]
pub(crate) enum TransferIcon {
    Download,
    Progress(Option<u32>),
}

impl TransferIcon {
    pub const GAP: f32 = 4.0;

    pub fn draw(self, ui: &mut Ui<'_>, icons: &Icons, size: f32, color: Color) {
        match self {
            Self::Download => {
                ui.with_keyed("icon download", icon_box(size), |ui| {
                    icon(ui, icons, "download", (size * 0.8).round(), color)
                });
            }
            Self::Progress(percent) => draw_ring(ui, size, percent, color),
        }
    }

    /// Keep the progress value accessible while the entire label and
    /// ring act as one shortcut to the live log.
    pub fn progress_spec(self, cell: NodeSpec, help: &str, run: &str) -> NodeSpec {
        let cell = cell
            .role(kui_native::Role::Progress)
            .label(format!("{help} · Open live log"))
            .cursor(kui_native::CursorShape::Pointer)
            .on_click(crate::msg::Msg::Chrome {
                run: run.to_owned(),
            });
        match self {
            Self::Progress(Some(pct)) => cell
                .value_min(0.)
                .value_max(100.)
                .value_now(pct as f32)
                .tooltip(&format!("{help} {pct}% · Open live log")),
            _ => cell.tooltip(&format!("{help} · Open live log")),
        }
    }
}

/// A download fills clockwise from twelve. While the total is unknown,
/// turn a fixed arc so the renderer can reuse its mask.
fn draw_ring(ui: &mut Ui<'_>, side: f32, percent: Option<u32>, color: Color) {
    let r = side / 2.0;
    let arc = |sweep| kui_native::Path::sector(r, r, r, r * 0.66, -0.25, sweep);
    ui.with(icon_box(side), |ui| {
        ui.path_keyed(
            "track",
            &arc(1.0),
            NodeSpec::row().bg(color.with_alpha(0.25)),
        );
        let fill = match percent {
            Some(0) => return,
            Some(pct) => arc(pct.min(100) as f32 / 100.0),
            None => {
                let now = ui.now();
                ui.request_frame_at(now + 1.0 / 24.0);
                arc(0.32).pivot(r, r).rotated(now.fract() as f32)
            }
        };
        ui.path_keyed("progress", &fill, NodeSpec::row().bg(color));
    });
}

/// `name` beside text of size `size`, in a box one cell of the
/// editor's face wide, centred on the line its row centres it on
/// (completion.md Decision 9): a kind's codicon in the popup, a
/// picker's row. Labelled `icon NAME`, which a test finds it by.
pub fn cell_icon(ui: &mut Ui<'_>, icons: &Icons, name: &str, size: f32, color: Color) {
    let side = icons.cell_at(size);
    ui.with_keyed(&format!("icon {name}"), icon_box(side), |ui| {
        draw(ui, icons, name, side, color)
    });
}

/// Whether `c` is an icon's character rather than text's: Unicode's
/// Private Use Areas, where Nerd Fonts put every icon — a status
/// segment's, the strip's marks — so kawoosh's chrome sets it in
/// `font.icons`, never the text's family (completion.md Decision 9).
pub fn is_icon_char(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

/// Whether any of `parts` holds an icon's character.
pub fn has_icons<'a>(parts: impl IntoIterator<Item = &'a str>) -> bool {
    parts.into_iter().any(|t| t.chars().any(is_icon_char))
}

/// A line of chrome text in its parts' colours, every icon's character
/// in it a glyph of `font.icons` in a box one cell wide, centred on the
/// line, the text between in `style`: a status segment's `● 3`, the
/// strip's marks. A row of nodes, one line, no wrap.
pub fn text_with_icons(ui: &mut Ui<'_>, icons: &Icons, parts: &[(&str, Color)], style: TextStyle) {
    let side = icons.cell_at(style.size);
    ui.with(NodeSpec::row().cross_align(Align::Center), |ui| {
        for (t, c) in parts {
            let mut run = 0;
            for (b, ch) in t.char_indices() {
                if !is_icon_char(ch) {
                    continue;
                }
                if run < b {
                    ui.text(&t[run..b], style.color(*c));
                }
                let glyph = &t[b..b + ch.len_utf8()];
                ui.with(icon_box(side), |ui| {
                    let size = side / icons.advance.max(0.1);
                    ui.text(glyph, icons.glyph_style(size, *c));
                });
                run = b + ch.len_utf8();
            }
            if run < t.len() {
                ui.text(&t[run..], style.color(*c));
            }
        }
    });
}

/// How wide [`text_with_icons`] draws `text`: its text measured, a cell
/// an icon.
pub fn text_width(ui: &mut Ui<'_>, icons: &Icons, text: &str, style: &TextStyle) -> f32 {
    if !text.chars().any(is_icon_char) {
        return ui.measure_text(text, style, None).width;
    }
    let cells = text.chars().filter(|c| is_icon_char(*c)).count() as f32;
    let rest: String = text.chars().filter(|c| !is_icon_char(*c)).collect();
    ui.measure_text(&rest, style, None).width + cells * icons.cell_at(style.size)
}

impl crate::app::Kawoosh {
    /// The family every glyph kawoosh draws is set in (`font.icons`) as
    /// resolved — its handle and its name — and an icon's cell beside
    /// the editor's text: for a test.
    pub fn icons_family(&self) -> (Option<FontId>, String, f32) {
        let set = self.icons.borrow();
        (set.font, set.family.clone(), set.cell_at(self.face.size))
    }
}

// ------------------------------------------------------------------ keys

/// What is on a cap: an icon, or a word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CapPart {
    Icon(&'static str),
    Text(String),
}

/// A cap's measures, the Lua half's too (`kawoosh._cap`).
pub struct CapMeasures {
    /// Inside the cap, either side.
    pub pad: f32,
    pub radius: f32,
    pub border: f32,
    /// Between two caps of one sequence.
    pub gap: f32,
    /// Between a cap's modifiers and its key.
    pub part_gap: f32,
    /// Between two sequences of one legend item (`j` `k`).
    pub alt_gap: f32,
    /// Between an item's keys and its words.
    pub word_gap: f32,
    /// Between a legend's items.
    pub item_gap: f32,
}

pub const CAP: CapMeasures = CapMeasures {
    pad: 3.0,
    radius: 3.0,
    border: 1.0,
    gap: 2.0,
    part_gap: 1.0,
    alt_gap: 5.0,
    word_gap: 4.0,
    item_gap: 12.0,
};

pub use kawoosh_editor::host::Host;

/// The caps a notation is drawn as: one a key, a chord's modifiers in
/// it before its key — on a Mac ⌃⌥⇧⌘ as icons, in the Mac's order;
/// elsewhere as that keyboard's words, `ctrl+shift+j`, `win+s`
/// (`super+s` on Linux). A letter keeps its case (`j` and `J` are two
/// keys); a chord's capital is its shift spelled out (`<C-H>` is ⌃⇧h,
/// the which-key's rule).
pub fn caps(notation: &str) -> Vec<Vec<CapPart>> {
    caps_on(notation, Host::HERE)
}

/// [`caps`] as `host` spells them.
pub fn caps_on(notation: &str, host: Host) -> Vec<Vec<CapPart>> {
    parse_notation(notation)
        .iter()
        .map(|k| cap(k, host))
        .collect()
}

fn named(key: &str) -> Option<CapPart> {
    Some(match key {
        "CR" => CapPart::Icon("return"),
        "Tab" => CapPart::Icon("tab"),
        "BS" => CapPart::Icon("backspace"),
        "Del" => CapPart::Icon("delete"),
        "Up" => CapPart::Icon("arrow-up"),
        "Down" => CapPart::Icon("arrow-down"),
        "Left" => CapPart::Icon("arrow-left"),
        "Right" => CapPart::Icon("arrow-right"),
        "Esc" => CapPart::Text("esc".into()),
        "Space" => CapPart::Text("spc".into()),
        "Home" => CapPart::Text("home".into()),
        "End" => CapPart::Text("end".into()),
        "PageUp" => CapPart::Text("pgup".into()),
        "PageDown" => CapPart::Text("pgdn".into()),
        "Insert" => CapPart::Text("ins".into()),
        _ => return None,
    })
}

fn cap(key: &str, host: Host) -> Vec<CapPart> {
    if key == LEADER {
        return vec![CapPart::Text("spc".into())];
    }
    let Some(inner) = key.strip_prefix('<').and_then(|k| k.strip_suffix('>')) else {
        return vec![CapPart::Text(key.to_string())];
    };
    // `<D-->`: the minus key under ⌘.
    let (mods, base) = match inner.strip_suffix("--") {
        Some(m) => (m, "-"),
        None => match inner.rsplit_once('-') {
            Some((m, b)) => (m, b),
            None => ("", inner),
        },
    };
    let has = |m: &str| mods.split('-').any(|x| x == m);
    let capital = base.len() == 1 && base.as_bytes()[0].is_ascii_uppercase();
    let (ctrl, alt) = (has("C"), has("A") || has("M"));
    let (shift, sup) = (has("S") || (capital && !mods.is_empty()), has("D"));
    let base = match named(base) {
        Some(p) => p,
        None if capital && !mods.is_empty() => CapPart::Text(base.to_ascii_lowercase()),
        None => CapPart::Text(base.to_string()),
    };
    let mut out = Vec::new();
    if host == Host::Mac {
        for (held, name) in [(ctrl, "ctrl"), (alt, "alt"), (shift, "shift"), (sup, "cmd")] {
            if held {
                out.push(CapPart::Icon(name));
            }
        }
        out.push(base);
        return out;
    }
    // A PC's order, the system's key first (`win+shift+s`), and one
    // text with the key when the key is text, so the face spaces it.
    let sup_word = if host == Host::Windows {
        "win"
    } else {
        "super"
    };
    let mut words = String::new();
    for (held, word) in [
        (sup, sup_word),
        (ctrl, "ctrl"),
        (alt, "alt"),
        (shift, "shift"),
    ] {
        if held {
            words.push_str(word);
            words.push('+');
        }
    }
    match base {
        CapPart::Text(t) => out.push(CapPart::Text(words + &t)),
        icon => {
            if !words.is_empty() {
                out.push(CapPart::Text(words));
            }
            out.push(icon);
        }
    }
    out
}

/// How caps are drawn: the text of their keys (its size the icons'),
/// and the outline's colour.
#[derive(Clone, Copy)]
pub struct KeyStyle {
    pub text: TextStyle,
    pub border: Color,
}

impl KeyStyle {
    pub fn new(text: TextStyle, border: Color) -> Self {
        Self { text, border }
    }

    fn color(&self) -> Color {
        self.text.color.unwrap_or(Color::TRANSPARENT)
    }
}

/// A cap's box: as tall as its text's line, padded only sideways, so a
/// line with a cap in it is no taller than without.
fn cap_box(line_h: f32, border: Color) -> NodeSpec {
    NodeSpec::row()
        .min_height(line_h)
        .pad_xy(CAP.pad, 0.0)
        .gap(CAP.part_gap)
        .radius(CAP.radius)
        .border(CAP.border, border)
        .cross_align(Align::Center)
}

fn line_h(ui: &mut Ui<'_>, style: &KeyStyle) -> f32 {
    ui.measure_text("Mg", &style.text, None).height
}

/// `notation` as caps, a row of its own in the row open now, keyed by
/// the notation (a test finds `<C-w>`'s caps by it).
pub fn keys(ui: &mut Ui<'_>, icons: &Icons, notation: &str, style: &KeyStyle) {
    let lh = line_h(ui, style);
    ui.with_keyed(
        notation,
        NodeSpec::row().gap(CAP.gap).cross_align(Align::Center),
        |ui| {
            for c in caps(notation) {
                ui.with(cap_box(lh, style.border), |ui| {
                    for p in &c {
                        match p {
                            CapPart::Icon(name) => {
                                icon(ui, icons, name, style.text.size, style.color())
                            }
                            CapPart::Text(t) => ui.text(t, style.text),
                        }
                    }
                });
            }
        },
    );
}

/// How wide [`keys`] draws `notation`.
pub fn keys_width(ui: &mut Ui<'_>, notation: &str, style: &KeyStyle) -> f32 {
    let all = caps(notation);
    let mut w = CAP.gap * all.len().saturating_sub(1) as f32;
    for c in &all {
        w += 2.0 * CAP.pad + CAP.part_gap * c.len().saturating_sub(1) as f32;
        for p in c {
            w += match p {
                CapPart::Icon(_) => style.text.size,
                CapPart::Text(t) => ui.measure_text(t, &style.text, None).width,
            };
        }
    }
    w
}

/// A legend's items, each its keys as caps — the alternatives a few
/// px apart — and its words after, drawn into the row open now, which
/// wraps between them (a strip, `Tab::strip`), never inside one.
pub fn legend_items(
    ui: &mut Ui<'_>,
    icons: &Icons,
    items: &[(&[&str], &str)],
    style: &KeyStyle,
    words: TextStyle,
) {
    for (i, (alts, what)) in items.iter().enumerate() {
        ui.with_key(
            ui.child_key("legend").index(i as u64),
            NodeSpec::row().gap(CAP.word_gap).cross_align(Align::Center),
            |ui| {
                ui.with(
                    NodeSpec::row().gap(CAP.alt_gap).cross_align(Align::Center),
                    |ui| {
                        for k in alts.iter() {
                            keys(ui, icons, k, style);
                        }
                    },
                );
                ui.text(what, words);
            },
        );
    }
}

// ------------------------------------------------------------------ Lua

fn shape_table(lua: &mlua::Lua, shape: &Shape) -> mlua::Result<mlua::Table> {
    let pts = |points: &[[f32; 2]]| -> mlua::Result<mlua::Table> {
        let t = lua.create_table()?;
        for (i, p) in points.iter().enumerate() {
            t.set(i + 1, lua.create_sequence_from([p[0], p[1]])?)?;
        }
        Ok(t)
    };
    let out = lua.create_table()?;
    for (i, p) in shape.iter().enumerate() {
        let t = lua.create_table()?;
        match p {
            Part::Stroke {
                points,
                width,
                curve,
            } => {
                t.set("stroke", pts(points)?)?;
                t.set("width", *width)?;
                if *curve {
                    t.set("curve", true)?;
                }
            }
            Part::Fill { points } => t.set("fill", pts(points)?)?,
            Part::Dot { r } => t.set("dot", *r)?,
            Part::Glyph { text, scale } => {
                t.set("glyph", text.as_str())?;
                t.set("scale", *scale)?;
            }
        }
        out.set(i + 1, t)?;
    }
    Ok(out)
}

fn bad(s: String) -> mlua::Error {
    mlua::Error::runtime(s)
}

/// A shape from Lua: a list of parts, each `stroke =`, `fill =`, `dot =`
/// or `glyph =` (docs/design/icons.md Decision 2).
fn shape_of(name: &str, t: &mlua::Table) -> mlua::Result<Shape> {
    let pts = |what: &str, v: mlua::Table| -> mlua::Result<Vec<[f32; 2]>> {
        let mut out = Vec::new();
        for p in v.sequence_values::<mlua::Table>() {
            let p = p.map_err(|_| bad(format!("icon {name}: a {what} point is {{x, y}}")))?;
            out.push([p.get(1)?, p.get(2)?]);
        }
        if out.len() < 2 && what == "stroke" {
            return Err(bad(format!(
                "icon {name}: a stroke wants two points or more"
            )));
        }
        if !(3..=FILL_MAX).contains(&out.len()) && what == "fill" {
            return Err(bad(format!(
                "icon {name}: a fill wants 3 to {FILL_MAX} points"
            )));
        }
        Ok(out)
    };
    let mut shape = Vec::new();
    for part in t.sequence_values::<mlua::Table>() {
        let part = part.map_err(|_| bad(format!("icon {name}: a part is a table")))?;
        if let Some(s) = part.get::<Option<mlua::Table>>("stroke")? {
            shape.push(Part::Stroke {
                points: pts("stroke", s)?,
                width: part.get::<Option<f32>>("width")?.unwrap_or(STROKE),
                curve: part.get::<Option<bool>>("curve")?.unwrap_or(false),
            });
        } else if let Some(f) = part.get::<Option<mlua::Table>>("fill")? {
            shape.push(Part::Fill {
                points: pts("fill", f)?,
            });
        } else if let Some(r) = part.get::<Option<f32>>("dot")? {
            shape.push(Part::Dot { r });
        } else if let Some(g) = part.get::<Option<String>>("glyph")? {
            shape.push(Part::Glyph {
                text: g,
                scale: part.get::<Option<f32>>("scale")?.unwrap_or(1.0),
            });
        } else {
            return Err(bad(format!(
                "icon {name}: a part is stroke =, fill =, dot = or glyph ="
            )));
        }
    }
    Ok(shape)
}

/// The node `kawoosh.icon(name, opts)` returns: the box and what
/// [`resolve`] puts in it, as kui-lua's tables.
fn icon_node(
    lua: &mlua::Lua,
    icons: &Icons,
    name: &str,
    opts: Option<mlua::Table>,
) -> mlua::Result<mlua::Table> {
    let mut size = 13.0;
    let mut cell = false;
    let mut color = icons.fg.to_hex() as i64;
    let node = lua.create_table()?;
    if let Some(o) = &opts {
        for pair in o.pairs::<mlua::Value, mlua::Value>() {
            let (k, v) = pair?;
            match k.as_string().map(|s| s.to_string_lossy()).as_deref() {
                Some("size") => size = lua_f32(&v).unwrap_or(size),
                Some("cell") => cell = v.as_boolean().unwrap_or(false),
                Some("color") => {
                    if let Some(c) = v.as_i64() {
                        color = c;
                    }
                }
                _ => node.set(k, v)?,
            }
        }
    }
    // A cell of the editor's face at that text size, beside the text
    // (completion.md Decision 9), where it is not the text's size.
    let size = if cell {
        icons.cell_at(size)
    } else {
        size.round()
    };
    node.set("type", "row")?;
    node.set("width", size)?;
    node.set("height", size)?;
    node.set("main_align", "center")?;
    node.set("cross_align", "center")?;
    let vec = |p: &Vec2| lua.create_sequence_from([p.x, p.y]);
    for (i, p) in icons.resolve(name, size).into_iter().enumerate() {
        let t = lua.create_table()?;
        match p {
            Prim::Line {
                points,
                width,
                curve,
            } => {
                t.set("type", "line")?;
                let ps = lua.create_table()?;
                for (j, p) in points.iter().enumerate() {
                    ps.set(j + 1, vec(p)?)?;
                }
                t.set("points", ps)?;
                t.set("width", width)?;
                t.set("color", color)?;
                if curve {
                    t.set("curve", true)?;
                }
            }
            Prim::Poly { points } => {
                t.set("type", "polygon")?;
                let ps = lua.create_table()?;
                for (j, p) in points.iter().enumerate() {
                    ps.set(j + 1, vec(p)?)?;
                }
                t.set("points", ps)?;
                t.set("bg", color)?;
            }
            Prim::Dot { d } => {
                t.set("type", "row")?;
                t.set("width", d)?;
                t.set("height", d)?;
                t.set("radius", d / 2.0)?;
                t.set("bg", color)?;
            }
            Prim::Glyph { text, size } => {
                t.set("type", "text")?;
                t.set("value", text)?;
                t.set("size", size)?;
                t.set("line_height", size)?;
                t.set("family", icons.family.as_str())?;
                t.set("color", color)?;
                t.set("wrap", "none")?;
            }
        }
        node.set(i + 1, t)?;
    }
    Ok(node)
}

fn lua_f32(v: &mlua::Value) -> Option<f32> {
    match v {
        mlua::Value::Integer(i) => Some(*i as f32),
        mlua::Value::Number(n) => Some(*n as f32),
        _ => None,
    }
}

/// The Lua half: `kawoosh.icon(name, opts)`, the `kawoosh.icons` table
/// a shape is read from and written to, `kawoosh.icon_names()`, and
/// what boot.lua's `ctx.keys` / `ctx.legend` draw from
/// (`kawoosh._key_caps`, `kawoosh._cap`).
pub(crate) fn lua_door(lua: &mlua::Lua, icons: Shared) -> mlua::Result<()> {
    let k: mlua::Table = lua.globals().get("kawoosh")?;
    // `kawoosh.icon(name: string, opts?: kawoosh.IconOpts): kui.Node`:
    // the icon drawn with kui's vectors in a box of its own, `size` px a
    // side; a name the set lacks draws the `missing` icon. Any other key
    // of `opts` is the box's own, a kui prop.
    //
    // @class kawoosh.IconOpts: kui.Props
    // @field size? number the box's side, logical px; 13 when left out
    // @field cell? boolean a cell of the editor's face at that text size, beside the text, in place of the size itself
    // @field color? integer `0xRRGGBBAA`, the foreground's when left out
    let at = icons.clone();
    k.set(
        "icon",
        lua.create_function(move |lua, (name, opts): (String, Option<mlua::Table>)| {
            icon_node(lua, &at.borrow(), &name, opts)
        })?,
    )?;
    // `kawoosh.kind_icon(kind?: string): string`: the icon's name for a
    // kind as a source or a server names it — `enum member`, `Function`
    // — or `symbol` for one the set lacks.
    k.set(
        "kind_icon",
        lua.create_function(|_, kind: Option<String>| {
            Ok(kind_icon(kind.as_deref().unwrap_or("")))
        })?,
    )?;
    // `kawoosh.icon_names(): string[]`: the set's names — the shipped in
    // their order, the kinds' among them — then the user's own.
    let at = icons.clone();
    k.set(
        "icon_names",
        lua.create_function(move |lua, ()| lua.create_sequence_from(at.borrow().names()))?,
    )?;
    // `kawoosh.icons.NAME` reads a shape, `= { … }` replaces it, `= nil`
    // puts the shipped one back.
    //
    // @class kawoosh.icons
    // @field [string] kawoosh.icons.Part[]? the shape by the icon's name
    //
    // @class kawoosh.icons.Part
    // @field stroke? number[][] a round-capped line through the points, `{ x, y }` each in a box of side 1, `y` down
    // @field width? number a stroke's width, a share of the side (1 px at least); 0.1 when left out
    // @field curve? boolean a stroke a smooth curve through its points
    // @field fill? number[][] a filled outline, up to eight points
    // @field dot? number a disc of that radius, centred
    // @field glyph? string a character centred in the box: a font's picture
    // @field scale? number a glyph's size, a share of the side; 1 when left out
    let proxy = lua.create_table()?;
    let meta = lua.create_table()?;
    let at = icons.clone();
    meta.set(
        "__index",
        lua.create_function(move |lua, (_, name): (mlua::Value, String)| {
            let set = at.borrow();
            if !set.has(&name) {
                return Ok(mlua::Value::Nil);
            }
            Ok(mlua::Value::Table(shape_table(lua, &set.shape(&name))?))
        })?,
    )?;
    let at = icons;
    meta.set(
        "__newindex",
        lua.create_function(
            move |_, (_, name, shape): (mlua::Value, String, Option<mlua::Table>)| {
                let shape = match shape {
                    Some(t) => Some(shape_of(&name, &t)?),
                    None => None,
                };
                at.borrow_mut().define(&name, shape);
                Ok(())
            },
        )?,
    )?;
    proxy.set_metatable(Some(meta))?;
    k.set("icons", proxy)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every shipped shape's ink is about the middle of its box: what
    /// a glyph's was not.
    #[test]
    fn every_icon_is_centred_in_its_box() {
        for name in NAMES {
            let shape = default_shape(name).unwrap();
            let (mut lo, mut hi) = ([1.0f32, 1.0], [0.0f32, 0.0]);
            let mut take = |x: f32, y: f32| {
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x), hi[1].max(y)];
            };
            for p in &shape {
                match p {
                    Part::Stroke { points, .. } | Part::Fill { points } => {
                        points.iter().for_each(|p| take(p[0], p[1]))
                    }
                    Part::Dot { r } => {
                        take(0.5 - r, 0.5 - r);
                        take(0.5 + r, 0.5 + r);
                    }
                    Part::Glyph { .. } => take(0.5, 0.5),
                }
            }
            let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
            // A triangle's middle is its outline's; at 13 px, 0.04 is
            // half a pixel.
            assert!(
                (c[0] - 0.5).abs() <= 0.04 && (c[1] - 0.5).abs() <= 0.04,
                "{name}: ink centred at {c:?}"
            );
            assert!(
                lo[0] >= 0.0 && lo[1] >= 0.0 && hi[0] <= 1.0 && hi[1] <= 1.0,
                "{name} stays in its box"
            );
        }
    }

    #[test]
    fn a_notation_reads_as_caps_modifiers_first() {
        use CapPart::{Icon, Text};
        let t = |s: &str| Text(s.into());
        let caps = |n: &str| caps_on(n, Host::Mac);
        assert_eq!(
            caps("<C-w>j"),
            vec![vec![Icon("ctrl"), t("w")], vec![t("j")]]
        );
        assert_eq!(caps("J"), vec![vec![t("J")]], "a capital alone is its key");
        assert_eq!(
            caps("<C-S-j>"),
            vec![vec![Icon("ctrl"), Icon("shift"), t("j")]],
            "a chord's capital is its shift"
        );
        assert_eq!(caps("<C-H>"), caps("<C-S-h>"));
        assert_eq!(caps("<A-/>"), vec![vec![Icon("alt"), t("/")]]);
        assert_eq!(caps("<D-s>"), vec![vec![Icon("cmd"), t("s")]]);
        assert_eq!(caps("<CR>"), vec![vec![Icon("return")]]);
        assert_eq!(caps("<S-Tab>"), vec![vec![Icon("shift"), Icon("tab")]]);
        assert_eq!(caps("<S-End>"), vec![vec![Icon("shift"), t("end")]]);
        assert_eq!(caps("<leader>f"), vec![vec![t("spc")], vec![t("f")]]);
        assert_eq!(caps("<Esc>"), vec![vec![t("esc")]]);
        assert_eq!(caps("<D-->"), vec![vec![Icon("cmd"), t("-")]]);
        assert_eq!(caps("g-"), vec![vec![t("g")], vec![t("-")]]);
    }

    /// A PC's keyboard has no ⌃ ⌥ ⌘: its modifiers are the words on its
    /// keys, the system's first, and ⌘'s key is Win or Super.
    #[test]
    fn a_pc_spells_a_chords_modifiers_as_words() {
        use CapPart::{Icon, Text};
        let t = |s: &str| Text(s.into());
        let win = |n: &str| caps_on(n, Host::Windows);
        assert_eq!(win("<C-w>j"), vec![vec![t("ctrl+w")], vec![t("j")]]);
        assert_eq!(win("<C-S-j>"), vec![vec![t("ctrl+shift+j")]]);
        assert_eq!(win("<C-H>"), win("<C-S-h>"));
        assert_eq!(win("<A-/>"), vec![vec![t("alt+/")]]);
        assert_eq!(win("<A-S-h>"), vec![vec![t("alt+shift+h")]]);
        assert_eq!(win("<D-s>"), vec![vec![t("win+s")]]);
        assert_eq!(win("<D-S-f>"), vec![vec![t("win+shift+f")]]);
        assert_eq!(win("<D-->"), vec![vec![t("win+-")]]);
        assert_eq!(win("<S-Tab>"), vec![vec![t("shift+"), Icon("tab")]]);
        assert_eq!(win("<S-End>"), vec![vec![t("shift+end")]]);
        assert_eq!(caps_on("<D-s>", Host::Linux), vec![vec![t("super+s")]]);
        // What has no modifier reads the same everywhere.
        for n in ["J", "<CR>", "<leader>f", "<Esc>", "g-"] {
            assert_eq!(win(n), caps_on(n, Host::Mac), "{n}");
        }
        assert_eq!(caps("<C-w>"), caps_on("<C-w>", Host::HERE));
    }

    #[test]
    fn a_user_shape_replaces_the_shipped_one_until_cleared() {
        let mut set = Icons::default();
        let mine = vec![Part::Dot { r: 0.4 }];
        set.define("close", Some(mine.clone()));
        assert_eq!(set.shape("close"), mine);
        set.define("close", None);
        assert_eq!(set.shape("close"), default_shape("close").unwrap());
        assert_eq!(set.shape("no such"), default_shape("missing").unwrap());
        set.define("star", Some(mine.clone()));
        assert!(set.names().contains(&"star".to_string()));
    }
}
