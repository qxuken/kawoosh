//! The status line under the panes as modules (roadmap step 70,
//! docs/design/statusline.md): kawoosh's own — the mode, a recording,
//! the path, the keys typed, the strip's marks, the selections, the
//! position, the percent — and the Lua ones `kawoosh.status` put at
//! `place = "statusline"`, placed by one list, `statusline.layout`,
//! left to right: `gap` a spring taking an even share of the room left,
//! `...` the Lua ones the list does not name. The path is relative to the working directory by default, and cut
//! from the left, a directory at a time, until it fits the room the
//! other modules leave it.

use std::path::Path;

use kawoosh_editor::{Mode, Setting, motions};
use kui_native::{Align, Color, CursorShape, NodeSpec, Span, Ui, Value};

use crate::app::Kawoosh;
use crate::chrome::{Block, cut_component};
use crate::icons::TransferIcon;
use crate::installers::Transfer;
use crate::layout::Content;
use crate::msg::Msg;
use crate::rows;

/// The layout when the setting says nothing, or not a list.
pub const LAYOUT: &[&str] = &[
    "mode",
    "recording",
    "path",
    "keys",
    GAP,
    REST,
    "grammar_install",
    "lsp_install",
    "format_install",
    "selections",
    "position",
    "percent",
    "strip",
];

/// Where the Lua modules the layout does not name are drawn, and the
/// plugins' contributions after them.
const REST: &str = "...";
/// The contribution slot the line declares there, and the row it is in.
const SLOT: &str = "kawoosh.statusline";
const SLOT_ROW: &str = "statusline slot";
/// A spring: the room the modules leave, shared evenly by the springs.
const GAP: &str = "gap";

/// Between two things on the line, px — a spring too, so the sides of
/// one stand twice that apart at the least.
const SPACING: f32 = 8.0;
/// The strip's padding at either end, px.
const PAD: f32 = 8.0;
/// Keep the first letter off the edge of the shared hover background.
const OFFER_INSET: f32 = 4.0;

/// What a module draws: its parts in their colours and what a click on
/// it runs. `path` marks the one fitted to the room left; `apart`
/// draws the parts as words that far apart rather than as one text;
/// `slot` marks where the plugins' contributions to `kawoosh.statusline`
/// stand (`...`, docs/design/plugin-extensions.md Decision 3), no parts
/// of its own.
struct Module {
    parts: Vec<(String, Color)>,
    run: Option<String>,
    action_label: Option<String>,
    transfer: Option<TransferIcon>,
    dismiss: Option<String>,
    path: bool,
    apart: Option<f32>,
    slot: bool,
}

impl Module {
    fn of(parts: Vec<(String, Color)>) -> Module {
        Module {
            parts,
            run: None,
            action_label: None,
            transfer: None,
            dismiss: None,
            path: false,
            apart: None,
            slot: false,
        }
    }

    fn text(t: impl Into<String>, c: Color) -> Module {
        Module::of(vec![(t.into(), c)])
    }

    fn transfer(transfer: Transfer, color: Color) -> Module {
        let mut m = Module::text(transfer.label, color);
        m.transfer = transfer.icon;
        m.run = Some(transfer.command);
        m.action_label = Some(transfer.help);
        m.dismiss = transfer.dismiss;
        m
    }

    fn is_empty(&self) -> bool {
        self.parts.iter().all(|(t, _)| t.is_empty())
    }

    fn joined(&self) -> String {
        self.parts.iter().map(|(t, _)| t.as_str()).collect()
    }
}

