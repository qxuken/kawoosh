//! A confirm: one modal float over the window that asks before
//! something happens — the file manager's write above all (mvp.md 5b's
//! "confirm step for destructive ones"). kui.md's "no popups" was
//! revisited once for notifications (two floats that never take the
//! keys); this is the second time, and the opposite case: a question
//! that must be answered takes the keys until it is, and everything
//! under it is inert — kui's `modal`, a `dismiss` on `<Esc>` or a press
//! outside. Asked from Lua as `kawoosh.confirm { title, lines, actions
//! }` (`Msg::Confirm`); the actions are a toast's, `(label, command)`.

use kawoosh_editor::KeyStroke;
use kui_native::{Align, FloatConfig, NodeSpec, Role, TextStyle, TextWrap, Ui};

use crate::app::Kawoosh;
use crate::msg::Msg;
use crate::rows;

/// The lines a confirm shows before folding the rest into "… N more".
const LINES_SHOWN: usize = 14;

#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    /// The question.
    pub title: String,
    /// What would happen, one per line, in mono.
    pub lines: Vec<String>,
    /// A label and an optional command per answer. Questions and
    /// reviewed overwrites carry their own response state.
    pub actions: Vec<(String, String)>,
    /// The action the keyboard is on.
    pub chosen: usize,
}

/// A confirm that asks for an answer rather than running a command: a
/// connection's question (`kawoosh_systems::ssh`) — a host key to trust,
/// or a line typed into its field, a passphrase or a password not shown.
pub struct Asking {
    pub reply: crossbeam_channel::Sender<Option<String>>,
    /// The field's text, for a question that takes one.
    pub input: Option<String>,
    /// Typed but not shown.
    pub secret: bool,
}

impl Kawoosh {
    /// Puts a confirm up, over one already there — whose question, if it
    /// asked one, is answered with none.
    pub fn confirm_with(&mut self, c: Confirm) {
        self.cancel_pending_paste();
        self.disk.overwrite = None;
        if let Some(a) = self.asking.take() {
            let _ = a.reply.send(None);
        }
        let n = c.actions.len().max(1);
        self.confirm = Some(Confirm {
            chosen: c.chosen.min(n - 1),
            ..c
        });
        self.wake.wake();
    }

    /// Whether the confirm is asking for a secret in its field: while it
    /// is, the keyboard is the platform's secure entry (kui F85) and the
    /// input method is off (kui F125), as for kui's own `secure` editor —
    /// no other app reads the keys, and no candidate window shows them.
    pub(crate) fn asking_secret(&self) -> bool {
        self.confirm.is_some()
            && self
                .asking
                .as_ref()
                .is_some_and(|a| a.secret && a.input.is_some())
    }

    /// Dismiss the confirm and send its answer or run the chosen command.
    pub(crate) fn confirm_answer(&mut self, index: Option<usize>) {
        let Some(c) = self.confirm.take() else {
            return;
        };
        if self.answer_terminal_paste(index == Some(0)) {
            return;
        }
        // A question's answer goes to whoever asked: the field's text, or
        // a yes; anything but the first action is none.
        if let Some(a) = self.asking.take() {
            let answer = match index {
                Some(0) => Some(a.input.unwrap_or_else(|| "yes".into())),
                _ => None,
            };
            let _ = a.reply.send(answer);
            return;
        }
        if let Some(overwrite) = self.disk.overwrite.take()
            && index == Some(0)
        {
            self.write_reviewed(overwrite);
            return;
        }
        if let Some(cmd) = index
            .and_then(|i| c.actions.get(i))
            .map(|(_, cmd)| cmd.clone())
            && !cmd.is_empty()
        {
            self.run_line(&cmd);
        }
    }

