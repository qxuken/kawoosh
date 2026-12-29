//! The window's chrome (roadmap step 13): the title bar and the tab
//! strip, the two rows above the panes.
//!
//! **The title bar** is kawoosh's own (`kui_native::app(…).custom_titlebar()`),
//! drawn in kui's `titlebar_with` so the platform's controls keep their
//! place — the traffic lights inset on macOS, drawn buttons elsewhere —
//! and the whole row drags the window. It carries what the tab strip
//! used to end with: the focused tab's working directory on the left
//! (docs/design/workspaces.md), shortened the
//! way fish's prompt does (every component but the last to its first
//! letter) so a deep one fits, the full path on hover and a click
//! listing it; the language servers, the dock's tasks and a running
//! compile on the right.
//!
//! **The tab strip** gives every tab an even share of the width, down to
//! a floor; a label longer than its share is cut with an ellipsis. Past
//! the floor the row scrolls, and the active tab is revealed on the
//! frame it changes, the offset easing there as the strip's ribbon does
//! (kui F80). The tab under the pointer carries a close button, the
//! active one as any other, when there is another tab to go to. When the tabs are
//! in more than one directory each label leads with its own. A tab is
//! dragged along the row to another place (`Kawoosh::on_tab_drag`), and
//! tabs whose order changed — by that or by `]T` — glide to their places
//! ([`TabsGlide`]). It is drawn as `tabs.show` says: `auto` while there
//! is more than one tab, `always`, `never` — the panes then reaching up
//! to the title bar, the tabs gone to by their keys and the tabs picker.

use kui_native::{Align, CursorShape, Enter, NodeSpec, Role, Span, Ui, Value, widgets};

use crate::app::Kawoosh;
use crate::icons;
use crate::layout::Content;
use crate::msg::Msg;
use crate::rows;

/// The separate × beside a download or a staged update. It never
/// shares the primary click target.
pub(crate) fn dismiss_button(
    ui: &mut Ui<'_>,
    cell: NodeSpec,
    icons: &icons::Icons,
    pal: &crate::palette::Pal,
    size: f32,
    label: &str,
    msg: Msg,
) {
    let over = ui.is_hovered(ui.child_key("dismiss"));
    ui.with_keyed(
        "dismiss",
        cell.center()
            .radius(4.)
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .label(label)
            .tooltip(label)
            .on_click(msg),
        |ui| {
            icons::icon(
                ui,
                icons,
                "close",
                size,
                if over { pal.fg } else { pal.dim },
            )
        },
    );
}

/// The narrowest a tab gets before the strip scrolls rather than
/// squeezing it further.
pub const TAB_MIN_W: f32 = 140.0;
/// How long the strip takes to bring the active tab into view, and a
/// tab to glide to a new place in it.
const TABS_MS: f32 = 160.0;
/// How long past a reorder the tabs are told to glide: the glide and a
/// frame or two over, so its last frame is drawn while they still are.
const GLIDE_FOR: std::time::Duration = std::time::Duration::from_millis(TABS_MS as u64 + 100);

/// The tabs gliding to their places after their order changed: until
/// when, and how far from its new place each moved tab was (by
/// `Tab::id`).
///
/// A reorder is the one thing in the strip that glides, so the gliding
/// is declared for it alone and for as long as it lasts. kui's `slide`
/// eases a node's place in the *window*, whatever moved it: left on, a
/// wheel over a crowded row would drag the tabs behind it, and a tab
/// made or the window resized would send them drifting through each
/// other to widths they already have. So it is on from the reorder
/// until the glide has run, and a tab that was not gliding — kui has
/// no last place for one — is given where it was as the offset it
/// enters from.
pub(crate) struct TabsGlide {
    until: std::time::Instant,
    from: Vec<(u64, f32)>,
}

/// From one tab's left edge to the next's, in a row laid out as `g`
/// with `n` tabs: they are of one width with a hairline between, so the
/// row's content divides evenly.
pub(crate) fn tab_pitch(g: &kui_native::ScrollGeometry, n: usize) -> f32 {
    (g.content.w + 1.0) / n.max(1) as f32
}