/// `path` fitted as far as `fits` allows, split as the part to dim and
/// the name: whole if it fits; else its directories cut as fish cuts
/// them ([`cut_component`]) one at a time from the left, so the ones
/// nearest the name go last; else the cut ones dropped from the left
/// behind `…`; else the name alone. `prefix` — a host's `box:` — leads
/// every answer but the last. A drive (`C:`) is kept whole, as the
/// title bar keeps it.
pub fn fit_path(prefix: &str, path: &str, mut fits: impl FnMut(&str) -> bool) -> (String, String) {
    use std::path::is_separator;
    let Some(at) = path.rfind(is_separator) else {
        return (prefix.to_string(), path.to_string());
    };
    let (head, name) = (&path[..=at], &path[at + 1..]);
    // Each directory with the separator written after it.
    let dirs: Vec<(&str, &str)> = head
        .split_inclusive(is_separator)
        .map(|p| {
            let sep = p.len() - p.chars().next_back().map_or(0, char::len_utf8);
            (&p[..sep], &p[sep..])
        })
        .collect();
    let cut = |i: usize, d: &str| {
        if i == 0 && d.len() > 1 && d.ends_with(':') {
            d.to_string()
        } else {
            cut_component(d)
        }
    };
    let n = dirs.len();
    let mut try_head = |h: String| {
        let whole = format!("{h}{name}");
        fits(&whole).then_some(h)
    };
    for k in 0..=n {
        let mut h = prefix.to_string();
        for (i, (d, sep)) in dirs.iter().enumerate() {
            h.push_str(&if i < k { cut(i, d) } else { d.to_string() });
            h.push_str(sep);
        }
        if k > 0 && dirs[k - 1].0 == cut(k - 1, dirs[k - 1].0) {
            continue; // Cut to what it was: the same as the one before.
        }
        if let Some(h) = try_head(h) {
            return (h, name.to_string());
        }
    }
    for j in 1..=n {
        let mut h = format!("{prefix}…{}", dirs[j - 1].1);
        for (i, (d, sep)) in dirs.iter().enumerate().skip(j) {
            h.push_str(&cut(i, d));
            h.push_str(sep);
        }
        if let Some(h) = try_head(h) {
            return (h, name.to_string());
        }
    }
    (String::new(), name.to_string())
}