    /// A key while a confirm is up: `<CR>` / `<Space>` take the chosen
    /// action, `y` the first, a digit that one; `h` `l` `<Tab>` and the
    /// arrows move between them; `<Esc>` `n` `q` answer with none.
    /// True when there is a confirm — it has every key.
    pub(crate) fn confirm_key(&mut self, stroke: &KeyStroke) -> bool {
        let Some(c) = self.confirm.as_mut() else {
            return false;
        };
        let n = c.actions.len().max(1);
        let note = stroke.notation();
        // A field takes what is typed: `<CR>` answers, `<Esc>` refuses.
        if let Some(input) = self.asking.as_mut().and_then(|a| a.input.as_mut()) {
            match note.as_str() {
                "<CR>" => self.confirm_answer(Some(0)),
                "<Esc>" | "<C-c>" => self.confirm_answer(None),
                "<BS>" => {
                    input.pop();
                }
                "<C-u>" => input.clear(),
                "<Space>" => input.push(' '),
                "<lt>" => input.push('<'),
                "<Bslash>" => input.push('\\'),
                "<Bar>" => input.push('|'),
                t if t.chars().count() == 1 => input.push_str(t),
                _ => {}
            }
            self.wake.wake();
            return true;
        }
        match note.as_str() {
            "<Esc>" | "n" | "q" | "<C-c>" => self.confirm_answer(None),
            "<CR>" | "<Space>" => {
                let i = c.chosen;
                self.confirm_answer(Some(i));
            }
            "y" => self.confirm_answer(Some(0)),
            "l" | "<Right>" | "<Tab>" | "j" | "<Down>" => c.chosen = (c.chosen + 1) % n,
            "h" | "<Left>" | "<S-Tab>" | "k" | "<Up>" => c.chosen = (c.chosen + n - 1) % n,
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && d != "0" => {
                let i = (d.as_bytes()[0] - b'1') as usize;
                if i < c.actions.len() {
                    self.confirm_answer(Some(i));
                }
            }
            _ => {}
        }
        true
    }

    /// The confirm's float: centred, modal, the keys on it.
    pub(crate) fn confirm_float(&mut self, ui: &mut Ui<'_>) {
        let Some(c) = self.confirm.clone() else {
            return;
        };
        let pal = self.pal;
        let small = self.chrome.small;
        let vp = ui.viewport();
        let max_w = (vp.w * 0.6).clamp(280.0, 720.0);
        let tag = Msg::Confirm;
        let mono = rows::mono(self.face, &pal);
        let sink = ui.with_keyed(
            "confirm",
            NodeSpec::column()
                .float(FloatConfig::viewport().inside(Align::Center, Align::Center))
                .modal(tag.clone())
                .role(Role::Dialog)
                .label(c.title.as_str())
                .max_width(max_w)
                .pad_xy(14.0, 12.0)
                .gap(10.0)
                .bg(pal.panel)
                .border(1.0, pal.accent)
                .radius(6.0)
                .on_key(tag.clone())
                .focusable()
                .initial_focus(),
            |ui| {
                ui.text(
                    &c.title,
                    TextStyle::new(self.chrome.face.size).color(pal.fg),
                );
                // A question's field: what is typed, or a dot for each
                // character of a secret, the caret after it.
                if let Some(a) = &self.asking
                    && let Some(input) = &a.input
                {
                    let shown = if a.secret {
                        "•".repeat(input.chars().count())
                    } else {
                        input.clone()
                    };
                    let mut field = NodeSpec::row()
                        .grow_width()
                        .pad_xy(6.0, 3.0)
                        .radius(3.0)
                        .bg(pal.strip)
                        .border(1.0, pal.accent)
                        .label("answer");
                    // A secret's is read as a password field: the
                    // screen reader says so and reads the dots.
                    if a.secret {
                        field = field.role(Role::PasswordInput);
                    }
                    ui.with(field, |ui| {
                        ui.text(&format!("{shown}▏"), mono.color(pal.fg).nowrap());
                    });
                }
                if !c.lines.is_empty() {
                    ui.with(NodeSpec::column().gap(2.0), |ui| {
                        // A plan's line wraps, after a `/` as at a space,
                        // in the dialog's width (a fit column is held to
                        // it since kui F116, where it took the longest
                        // line's): a path between two deep directories,
                        // one line, ran past the dialog's edge, its
                        // destination past reading.
                        for l in c.lines.iter().take(LINES_SHOWN) {
                            ui.text(l, mono.color(pal.dim).wrap(TextWrap::Word));
                        }
                        if c.lines.len() > LINES_SHOWN {
                            ui.text(
                                &format!("… {} more", c.lines.len() - LINES_SHOWN),
                                mono.color(pal.faint),
                            );
                        }
                    });
                }
                // A few short answers are a row of buttons at the right;
                // more, or long ones — a server's code actions — a
                // column, each with its digit, so none is squeezed to
                // nothing. Either takes its contents' width: a grow row
                // in a dialog sized to its contents got the title's.
                let long = c
                    .actions
                    .iter()
                    .map(|(l, _)| l.chars().count())
                    .sum::<usize>()
                    > 48;
                let column = c.actions.len() > 3 || long;
                let spec = if column {
                    NodeSpec::column()
                        .grow_width()
                        .min_width(kui_native::Min::FIT)
                        .gap(2.0)
                } else {
                    NodeSpec::row()
                        .grow_width()
                        .min_width(kui_native::Min::FIT)
                        .gap(6.0)
                        .main_align(Align::End)
                        .cross_align(Align::Center)
                };
                ui.with(spec, |ui| {
                    for (i, (label, _)) in c.actions.iter().enumerate() {
                        let on = i == c.chosen;
                        let mut button = NodeSpec::row()
                            .pad_xy(10.0, 3.0)
                            .gap(10.0)
                            .radius(3.0)
                            .bg(if on { pal.select } else { pal.strip })
                            .hover_bg(pal.select)
                            .role(Role::Button)
                            .label(label.as_str())
                            .on_click(Msg::ConfirmAnswer { action: i });
                        if column {
                            button = button.grow_width().min_width(kui_native::Min::FIT);
                        }
                        ui.with_indexed(i as u64, button, |ui| {
                            if column && i < 9 {
                                ui.text(
                                    &(i + 1).to_string(),
                                    TextStyle::new(small).color(pal.dim).nowrap(),
                                );
                            }
                            ui.text(label, TextStyle::new(small).color(pal.fg).nowrap());
                        });
                    }
                });
            },
        );
        ui.take_key_focus(sink);
    }
}