impl Kawoosh {
    /// Where tab `t` is: the directory its terminal's shell last said
    /// it is in (OSC 7), when a terminal has its focus, else the tab's
    /// own, else the editor's. Asked every frame for every tab: a
    /// terminal's is its last read of half a second ago.
    pub(crate) fn tab_dir(&self, t: &crate::layout::Tab) -> std::path::PathBuf {
        if let Some(Content::Terminal(id)) = self.layout.content(t.focused)
            && let Some(dir) = self.terms.map.get(&id).and_then(|term| term.cwd_recent())
        {
            return dir;
        }
        t.cwd.clone().unwrap_or_else(|| self.cwd.clone())
    }

    /// Whether the tab strip is drawn (`tabs.show`): `auto` while there
    /// is more than one tab, `always`, `never`. Hidden, the tabs are
    /// gone to by their keys and picker (`<leader>wt`), and the strip's
    /// segments are the title bar's.
    pub(crate) fn tabs_shown(&self) -> bool {
        match self.ed.settings.str("tabs.show") {
            Some("always") => true,
            Some("never") => false,
            _ => self.layout.tabs.len() > 1,
        }
    }

    /// The tab strip's height as drawn: none while it is hidden.
    pub(crate) fn tabs_h(&self) -> f32 {
        if self.tabs_shown() {
            self.chrome.tab_h
        } else {
            0.0
        }
    }

    /// What each tab's label is made of, in the strip's order: the
    /// strip draws it, `kawoosh.tabs()` hands it to Lua (the tabs
    /// picker). A tab's directory, a terminal's where its shell says it
    /// is (OSC 7), is shown before the name as `tabs.directory` says:
    /// `auto` while the tabs are in more than one, so the strip says
    /// which project each is (docs/design/workspaces.md Decision 6),
    /// `always`, `never`.
    pub(crate) fn tab_facts(&self) -> Vec<TabFacts> {
        let dirs: Vec<std::path::PathBuf> =
            self.layout.tabs.iter().map(|t| self.tab_dir(t)).collect();
        let show_dir = match self.ed.settings.str("tabs.directory") {
            Some("always") => true,
            Some("never") => false,
            _ => dirs.iter().collect::<std::collections::HashSet<_>>().len() > 1,
        };
        self.layout
            .tabs
            .iter()
            .zip(dirs)
            .enumerate()
            .map(|(i, (tab, cwd))| {
                let (kind, name, path) = match self.layout.content(tab.focused) {
                    // A host's file says which host (domains.md
                    // Decision 8): `box: x.rs`.
                    Some(Content::Editor(v)) => {
                        let b = self.ed.buffer_of(v);
                        let name = match b.path.as_deref().and_then(kawoosh_systems::fs::domain_of)
                        {
                            Some((d, _)) => format!("{d}: {}", b.name),
                            None => b.name.clone(),
                        };
                        let path = b.path.as_ref().map(|p| p.display().to_string());
                        ("editor", name, path)
                    }
                    Some(Content::Terminal(t)) => {
                        let title = self.term_label(t).unwrap_or_else(|| "term".into());
                        ("terminal", title, None)
                    }
                    Some(Content::Lua(n)) => ("lua", n, None),
                    Some(Content::Undo) => ("undo", "undo".into(), None),
                    Some(Content::Memory) => ("memory", "memory".into(), None),
                    None => ("", "?".into(), None),
                };
                let mut ps = Vec::new();
                tab.panes(&mut ps);
                let modified = ps
                    .iter()
                    .any(|p| matches!(self.view_of(*p), Some(v) if self.ed.buffer_of(v).modified));
                let dir = kawoosh_systems::fs::basename(&cwd).unwrap_or_default();
                let shown = if show_dir && !dir.is_empty() {
                    format!("{dir} · {name}")
                } else {
                    name.clone()
                };
                TabFacts {
                    plain: format!("{}: {shown}", i + 1),
                    kind,
                    name,
                    path,
                    dir,
                    cwd,
                    modified,
                    panes: ps.len(),
                }
            })
            .collect()
    }