impl Kawoosh {
    /// The names `statusline.layout` lists, or its default.
    fn statusline_layout(&self) -> Vec<String> {
        match self.ed.settings.get("statusline.layout") {
            Some(Setting::List(l)) => l
                .iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect(),
            _ => LAYOUT.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// How many times the line's path was fitted — its modules
    /// measured — since the start: a frame that changed nothing on the
    /// line measures nothing.
    pub fn status_fits(&self) -> u64 {
        self.status_fitted.borrow().fits
    }

    /// The line: the layout's modules left to right, its springs
    /// sharing what they leave, the path fitted to what the others
    /// leave of the window's width.
    pub(crate) fn status(&self, ui: &mut Ui<'_>, selection_hint: bool) {
        let pal = self.pal;
        let style = rows::mono(self.chrome.face, &pal);
        let layout = self.statusline_layout();
        let mut laps = crate::perf::Laps::begin(ui.core(), "status: lua");
        // A Lua module the layout names is its own there, even while it
        // shows nothing: `position` taken by Lua is not `line:col`.
        let (lua, lua_names): (Vec<(String, Block)>, Vec<String>) =
            self.status_segments_named(ui, "statusline");
        laps.to(ui.core(), "status: modules");
        let lua_module = |b: &Block| {
            let mut m = Module::of(b.parts.clone());
            m.run = b.run.clone();
            Some(m)
        };
        // A named tool can be placed on its own. Its siblings stay with
        // the policy's slot, or with the other unplaced extensions.
        let mut transfers = std::collections::BTreeMap::new();
        for (family, target, transfer) in self.extension_transfers() {
            let slot = [target, family]
                .into_iter()
                .find(|name| layout.iter().any(|n| n == name))
                .unwrap_or(REST);
            let m = Module::transfer(transfer, pal.dim);
            transfers.entry(slot).or_insert_with(Vec::new).push(Some(m));
        }
        // `None` a spring.
        let mut items: Vec<Option<Module>> = Vec::new();
        for n in &layout {
            if n == GAP {
                items.push(None);
            } else if n == REST {
                let rest = lua.iter().filter(|(name, _)| !layout.contains(name));
                items.extend(rest.map(|(_, b)| lua_module(b)));
                if let Some(group) = transfers.remove(REST) {
                    items.extend(group);
                }
                if self.scripting.contributed.contains(SLOT) {
                    let mut m = Module::of(Vec::new());
                    m.slot = true;
                    items.push(Some(m));
                }
            } else if let Some(group) = transfers.remove(n.as_str()) {
                items.extend(group);
            } else if lua_names.contains(n) {
                let found = lua.iter().find(|(name, _)| name == n);
                items.extend(found.map(|(_, b)| lua_module(b)));
            } else if let Some(m) = self.module(n, ui.viewport().w, selection_hint) {
                items.push(Some(m));
            }
        }
        items.retain(|m| m.as_ref().is_none_or(|m| m.slot || !m.is_empty()));
        laps.to(ui.core(), "status: fit");
        // The path's room: the width less the padding, every other
        // module and the spacing between them all. Fitted for the
        // modules' texts, the width and the face as they stood last
        // frame, the fitting stands — nothing measured.
        if items.iter().flatten().any(|m| m.path) {
            // The contributions' room as the last frame laid them out: a
            // component's width is known once it is.
            let slot_w = ui
                .layout_of(ui.child_key("statusline").str(SLOT_ROW))
                .map_or(0.0, |r| r.w);
            let key = FitKey {
                width: ui.viewport().w - slot_w,
                face: self.chrome.face,
                texts: texts_hash(&items),
            };
            let mut fitted = self.status_fitted.borrow_mut();
            let icons = self.icons.borrow();
            if fitted.key != Some(key) {
                let mut used = 2.0 * PAD + SPACING * items.len().saturating_sub(1) as f32;
                for m in items.iter().flatten().filter(|m| !m.path) {
                    used += crate::icons::text_width(ui, &icons, &m.joined(), &style);
                    if m.transfer.is_some() {
                        used += style.size + TransferIcon::GAP;
                    }
                    if m.dismiss.is_some() || m.transfer.is_some() {
                        used += OFFER_INSET;
                    }
                    if m.dismiss.is_some() {
                        used += dismiss_width(style.size);
                    }
                    used += m.apart.unwrap_or(0.0) * m.parts.len().saturating_sub(1) as f32;
                }
                let room = key.width - used;
                fitted.paths = items
                    .iter()
                    .flatten()
                    .filter(|m| m.path)
                    .map(|m| fit_path_module(ui, m, room, style))
                    .collect();
                fitted.key = Some(key);
                fitted.fits += 1;
            }
            let paths = items.iter_mut().flatten().filter(|m| m.path);
            for (m, fit) in paths.zip(&fitted.paths) {
                if let Some((head, name)) = fit {
                    m.parts[0] = (head.clone(), pal.dim);
                    m.parts[1] = (name.clone(), pal.fg);
                }
            }
        }
        laps.to(ui.core(), "status: draw");
        ui.with_keyed(
            "statusline",
            NodeSpec::row()
                .grow_width()
                .height(self.chrome.strip_h)
                .bg(pal.strip)
                .pad_xy(PAD, 0.0)
                .gap(SPACING)
                .cross_align(Align::Center)
                // Its clicks — a module's command, a plugin's
                // contribution — leave the keyboard with the pane, as
                // the title bar's do.
                .keep_focus()
                .label("statusline"),
            |ui| {
                // A module squeezed past what fitting did — the name
                // alone too wide, a branch beside it — ends in `…`
                // rather than mid-letter.
                let style = style.ellipsis();
                for (i, item) in items.iter().enumerate() {
                    match item {
                        Some(m) if m.slot => {
                            let focused = self.layout.focused();
                            self.contributed(
                                ui,
                                SLOT_ROW,
                                SLOT,
                                vec![("pane", Value::Int(focused as i64))],
                                SPACING,
                            );
                        }
                        Some(m) => draw_module(ui, i, m, style, &pal, &self.icons.borrow()),
                        None => {
                            ui.leaf_keyed(&format!("g{i}"), NodeSpec::row().grow_width());
                        }
                    }
                }
            },
        );
        laps.end(ui.core());
    }

    /// kawoosh's own module `name`, `None` for a name it has not.
    fn module(&self, name: &str, width: f32, selection_hint: bool) -> Option<Module> {
        let pal = self.pal;
        let view = self.focused_view();
        let none = || Some(Module::of(Vec::new()));
        match name {
            "mode" => Some(self.mode_module()),
            "recording" => Some(
                self.ed
                    .recording()
                    .map(|c| {
                        Module::text(
                            if self.ed.repeat.discarding() {
                                if view.is_some_and(|v| {
                                    self.sequence_available(v)
                                        && self.ed.mode(v) == kawoosh_editor::Mode::Normal
                                        && !self.ed.awaiting_char()
                                        && self.normal_key_runs(v, "q", "macro record")
                                }) {
                                    "Private · q to stop".into()
                                } else {
                                    "Private · discarding".into()
                                }
                            } else {
                                format!("REC @{c}")
                            },
                            pal.insert,
                        )
                    })
                    .unwrap_or_else(|| Module::of(Vec::new())),
            ),
            "path" => {
                let Some(view) = view else { return none() };
                Some(self.path_module(view))
            }
            "keys" => {
                if view.is_none() {
                    return none();
                }
                let pending: String = self.ed.pending.join("");
                let op = self
                    .ed
                    .pending_op
                    .map(|(o, _)| o.chars().next().unwrap_or(' ').to_string())
                    .unwrap_or_default();
                let count = self.ed.count.map(|c| c.to_string()).unwrap_or_default();
                let reg = self
                    .ed
                    .pending_register
                    .map(|r| {
                        let before = self.ed.register_count.map(|c| c.to_string());
                        format!("{}\"{r}", before.unwrap_or_default())
                    })
                    .unwrap_or_default();
                Some(Module::text(format!("{reg}{count}{op}{pending}"), pal.dim))
            }
            "grammar_install" => {
                if let Some(active) =
                    self.running_grammar(view.map(|v| self.ed.buffer_of(v).language.as_ref()))
                {
                    return Some(Module::transfer(active, pal.dim));
                }
                let b = self.ed.buffer_of(view?);
                let transfer = self.grammar_transfer(&b.language)?;
                if b.ensure_loaded().is_err() || crate::help::is_page(b.path.as_deref()?) {
                    return None;
                }
                Some(Module::transfer(transfer, pal.dim))
            }
            "lsp_install" => Some(Module::transfer(self.server_transfer()?, pal.dim)),
            "format_install" => Some(Module::transfer(self.formatter_transfer()?, pal.dim)),
            "strip" => Some(Module::text(self.strip_marks(), pal.dim)),
            "selections" => {
                let Some(view) = view else { return none() };
                let n = self.ed.views[view].sels.len();
                if let Some(s) = self.sequencer.as_ref().filter(|s| s.in_progress()) {
                    return s.status().map(|label| Module::text(label, pal.dim));
                }
                if self.ed.mode(view) == Mode::Insert {
                    let sites = self.ed.typing_sites(view).len();
                    if sites != n {
                        return Some(Module::text(format!("{sites} insertion sites"), pal.dim));
                    }
                }
                // When the command row holds the action, this module
                // reports only the selection count.
                if selection_hint {
                    return (n > 1).then(|| Module::text(format!("{n} selected"), pal.dim));
                }
                let label = match self.sequence_restore_count() {
                    Some(_) if self.key_hints() && width < self.chrome.small * 35. => {
                        format!("{n} · Restore")
                    }
                    Some(1) => format!("{n} selected · Restore range"),
                    Some(_) => format!("{n} selected · Restore"),
                    None if n > 1 => format!("{n} sels"),
                    None if self.ed.mode(view) == Mode::Visual && self.sequence_available(view) => {
                        "Select…".into()
                    }
                    None => return none(),
                };
                let mut m = Module::text(label, pal.dim);
                if self.sequence_available(view) {
                    m.run = Some("select sequence".into());
                    let action = self.builder_action(view);
                    m.action_label = Some(format!("{n} selected · {action}"));
                }
                Some(m)
            }
            "position" => {
                let Some(view) = view else { return none() };
                let v = &self.ed.views[view];
                let (ln, col) = motions::line_col(
                    self.ed.buffer_of(view),
                    self.sequencer
                        .as_ref()
                        .and_then(|s| s.preview_for(view))
                        .unwrap_or(&v.sels)
                        .primary()
                        .head,
                );
                Some(Module::text(format!("{}:{}", ln + 1, col + 1), pal.dim))
            }
            "percent" => {
                let Some(view) = view else { return none() };
                let v = &self.ed.views[view];
                let buf = self.ed.buffer_of(view);
                let (ln, _) = motions::line_col(
                    buf,
                    self.sequencer
                        .as_ref()
                        .and_then(|s| s.preview_for(view))
                        .unwrap_or(&v.sels)
                        .primary()
                        .head,
                );
                let pct = if buf.line_count() <= 1 {
                    100
                } else {
                    ln * 100 / (buf.line_count() - 1)
                };
                Some(Module::text(format!("{pct}%"), pal.dim))
            }
            _ => None,
        }
    }

    /// The mode the keyboard is in: the prompt's field while one is
    /// open, else the pane's; a pane without a buffer its kind, after
    /// its field's mode if it has one.
    fn mode_module(&self) -> Module {
        let pal = self.pal;
        // A header with the keys (`headers.rs`) is told as a Lua pane is.
        let header = self
            .header_field()
            .and_then(|_| self.pane_header(self.layout.focused()))
            .map(|h| h.view.clone());
        let Some(view) = self.focused_view().filter(|_| header.is_none()) else {
            let lua_name;
            let what = match self.layout.focused_content() {
                _ if header.is_some() => {
                    lua_name = header.unwrap_or_default().to_uppercase();
                    lua_name.as_str()
                }
                Some(Content::Undo) => "UNDO",
                Some(Content::Memory) => "MEMORY",
                Some(Content::Lua(n)) => {
                    lua_name = n.to_uppercase();
                    lua_name.as_str()
                }
                // A raw terminal says so: the keys are its program's
                // but the escape and ⌘ (terminal-keys.md Decision 2).
                // A `:!` whose line ended: its keys are normal mode's.
                Some(Content::Terminal(t)) if self.is_replay(t) => "REPLAY",
                Some(Content::Terminal(t)) if self.terms.done.contains_key(&t) => "DONE",
                Some(Content::Terminal(t)) if self.term_raw(t) => "RAW",
                _ => "TERM",
            };
            // A pane with a field, or the prompt over it: the field's
            // mode first, as a buffer pane shows its own: two words,
            // apart as two modules are.
            let mut parts = Vec::new();
            if let Some(kv) = self.keyed_view().map(|v| &self.ed.views[v]) {
                let (mode, color) = match kv.mode {
                    Mode::Insert => ("INS", pal.insert),
                    Mode::Visual if kv.visual_linewise => ("VIS LINE", pal.command),
                    Mode::Visual => ("VIS", pal.command),
                    _ => ("NOR", pal.accent),
                };
                parts.push((mode.to_string(), color));
            }
            parts.push((what.to_string(), pal.accent));
            let mut m = Module::of(parts);
            m.apart = Some(SPACING);
            return m;
        };
        let buf = self.ed.buffer_of(view);
        let on_toast = self.notes.focus.is_some();
        // The prompt's mode, or a diagram's label typed in place.
        let keyed = self
            .ed
            .prompt_view()
            .or_else(|| self.canvas_label_field())
            .unwrap_or(view);
        let kv = &self.ed.views[keyed];
        // A terminal's copy mode is a mode of its own to the eye
        // (roadmap step 31): `COPY` where normal mode would say so.
        let copy = keyed == view && buf.language.as_ref() == "scrollback";
        let mode = if on_toast {
            "TOAST"
        } else if keyed == view
            && self
                .sequencer
                .as_ref()
                .is_some_and(|s| s.preview_for(view).is_some())
        {
            "PREVIEW"
        } else if kv.mode == Mode::Visual && kv.visual_linewise {
            "VIS LINE"
        } else if copy && kv.mode == Mode::Normal {
            "COPY"
        } else {
            kv.mode.name()
        };
        let color = match kv.mode {
            _ if on_toast => pal.command,
            Mode::Insert => pal.insert,
            Mode::Visual => pal.command,
            _ => pal.accent,
        };
        Module::text(mode, color)
    }

    /// The buffer's file as `statusline.path` says, then `[+]` or how
    /// far it has come: parts `[prefix, path, tail…]` until fitted.
    fn path_module(&self, view: kawoosh_editor::ViewId) -> Module {
        let pal = self.pal;
        let buf = self.ed.buffer_of(view);
        let waiting_on = buf
            .path
            .as_deref()
            .and_then(kawoosh_systems::fs::domain_of)
            .map(|(d, _)| d)
            .filter(|d| buf.loading().is_some() && !kawoosh_doc::fs::is_registered(d));
        let tail = match buf.loading() {
            // A session's file on a host not connected yet.
            Some(_) if waiting_on.is_some() => {
                format!(" [{}: :domain connect]", waiting_on.unwrap_or_default())
            }
            // Still on its way from the io thread: how far.
            Some((done, total)) => format!(
                " [opening {}%]",
                (done * 100).checked_div(total).unwrap_or(100)
            ),
            None if buf.open_failed() => " [open failed]".into(),
            None if buf.modified => " [+]".into(),
            None => String::new(),
        };
        let how = self
            .ed
            .settings
            .str("statusline.path")
            .unwrap_or("relative");
        let (prefix, path) = match buf.path.as_deref() {
            Some(p) if how != "name" => self.shown_path(p, how == "relative"),
            _ => (String::new(), buf.name.clone()),
        };
        let mut m = Module::of(vec![(prefix, pal.dim), (path, pal.fg)]);
        if !tail.is_empty() {
            m.parts.push((tail, pal.fg));
        }
        // On a host whose connection ended by itself (domains.md R2).
        if let Some(d) = self.dropped_domain(buf.path.as_deref()) {
            m.parts.push((format!(" [{d}: disconnected]"), pal.danger));
        }
        m.path = true;
        m
    }

    /// `path` for the line, as a host's prefix (`box:`) and the rest:
    /// under the working directory and `relative`, relative to it;
    /// else whole, the home as `~`.
    fn shown_path(&self, path: &Path, relative: bool) -> (String, String) {
        if relative
            && let Ok(rel) = path.strip_prefix(&self.cwd)
            && !rel.as_os_str().is_empty()
        {
            return (String::new(), kawoosh_systems::fs::display(rel));
        }
        match kawoosh_systems::fs::domain_of(path) {
            Some((d, rest)) => (format!("{d}:"), kawoosh_systems::fs::display(rest)),
            None => (String::new(), kawoosh_systems::fs::abbreviate_home(path)),
        }
    }
}

/// The path module's head and name fitted to `room` px, what follows
/// them (`[+]`) kept in the reckoning; none for parts not `[prefix,
/// path, tail…]`.
fn fit_path_module(
    ui: &mut Ui<'_>,
    m: &Module,
    room: f32,
    style: kui_native::TextStyle,
) -> Option<(String, String)> {
    let [(prefix, _), (path, _), rest @ ..] = m.parts.as_slice() else {
        return None;
    };
    let tail: String = rest.iter().map(|(t, _)| t.as_str()).collect();
    Some(fit_path(prefix, path, |s| {
        ui.measure_text(&format!("{s}{tail}"), &style, None).width <= room
    }))
}

/// What the path was fitted for: the window's width, the face the line
/// is measured in, and every module's text where it stands
/// ([`texts_hash`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct FitKey {
    width: f32,
    face: crate::look::Face,
    texts: u64,
}

/// The path's fitting as last done (statusline.md Decision 4): its key,
/// each path module's head and name, and how many times it was done —
/// for a test to tell a frame that measured from one that did not.
#[derive(Default)]
pub(crate) struct Fitted {
    key: Option<FitKey>,
    paths: Vec<Option<(String, String)>>,
    pub(crate) fits: u64,
}

/// The line's texts as they bear on the fitting: each item a spring or
/// a module, its parts' texts, whether it is the path, how far apart
/// its parts are drawn. The colours do not bear on a width.
fn texts_hash(items: &[Option<Module>]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    items.len().hash(&mut h);
    for item in items {
        match item {
            None => 0u8.hash(&mut h),
            Some(m) => {
                1u8.hash(&mut h);
                m.path.hash(&mut h);
                m.transfer.is_some().hash(&mut h);
                m.dismiss.is_some().hash(&mut h);
                m.apart.map(f32::to_bits).hash(&mut h);
                m.parts.len().hash(&mut h);
                for (t, _) in &m.parts {
                    t.hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

fn dismiss_width(size: f32) -> f32 {
    (size + 3.).max(16.)
}

/// A module, the `i`th thing on the line: one part a text, more a rich
/// text, a module with a command a button for it.
fn draw_module(
    ui: &mut Ui<'_>,
    i: usize,
    m: &Module,
    style: kui_native::TextStyle,
    pal: &crate::palette::Pal,
    icons: &crate::icons::Icons,
) {
    let draw_text = |ui: &mut Ui<'_>, hot: bool| {
        let parts: Vec<&(String, Color)> = m.parts.iter().filter(|(t, _)| !t.is_empty()).collect();
        // An icon in it — the strip's marks, a segment's — is
        // `font.icons`'s, a cell wide (completion.md Decision 9).
        if m.apart.is_none() && crate::icons::has_icons(parts.iter().map(|(t, _)| t.as_str())) {
            let parts: Vec<(&str, Color)> = parts.iter().map(|(t, c)| (t.as_str(), *c)).collect();
            crate::icons::text_with_icons(ui, icons, &parts, style);
            return;
        }
        match (parts.as_slice(), m.apart) {
            ([(t, c)], _) => ui.text(t, style.color(if hot { pal.fg } else { *c })),
            (_, Some(gap)) => {
                ui.with(NodeSpec::row().gap(gap), |ui| {
                    for (t, c) in &parts {
                        ui.text(t, style.color(*c));
                    }
                });
            }
            _ => {
                let spans: Vec<Span<'_>> =
                    parts.iter().map(|(t, c)| Span::new(t).color(*c)).collect();
                ui.rich_text(&spans, style);
            }
        }
    };
    let draw = |ui: &mut Ui<'_>, hot: bool| {
        draw_text(ui, hot);
        if let Some(icon) = m.transfer {
            let color = match icon {
                TransferIcon::Download if hot => pal.fg,
                TransferIcon::Download => pal.dim,
                TransferIcon::Progress(_) => pal.accent,
            };
            icon.draw(ui, icons, style.size, color);
        }
    };
    let mut cell = NodeSpec::row().cross_align(Align::Center);
    if m.transfer.is_some() {
        cell = cell.gap(TransferIcon::GAP);
    }
    if let Some(run) = &m.run {
        cell = cell.grow_height();
        if m.dismiss.is_none() {
            cell = cell.hover_bg(pal.panel);
        }
        if m.transfer.is_some() || m.dismiss.is_some() {
            cell = cell.padding(kui_native::Edges {
                l: OFFER_INSET,
                ..Default::default()
            });
        }
        let help = m.action_label.as_deref().unwrap_or(run);
        cell = match m.transfer {
            Some(icon @ TransferIcon::Progress(_)) => icon.progress_spec(cell, help, run),
            _ => {
                let button = cell
                    .cursor(CursorShape::Pointer)
                    .on_click(Msg::Chrome { run: run.clone() })
                    .label(help);
                if m.action_label.is_some() {
                    button.tooltip(help)
                } else {
                    button
                }
            }
        };
        if let Some(key) = &m.dismiss {
            // Reserve the × so moving from the offer to the close
            // button never shifts the target under the pointer.
            let group = format!("suggestion {i}");
            let hovered = ui.is_group_hovered(NodeSpec::hover_group_id(&group));
            let row = NodeSpec::row()
                .grow_height()
                .hover_group(&group)
                .radius(5.)
                .hover_bg(pal.panel);
            ui.with_keyed(&group, row, |ui| {
                let hot = ui.is_hovered(ui.child_key(run));
                ui.with_keyed(
                    run,
                    cell.hover_group(&group).role(kui_native::Role::Button),
                    |ui| draw(ui, hot),
                );
                let close = NodeSpec::row()
                    .grow_height()
                    .width(dismiss_width(style.size))
                    .hover_group(&group);
                if hovered {
                    let label = format!("Hide {} suggestion", crate::suggestions::label(key));
                    crate::chrome::dismiss_button(
                        ui,
                        close,
                        icons,
                        pal,
                        style.size,
                        &label,
                        Msg::HideOffer { key: key.clone() },
                    );
                } else {
                    ui.leaf(close);
                }
            });
            return;
        }
        if m.action_label.is_some() {
            ui.with_keyed(run.as_str(), NodeSpec::row().grow_height(), |ui| {
                ui.with(cell, |ui| draw(ui, false));
            });
            return;
        }
    }
    ui.with_keyed(&format!("m{i}"), cell, |ui| draw(ui, false));
}

#[cfg(test)]
mod tests {
    use super::fit_path;

    #[test]
    fn statusline_grammar_ring_opens_a_live_log() {
        use kawoosh_systems::grammars::Step;
        let mut app = super::Kawoosh::new("main.zig", "");
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        app.ed.buffers[id].path = Some(app.cwd.join("main.zig"));
        app.ed.buffers[id].language = "zig".into();
        app.ed.settings.set(
            kawoosh_editor::Layer::User,
            "grammars.install",
            super::Setting::Str("never".into()),
        );
        app.grammars.installing.insert("zig".into());
        let mut d = crate::harness::Harness::new(900., 500.);
        app.on_grammar("zig".into(), Step::Fetching { done: 1, total: 4 });
        d.frame(&mut app);
        let r = d.rect("grammar logs").expect("clickable grammar ring");
        d.click(&mut app, r.x + r.w - 5., r.y + r.h / 2.);
        let view = app.focused_view().unwrap();
        let log = app.ed.buffer_of(view);
        assert!(log.read_only);
        assert_eq!(log.name, "*grammar logs*");
        assert!(log.text().contains("fetching 25%"));
        app.on_grammar("zig".into(), Step::Fetching { done: 3, total: 4 });
        app.on_grammar("zig".into(), Step::Verifying);
        d.frame(&mut app);
        let text = app.ed.buffer_of(view).text();
        assert!(!text.contains("25%"));
        assert!(
            text.contains("fetching 75%") && text.contains("verifying"),
            "{text}"
        );
        app.on_grammar("zig".into(), Step::Failed("bad archive".into()));
        d.frame(&mut app);
        assert!(app.ed.buffer_of(view).text().contains("bad archive"));
        assert!(
            app.notes
                .shown
                .iter()
                .any(|n| n.text.contains("bad archive"))
        );
        assert!(d.warnings().is_empty());
    }

    #[test]
    fn statusline_grammar_progress_does_not_refit_the_path() {
        use kawoosh_systems::grammars::Step;

        let mut app = super::Kawoosh::new("main.zig", "");
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        app.ed.buffers[id].path = Some(app.cwd.join("main.zig"));
        app.ed.buffers[id].language = "zig".into();
        let mut d = crate::harness::Harness::new(420., 400.);
        app.grammars.installing.insert("zig".into());
        let mut fits = None;
        for done in [0, 1, 3, 4] {
            app.on_grammar("zig".into(), Step::Fetching { done, total: 4 });
            d.frame(&mut app);
            let tree = d.core.access_tree();
            let ring = tree
                .nodes
                .iter()
                .find(|n| {
                    n.role == kui_native::Role::Progress
                        && n.name.as_deref()
                            == Some("Installing zig grammar · fetching · Open live log")
                })
                .unwrap();
            assert_eq!(ring.number, Some((done * 25) as f32));
            assert!(app.notes.progress.is_empty());
            assert!(d.rect("grammar install zig").is_none());
            assert_eq!(*fits.get_or_insert(app.status_fits()), app.status_fits());
        }
        assert!(d.warnings().is_empty());
    }

    /// Fitted to `w` characters.
    fn fit(prefix: &str, p: &str, w: usize) -> String {
        let (a, b) = fit_path(prefix, p, |s| s.chars().count() <= w);
        a + &b
    }

    #[test]
    fn a_path_is_cut_from_the_left_only_as_far_as_it_must() {
        let p = "src/routes/users/index.tsx";
        assert_eq!(fit("", p, 80), p);
        assert_eq!(fit("", p, 25), "s/routes/users/index.tsx");
        assert_eq!(fit("", p, 20), "s/r/users/index.tsx");
        assert_eq!(fit("", p, 15), "s/r/u/index.tsx");
        assert_eq!(fit("", p, 14), "…/u/index.tsx", "cut ones dropped");
        assert_eq!(fit("", p, 12), "…/index.tsx");
        assert_eq!(fit("", p, 3), "index.tsx", "the name at the least");
        assert_eq!(fit("", "index.tsx", 3), "index.tsx");
        assert_eq!(
            fit("", "~/projects/kawoosh/.claude/x.rs", 20),
            "~/p/k/.claude/x.rs",
            "a home kept, a dot kept with its letter"
        );
        assert_eq!(
            fit("", "~/projects/kawoosh/.claude/x.rs", 14),
            "~/p/k/.c/x.rs"
        );
        assert_eq!(fit("", "/usr/local/bin/x", 12), "/u/l/bin/x");
        assert_eq!(
            fit("box:", "/home/me/src/app.ts", 18),
            "box:/h/m/s/app.ts",
            "a host kept in front"
        );
        let (head, name) = fit_path("", p, |s| s.len() <= 20);
        assert_eq!((head.as_str(), name.as_str()), ("s/r/users/", "index.tsx"));
    }
}