#[cfg(test)]
mod tests {
    use super::{Asking, Confirm};
    use crate::app::Kawoosh;
    use crate::harness::Harness;
    use kui_native::Role;

    #[test]
    fn confirmation_owns_text_and_retires_pastes_for_the_underlying_pane() {
        for pending in [false, true] {
            let mut app = Kawoosh::new("t", "original");
            let mut h = Harness::new(800., 600.);
            h.frame(&mut app);
            h.press(&mut app, "i");
            let view = app.focused_view().unwrap();
            if pending {
                app.menu_edit("paste");
                h.frame(&mut app);
                assert!(h.core.awaiting_paste());
            }
            app.confirm_with(Confirm {
                title: "Confirm".into(),
                lines: vec![],
                actions: vec![("OK".into(), String::new())],
                chosen: 0,
            });
            h.frame(&mut app);
            if pending {
                h.press(&mut app, "<Esc>");
            } else {
                app.menu_edit("paste");
                h.frame(&mut app);
                assert!(!h.core.awaiting_paste());
            }
            h.input(
                &mut app,
                kui_native::InputEvent::Paste {
                    text: "demo_marker_42".into(),
                    marks: kui_native::ClipboardMarks::SECRET,
                },
            );
            h.frame(&mut app);
            assert_eq!(app.ed.buffer_of(view).text(), "original");
        }
    }

    /// A secret asked in the confirm's field keeps the keys to the
    /// window: the platform's secure entry on and the input method off
    /// while it is up — over `keys.input_method = always` — and the
    /// field read as a password; both given back once it is answered.
    #[test]
    fn a_secret_asked_takes_the_keyboard_secure() {
        let mut app = Kawoosh::new("*scratch*", "");
        let mut h = Harness::new(800.0, 600.0);
        h.frame(&mut app);
        app.run_line("set keys.input_method=always");
        h.frame(&mut app);
        assert!(!h.core.secure_input() && !h.core.ime_off(), "nothing asked");

        let (reply, answer) = crossbeam_channel::unbounded();
        app.confirm_with(Confirm {
            title: "box: Password for me@box".into(),
            lines: vec![],
            actions: vec![
                ("OK".into(), String::new()),
                ("Cancel".into(), String::new()),
            ],
            chosen: 0,
        });
        app.asking = Some(Asking {
            reply,
            input: Some(String::new()),
            secret: true,
        });
        h.frame(&mut app);
        h.press(&mut app, "hunter2");
        assert!(h.core.secure_input(), "secure entry while it asks");
        assert!(h.core.ime_off(), "no input method while it asks");
        assert!(
            h.core
                .nodes()
                .iter()
                .any(|n| n.role == Some(Role::PasswordInput)),
            "the field is a password's"
        );
        let drawn = format!(
            "{:?}",
            h.core
                .nodes()
                .iter()
                .filter_map(|n| n.text.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            !drawn.contains("hunter2") && drawn.contains("•••••••"),
            "{drawn}"
        );

        h.press(&mut app, "<CR>");
        assert_eq!(answer.try_recv().ok().flatten().as_deref(), Some("hunter2"));
        h.frame(&mut app);
        assert!(!h.core.secure_input() && !h.core.ime_off(), "given back");
    }
}