    /// The title row: the platform's inset and controls around the cwd
    /// and the status blocks.
    pub(crate) fn title_bar(&mut self, ui: &mut Ui<'_>) {
        let pal = self.pal;
        let font = self.chrome.face;
        let tab_h = self.chrome.tab_h;
        let focused = ui.env().focused;
        // A host's directory keeps its domain whole: `box:` then the
        // host's path shortened (docs/design/domains.md Decision 8).
        let (head, last) = match kawoosh_systems::fs::domain_of(&self.cwd) {
            Some((d, rest)) => {
                let (h, l) = shorten_path(&rest.display().to_string());
                (format!("{d}:{h}"), l)
            }
            None => shorten_path(&kawoosh_systems::fs::abbreviate_home(&self.cwd)),
        };
        let full = kawoosh_systems::fs::abbreviate_home(&self.cwd);
        // Each block — its parts in their colours — with what a click on
        // it runs, if anything: the plugins' segments first
        // (`kawoosh.status`, status.md), then kawoosh's own.
        let mut blocks: Vec<Block> = self.status_blocks(ui, "title");
        // The strip's own, while it is hidden, after the title bar's;
        // and which tab this is when there are others, a click their
        // picker.
        if !self.tabs_shown() {
            blocks.extend(self.status_blocks(ui, "tabs"));
            let n = self.layout.tabs.len();
            if n > 1 {
                blocks.push(Block {
                    parts: vec![(format!("tab {} of {n}", self.layout.tab + 1), pal.dim)],
                    run: Some("picker tabs".into()),
                });
            }
        }
        if !self.lsp.status.is_empty() {
            let n: usize = self.lsp.status.iter().map(|s| s.2).sum();
            let servers = self.lsp.status.len();
            blocks.push(Block {
                parts: vec![(
                    format!(
                        "{servers} server{} · {n} docs",
                        if servers == 1 { "" } else { "s" }
                    ),
                    pal.dim,
                )],
                run: Some("lsp info".into()),
            });
        }
        // The dock's tasks, counted: bright while the dock is hidden,
        // where they run unseen; a click shows or hides it.
        let tasks = self.dock_tasks();
        if tasks > 0 {
            blocks.push(Block {
                parts: vec![(
                    format!("{tasks} docked"),
                    if self.layout.dock_open {
                        pal.dim
                    } else {
                        pal.fg
                    },
                )],
                run: Some("dock".into()),
            });
        }
        if self.compile.running() {
            blocks.push(Block {
                parts: vec![("compiling…".into(), pal.command)],
                run: None,
            });
        }
        ui.with(
            // Its clicks run a command or list the cwd: the keyboard
            // stays with the pane.
            NodeSpec::column()
                .grow_width()
                .bg(pal.strip)
                .keep_focus()
                .label("titlebar"),
            |ui| {
                widgets::titlebar_with(ui, |ui| {
                    let (dim, fg) = if focused {
                        (pal.dim, pal.fg)
                    } else {
                        (pal.dim, pal.dim)
                    };
                    ui.with_keyed(
                        "cwd",
                        NodeSpec::row()
                            .grow_height()
                            .pad_xy(8.0, 0.0)
                            .cross_align(Align::Center)
                            .hover_bg(pal.panel)
                            .cursor(CursorShape::Pointer)
                            .on_click(Msg::Cwd)
                            .label("cwd")
                            .tooltip(&full),
                        |ui| {
                            let spans = [Span::new(&head).color(dim), Span::new(&last).color(fg)];
                            ui.rich_text(&spans, rows::mono(font, &pal));
                        },
                    );
                    ui.leaf(NodeSpec::row().grow_width());
                    // The plugins' contributions, before the segments
                    // (docs/design/plugin-extensions.md Decision 3).
                    self.contributed(
                        ui,
                        "title slot",
                        "kawoosh.title",
                        vec![("focused", Value::Bool(focused))],
                        6.0,
                    );
                    draw_blocks(ui, &blocks, font, &pal, &self.icons.borrow(), tab_h);
                    self.update_button(ui);
                });
            },
        );
        ui.leaf(NodeSpec::column().grow_width().height(1.0).bg(pal.border));
    }

    /// The download and its progress occupy the same spot as Relaunch.
    /// Relaunch retains its own click handler to recheck the staged build.
    fn update_button(&self, ui: &mut Ui<'_>) {
        let pal = self.pal;
        let size = self.chrome.small;
        let height = (size + 10.0).max(22.0);
        let style = kui_native::TextStyle::new(size).color(pal.accent).nowrap();
        let cell = NodeSpec::row().height(height).center().radius(4.0);
        let transfer = self.update_transfer();
        let hint = if let Some(hint) = &self.update.relaunch {
            if self.dismissed_downloads.contains(&self.update.relaunch_key) {
                return;
            }
            hint
        } else if let Some(t) = &transfer {
            if let Some(icon @ icons::TransferIcon::Progress(_)) = t.icon {
                ui.with_keyed(
                    "update progress",
                    icon.progress_spec(
                        cell.pad_xy(8., 0.)
                            .gap(icons::TransferIcon::GAP)
                            .bg(pal.panel)
                            .hover_bg(pal.border),
                        &t.help,
                        &t.command,
                    ),
                    |ui| {
                        ui.text(&t.label, style);
                        icon.draw(ui, &self.icons.borrow(), size, pal.accent);
                    },
                );
                ui.leaf(NodeSpec::row().width(10.0));
                return;
            }
            &t.help
        } else {
            return;
        };
        let button = cell
            .hover_bg(pal.border)
            .cursor(CursorShape::Pointer)
            .role(Role::Button);
        ui.with_keyed("update", NodeSpec::row().radius(5.0).bg(pal.panel), |ui| {
            let action = button.pad_xy(8., 0.).tooltip(hint);
            let (label, key) =
                if let Some(t) = transfer.as_ref().filter(|_| self.update.relaunch.is_none()) {
                    ui.with_keyed(
                        "download update",
                        action
                            .gap(icons::TransferIcon::GAP)
                            .label(hint.as_str())
                            .on_click(Msg::Chrome {
                                run: t.command.clone(),
                            }),
                        |ui| {
                            ui.text(&t.label, style.color(pal.dim));
                            if let Some(icon) = t.icon {
                                icon.draw(ui, &self.icons.borrow(), size, pal.dim);
                            }
                        },
                    );
                    let Some(key) = t.dismiss.clone() else {
                        return;
                    };
                    ("Hide this release. Run :update later.", key)
                } else {
                    ui.text_in_keyed(
                        "relaunch",
                        action.label("Relaunch").on_click(Msg::RelaunchUpdate),
                        "Relaunch",
                        style,
                    );
                    (
                        "Hide this build. Run :relaunch later.",
                        self.update.relaunch_key.clone(),
                    )
                };
            dismiss_button(
                ui,
                icons::icon_box(height),
                &self.icons.borrow(),
                &pal,
                size,
                label,
                Msg::HideOffer { key },
            );
        });
        ui.leaf(NodeSpec::row().width(10.0));
    }

    /// The tabs, each an even share of the row down to [`TAB_MIN_W`],
    /// the row scrolling past that with the active one revealed.
    pub(crate) fn tab_strip(&mut self, ui: &mut Ui<'_>) {
        if !self.tabs_shown() {
            // Back, it reveals the active tab and has no places of its
            // own to glide the tabs from.
            self.tabs_key = None;
            self.tabs_seen = None;
            return;
        }
        let pal = self.pal;
        let icon_set = self.icons.clone();
        let icon_set = icon_set.borrow();
        let font = self.chrome.face;
        let theme = ui.theme();
        let n = self.layout.tabs.len();
        let active = self.layout.tab;
        let shape = (active, n);
        // Revealed on the frame the active tab or the count changed:
        // kui lays the reveal out in the same frame, beside the strip's
        // own reveal of its column (kui F82).
        let reveal = self.tabs_seen != Some(shape);
        self.tabs_seen = Some(shape);
        let hook = self
            .scripting
            .rt
            .clone()
            .filter(|rt| rt.has_tab_title_hook());
        let labels: Vec<(String, bool, bool, u64)> = self
            .tab_facts()
            .into_iter()
            .zip(&self.layout.tabs)
            .enumerate()
            .map(|(i, (f, tab))| {
                // A plugin's label over it (`kawoosh.tab_title`).
                let label = hook.as_ref().and_then(|rt| {
                    rt.tab_title_hook(&kawoosh_lua::TabTitle {
                        index: i + 1,
                        active: i == active,
                        title: &f.title(),
                        dir: &f.dir,
                        cwd: &f.cwd.display().to_string(),
                        kind: f.kind,
                        name: &f.name,
                        path: f.path.as_deref(),
                        modified: f.modified,
                        bell: tab.bell,
                        panes: f.panes,
                    })
                });
                let (label, dot) = match label {
                    Some(l) => (l, false),
                    None => (f.plain, f.modified),
                };
                (label, dot, tab.bell, tab.id)
            })
            .collect();
        let mut active_key = None;
        let mut tabs_key = None;
        // A tab held and moved follows the pointer (`on_tab_drag`).
        let dragging = self.tab_drag.is_some_and(|(_, moved)| moved);
        // The same tabs in another order than last drawn: each glides
        // from the place it had, which the row's last geometry gives.
        if !self
            .layout
            .tabs
            .iter()
            .map(|t| t.id)
            .eq(self.tabs_order.iter().copied())
        {
            let was = std::mem::replace(
                &mut self.tabs_order,
                self.layout.tabs.iter().map(|t| t.id).collect(),
            );
            let place = |id: &u64| was.iter().position(|w| w == id);
            let pitch = self
                .tabs_key
                .and_then(|k| ui.scroll_geometry(k))
                .map(|g| tab_pitch(&g, n));
            if was.len() == n
                && self.tabs_order.iter().all(|id| place(id).is_some())
                && let Some(pitch) = pitch
            {
                self.tabs_glide = Some(TabsGlide {
                    until: std::time::Instant::now() + GLIDE_FOR,
                    from: self
                        .tabs_order
                        .iter()
                        .enumerate()
                        .filter_map(|(now, id)| {
                            let was = place(id)?;
                            (was != now).then_some((*id, (was as f32 - now as f32) * pitch))
                        })
                        .collect(),
                });
            } else {
                // A tab made or closed: the widths changed with it, and
                // the tabs take their new places whole.
                self.tabs_glide = None;
            }
        }
        if self
            .tabs_glide
            .as_ref()
            .is_some_and(|g| g.until <= std::time::Instant::now())
        {
            self.tabs_glide = None;
        }
        let glide = self.tabs_glide.as_ref();
        // The plugins' segments at the strip's right end (status.md):
        // the tabs in a row beside them when there are any.
        let segs = self.status_blocks(ui, "tabs");
        let tab_h = self.chrome.tab_h;
        let mut tabs = |ui: &mut Ui<'_>| {
            tabs_key = Some(
                ui.with_keyed(
                    "tabs",
                    NodeSpec::row()
                        .grow_width()
                        .height(self.chrome.tab_h)
                        .bg(pal.strip)
                        .scroll_x()
                        // No bar: at the strip's height it would lie over the
                        // labels and take their clicks; the wheel and the
                        // reveal move it.
                        .scrollbar(kui_native::ScrollbarMode::Hidden)
                        .transition(TABS_MS)
                        .keep_focus()
                        .role(Role::TabList),
                    |ui| {
                        for (i, (label, dot, bell, id)) in labels.iter().enumerate() {
                            let is_active = i == active;
                            // The block, its item and its close button are one
                            // hover group: the pointer is on the item or the
                            // button, never on the block itself, and the button
                            // must stay while the pointer goes to it. Named by
                            // the tab's own number, as its key is: kui keeps
                            // the pressed node lit while a drag holds it, and
                            // named by its place the light stayed where the
                            // press was as the tab went along the row.
                            let group = format!("tab-hover{id}");
                            let hovered = ui.is_group_hovered(NodeSpec::hover_group_id(&group));
                            // A terminal in it rang unseen (`terminal.bell`): i3's
                            // urgent workspace, the edge and the label in the
                            // warning's colour until the tab is visited.
                            let (bg, fg, edge) = if is_active {
                                (theme.accent, theme.on_accent, theme.accent_hover)
                            } else if *bell {
                                (pal.strip, theme.warning, theme.warning)
                            } else {
                                (pal.strip, pal.dim, pal.border)
                            };
                            // The block holds the tab item and its close button
                            // side by side: a button inside the item would sit
                            // inside one roving Tab stop, where the ring never
                            // reaches it.
                            let mut block = NodeSpec::column()
                                .grow_width()
                                .min_width(TAB_MIN_W)
                                .grow_height()
                                .bg(bg)
                                .hoverable()
                                .hover_group(&group);
                            // The active tab is drawn over the rest (kui's
                            // F163), so moved either way it glides over the
                            // tabs it passes. In place order, moved left it
                            // went under the one gliding out of its way.
                            if is_active {
                                block = block.over_siblings();
                            }
                            // Under a drag the held tab alone answers the
                            // pointer: the others pass beneath it as they
                            // make room, and would light and show their
                            // close buttons on the way.
                            if !dragging || is_active {
                                block = block.hover_bg(if is_active {
                                    theme.accent_hover
                                } else {
                                    pal.panel
                                });
                            }
                            if let Some(g) = glide {
                                block = block.transition(TABS_MS).slide();
                                if let Some((_, dx)) = g.from.iter().find(|(t, _)| t == id) {
                                    block = block.enter(Enter::from(*dx, 0.0));
                                }
                            }
                            let key = ui.with_keyed(&format!("tab{id}"), block, |ui| {
                                // i3's coloured top edge on the block.
                                ui.leaf(NodeSpec::row().grow_width().height(2.0).bg(edge));
                                ui.with(
                                    NodeSpec::row().fill().gap(0.0).cross_align(Align::Center),
                                    |ui| {
                                        // A click goes to the tab, a
                                        // drag takes it along the row.
                                        let mut item = NodeSpec::row()
                                            .fill()
                                            .pad_xy(10.0, 0.0)
                                            .cross_align(Align::Center)
                                            .clip()
                                            .hover_group(&group)
                                            .on_click(Msg::Tab { index: i })
                                            .on_drag(Msg::TabDrag { index: i })
                                            .role(Role::Tab)
                                            .selected(is_active)
                                            .label(label.as_str());
                                        if dragging {
                                            item = item.cursor(CursorShape::Grabbing);
                                        }
                                        ui.with_keyed("item", item.gap(4.0), |ui| {
                                            ui.text(
                                                label,
                                                rows::mono(font, &pal).color(fg).ellipsis(),
                                            );
                                            if *dot {
                                                icons::icon(ui, &icon_set, "dot", font.size, fg);
                                            }
                                        });
                                        if n > 1 && hovered && !dragging {
                                            // Its own colour under the pointer
                                            // alone: a group's hover lights
                                            // every member.
                                            let on = ui.is_hovered(ui.child_key("close"));
                                            // A square shorter than the row,
                                            // centred in it, its × the `close`
                                            // icon about the middle: a glyph
                                            // sits on the font's math axis,
                                            // below it.
                                            let side = (font.line_height * 0.75).round();
                                            let mut close = icons::icon_box(side)
                                                .radius(3.0)
                                                .hover_group(&group);
                                            if on {
                                                close = close.bg(if is_active {
                                                    theme.accent_hover
                                                } else {
                                                    pal.border
                                                });
                                            }
                                            ui.with_keyed(
                                                "close",
                                                close
                                                    .on_click(Msg::TabClose { index: i })
                                                    .label("close tab"),
                                                |ui| {
                                                    icons::icon(
                                                        ui,
                                                        &icon_set,
                                                        "close",
                                                        font.size.round(),
                                                        fg,
                                                    );
                                                },
                                            );
                                            ui.leaf(NodeSpec::row().width(6.0));
                                        }
                                    },
                                );
                            });
                            if is_active {
                                active_key = Some(key);
                            }
                            // A hairline between blocks, as i3 draws.
                            if i + 1 < n {
                                let sep = ui.child_key("sep").index(i as u64);
                                ui.leaf_key(
                                    sep,
                                    NodeSpec::column().width(1.0).grow_height().bg(pal.border),
                                );
                            }
                        }
                    },
                ),
            );
        };
        // The plugins' contributions after the tabs (docs/design/
        // plugin-extensions.md Decision 3), with the segments.
        let contributed = self.scripting.contributed.contains("kawoosh.tabs");
        if segs.is_empty() && !contributed {
            tabs(ui);
        } else {
            ui.with(
                NodeSpec::row()
                    .grow_width()
                    .height(tab_h)
                    .bg(pal.strip)
                    .keep_focus(),
                |ui| {
                    tabs(ui);
                    ui.leaf(NodeSpec::column().width(1.0).grow_height().bg(pal.border));
                    self.contributed(
                        ui,
                        "tabs slot",
                        "kawoosh.tabs",
                        vec![("tabs", Value::Int(n as i64))],
                        6.0,
                    );
                    draw_blocks(ui, &segs, font, &pal, &self.icons.borrow(), tab_h);
                },
            );
        }
        self.tabs_key = tabs_key;
        if reveal && let Some(key) = active_key {
            ui.reveal(key);
        }
    }
}

/// What a tab's label is made of ([`Kawoosh::tab_facts`]).
pub(crate) struct TabFacts {
    /// `N: name`, the directory before the name as `tabs.directory`
    /// says.
    pub plain: String,
    /// What its focused pane is: `editor`, `terminal`, `lua`, `undo`,
    /// `memory`.
    pub kind: &'static str,
    /// That pane's buffer, terminal title or view name.
    pub name: String,
    /// Its file.
    pub path: Option<String>,
    /// The last part of `cwd`.
    pub dir: String,
    /// Where the tab is: its own directory, or a terminal's shell's.
    pub cwd: std::path::PathBuf,
    /// A buffer shown in it is modified.
    pub modified: bool,
    pub panes: usize,
}

impl TabFacts {
    /// The label kawoosh draws as text: [`Self::plain`], ` ●` when
    /// modified — what `kawoosh.tab_title`'s hook is handed.
    pub fn title(&self) -> String {
        if self.modified {
            format!("{} ●", self.plain)
        } else {
            self.plain.clone()
        }
    }
}

/// A block on the chrome's right: its parts in their colours, and the
/// command line a click on it runs.
pub(crate) struct Block {
    pub parts: Vec<(String, kui_native::Color)>,
    pub run: Option<String>,
}

/// Blocks side by side, a hairline between them, each running its
/// command on a click.
fn draw_blocks(
    ui: &mut Ui<'_>,
    blocks: &[Block],
    font: crate::look::Face,
    pal: &crate::palette::Pal,
    icon_set: &icons::Icons,
    tab_h: f32,
) {
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            let sep = ui.child_key("sep").index(i as u64);
            ui.leaf_key(
                sep,
                NodeSpec::column().size(1.0, tab_h - 10.0).bg(pal.border),
            );
        }
        let mut spec = NodeSpec::row()
            .grow_height()
            .pad_xy(10.0, 0.0)
            .cross_align(Align::Center);
        if let Some(run) = &b.run {
            spec = spec
                .hover_bg(pal.panel)
                .cursor(CursorShape::Pointer)
                .on_click(Msg::Chrome { run: run.clone() })
                .label(run.as_str());
        }
        ui.with_keyed(&format!("block{i}"), spec, |ui| {
            // An icon in a segment (`● 3`'s) is `font.icons`'s, a cell.
            if icons::has_icons(b.parts.iter().map(|(t, _)| t.as_str())) {
                let parts: Vec<(&str, kui_native::Color)> =
                    b.parts.iter().map(|(t, c)| (t.as_str(), *c)).collect();
                icons::text_with_icons(ui, icon_set, &parts, rows::mono(font, pal));
                return;
            }
            let spans: Vec<Span<'_>> = b
                .parts
                .iter()
                .map(|(t, c)| Span::new(t).color(*c))
                .collect();
            ui.rich_text(&spans, rows::mono(font, pal));
        });
    }
}

impl Kawoosh {
    /// A wake asked for the next beat of the shortest `every` a status
    /// segment has, on the wall clock — a minute's clock turns over on
    /// the minute — unless one is out already by then.
    pub(crate) fn sync_status_tick(&mut self) {
        let Some(every) = self.scripting.rt.as_ref().and_then(|rt| rt.status_every()) else {
            return;
        };
        let now = std::time::SystemTime::now();
        // The beat this frame reached is spent.
        if self.status_due.is_some_and(|d| d <= now) {
            self.status_due = None;
        }
        let secs = now
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let next = ((secs / every).floor() + 1.0) * every;
        let due = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(next);
        if self.status_due.is_some_and(|d| d <= due && d > now) {
            return;
        }
        self.status_due = Some(due);
        let wait = due.duration_since(now).unwrap_or_default();
        self.status_alarm.set(std::time::Instant::now() + wait);
    }

    /// The segments `kawoosh.status` put at `place`, as blocks: each
    /// part's colour word the theme's.
    fn status_blocks(&self, ui: &mut Ui<'_>, place: &str) -> Vec<Block> {
        self.status_segments(ui, place)
            .into_iter()
            .map(|(_, b)| b)
            .collect()
    }

    /// The same, each by its name.
    pub(crate) fn status_segments(&self, ui: &mut Ui<'_>, place: &str) -> Vec<(String, Block)> {
        self.status_segments_named(ui, place).0
    }

    /// The same, with the names of every segment at `place`, showing
    /// or not: one walk of the segments.
    pub(crate) fn status_segments_named(
        &self,
        ui: &mut Ui<'_>,
        place: &str,
    ) -> (Vec<(String, Block)>, Vec<String>) {
        let Some(rt) = &self.scripting.rt else {
            return Default::default();
        };
        let theme = ui.theme();
        let pal = self.pal;
        let (segments, names) = rt.status_at(place);
        let blocks = segments
            .into_iter()
            .map(|s| {
                let parts = s
                    .parts
                    .into_iter()
                    .map(|(t, c)| {
                        let color = match c.as_str() {
                            "dim" => pal.dim,
                            "accent" => pal.accent,
                            "ok" => theme.success,
                            "warning" => theme.warning,
                            "danger" => pal.danger,
                            _ => pal.fg,
                        };
                        (t, color)
                    })
                    .collect();
                (s.name, Block { parts, run: s.run })
            })
            .collect();
        (blocks, names)
    }
}

/// A directory's name cut as fish's prompt cuts it: to its first
/// character, a leading dot kept with the one after it (`.claude` is
/// `.c`).
pub fn cut_component(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some('.') => chars.next().map_or(".".into(), |c| format!(".{c}")),
        Some(c) => c.to_string(),
        None => String::new(),
    }
}

/// A path shortened as fish's prompt shortens it: every component but
/// the last cut to its first character (a leading dot kept with it),
/// split as the part to dim and the last component. `~/projects/kawoosh`
/// is `("~/p/", "kawoosh")`. The separators are the platform's — on
/// Windows `\` and a host's `/` both — each kept as written, and a
/// drive (`C:`) is kept whole.
pub fn shorten_path(path: &str) -> (String, String) {
    use std::path::is_separator;
    let Some(at) = path.rfind(is_separator) else {
        return (String::new(), path.to_string());
    };
    let (head, last) = (&path[..=at], &path[at + 1..]);
    let mut out = String::new();
    // Each part ends in its separator.
    for (i, part) in head.split_inclusive(is_separator).enumerate() {
        let mut chars = part.chars();
        let sep = chars.next_back();
        let name = chars.as_str();
        if i == 0 && name.len() > 1 && name.ends_with(':') {
            out.push_str(name);
        } else {
            out.push_str(&cut_component(name));
        }
        out.extend(sep);
    }
    (out, last.to_string())
}

#[cfg(test)]
mod tests {
    use super::shorten_path;

    #[test]
    fn a_path_is_shortened_as_fish_does() {
        let s = |p: &str| {
            let (a, b) = shorten_path(p);
            a + &b
        };
        assert_eq!(s("~/projects/kawoosh"), "~/p/kawoosh");
        assert_eq!(
            s("~/projects/kawoosh/.claude/worktrees/launcher-pane"),
            "~/p/k/.c/w/launcher-pane"
        );
        assert_eq!(s("/usr/local/bin"), "/u/l/bin");
        assert_eq!(s("/"), "/");
        assert_eq!(s("~"), "~");
        assert_eq!(shorten_path("~/projects/kawoosh").1, "kawoosh");
        if cfg!(windows) {
            assert_eq!(s(r"~\projects\kawoosh"), r"~\p\kawoosh");
            assert_eq!(s(r"C:\Users\me\src"), r"C:\U\m\src");
            assert_eq!(s(r"C:\"), r"C:\");
        }
    }
}
