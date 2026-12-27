//! The which-key card: what can follow an open key sequence.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kui_native::KeyMods;

/// The texts in the which-key card, top to bottom; none when it is
/// not on show.
fn texts(d: &Drive) -> Vec<String> {
    let nodes = d.core.nodes();
    let Some(at) = nodes
        .iter()
        .position(|n| n.label.as_deref() == Some("whichkey"))
    else {
        return Vec::new();
    };
    nodes[at + 1..]
        .iter()
        .take_while(|n| n.depth > nodes[at].depth)
        .filter_map(|n| n.text.clone())
        .collect()
}

fn has(t: &[String], s: &str) -> bool {
    t.iter().any(|x| x == s)
}

/// Whether the card draws `notation` as caps (`icons::keys`, keyed by
/// the notation): `<C-w>` is a ⌃ and a `w`, no text that says so.
fn caps(d: &Drive, notation: &str) -> bool {
    let nodes = d.core.nodes();
    let Some(at) = nodes
        .iter()
        .position(|n| n.label.as_deref() == Some("whichkey"))
    else {
        return false;
    };
    nodes[at + 1..]
        .iter()
        .take_while(|n| n.depth > nodes[at].depth)
        .any(|n| n.label.as_deref() == Some(notation))
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

#[test]
fn a_which_key_lists_what_can_follow_and_a_setting_hides_it() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(1600.0, 1200.0);
    d.frame(&mut app);
    assert!(texts(&d).is_empty(), "nothing open, nothing shown");
    // The leader: its groups by name, its single keys with their
    // commands, `<leader><leader>` as the leader's key.
    d.keys(&mut app, " ");
    let t = texts(&d);
    assert!(has(&t, "SPC · leader"), "{t:?}");
    assert!(has(&t, "b") && has(&t, "+buffers"), "{t:?}");
    assert!(has(&t, "u") && has(&t, "undo history"), "{t:?}");
    assert!(
        has(&t, "buffer list") && !has(&t, "leader"),
        "<leader><leader> lists as SPC: {t:?}"
    );
    d.keys(&mut app, "b");
    let t = texts(&d);
    assert!(
        has(&t, "SPC b · buffers") && has(&t, "buffer delete"),
        "{t:?}"
    );
    // The sequence resolves: the card goes with it.
    d.keys(&mut app, "n");
    assert!(texts(&d).is_empty());
    d.keys(&mut app, "g");
    let t = texts(&d);
    assert!(
        has(&t, "g · goto") && has(&t, "goto file start") && has(&t, "s") && has(&t, "+surround"),
        "{t:?}"
    );
    d.key(&mut app, "escape", KeyMods::default());
    assert!(texts(&d).is_empty());
    // A group without a name shows how many keys it holds; `:map
    // group` names one.
    ex(&mut d, &mut app, "map n ]ya echo a");
    ex(&mut d, &mut app, "map n ]yb echo b");
    d.keys(&mut app, "]");
    let t = texts(&d);
    assert!(has(&t, "y") && has(&t, "+2"), "{t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "map group ]y echoes");
    ex(&mut d, &mut app, "map group g going");
    d.keys(&mut app, "]");
    let t = texts(&d);
    assert!(has(&t, "+echoes"), "{t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "g");
    let t = texts(&d);
    assert!(has(&t, "g · going"), "{t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    // `<C-w>` after a terminal pane's escape opens the pane cluster too.
    app.add_headless_terminal();
    d.frame(&mut app);
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    let t = texts(&d);
    assert!(
        has(&t, "C-w · panes, tabs, dock") && has(&t, "vsplit"),
        "{t:?}"
    );
    d.keys(&mut app, "k");
    assert!(texts(&d).is_empty());
    // The root, on `<leader>?`: every first key, until the next press.
    d.keys(&mut app, " ?");
    let t = texts(&d);
    assert!(
        has(&t, "normal mode") && has(&t, "j") && has(&t, "move down") && has(&t, "+leader"),
        "{t:?}"
    );
    assert!(has(&t, "spc") && caps(&d, "<C-w>"), "{t:?}");
    assert!(
        !has(&t, "commands next"),
        "the commands pane's keys cannot run here: {t:?}"
    );
    d.keys(&mut app, "j");
    assert!(texts(&d).is_empty(), "a key takes the root listing down");
    // Another mode's root by name: insert mode's keys alone, since its
    // lookup does not fall through to normal mode's.
    ex(&mut d, &mut app, "keys i");
    let t = texts(&d);
    assert!(
        has(&t, "insert mode")
            && caps(&d, "<C-s>")
            && has(&t, "write")
            && has(&t, "insert newline"),
        "{t:?}"
    );
    assert!(!caps(&d, "j") && !has(&t, "+leader"), "{t:?}");
    d.keys(&mut app, "j");
    ex(&mut d, &mut app, "keys v");
    let t = texts(&d);
    assert!(
        has(&t, "visual mode") && has(&t, "cursor swap") && has(&t, "+leader"),
        "{t:?}"
    );
    d.keys(&mut app, "j");
    ex(&mut d, &mut app, "keys x");
    assert_eq!(app.ed.message, "keys of which mode? (n, i, v, o)");
    assert!(texts(&d).is_empty());
    // Off by the setting.
    ex(&mut d, &mut app, "set -whichkey");
    d.keys(&mut app, " ");
    assert!(texts(&d).is_empty(), "off");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Only what works here (roadmap step 61, the todo's "whichkey should
/// hide inactive binds or binds to commands that inactive"): a group
/// every key of which is gated off here is not listed, a group's count
/// is of the keys that work, and a key whose own binding is off but
/// under which a key works lists as the group it is here.
#[test]
fn a_which_key_lists_only_what_works_here() {
    let mut app = Kawoosh::new("t", "a\nb");
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(900.0, 500.0);
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        r#"kawoosh.map("n", "<leader>zq", "help", { when = { "terminal" } })
           kawoosh.map("n", "<leader>zw", "help", { when = { "terminal" } })
           kawoosh.map("n", "<leader>na", "help")
           kawoosh.map("n", "<leader>nb", "help", { when = { "terminal" } })
           kawoosh.map("n", "<leader>nc", "tutor", { when = { "terminal" } })
           kawoosh.map("n", "<leader>k", "help", { when = { "terminal" } })
           kawoosh.map("n", "<leader>kk", "tutor")"#,
    );
    d.frame(&mut app);
    d.keys(&mut app, " ");
    let t = texts(&d);
    assert!(has(&t, "SPC · leader"), "{t:?}");
    assert!(!has(&t, "z"), "every key under it is a terminal's: {t:?}");
    let at = t.iter().position(|x| x == "n").expect("n is listed");
    assert_eq!(t[at + 1], "+1", "one of its three works here: {t:?}");
    let at = t.iter().position(|x| x == "k").expect("k is listed");
    assert_eq!(
        t[at + 1],
        "+1",
        "its own binding is off, the one under it is not: {t:?}"
    );
    d.keys(&mut app, "n");
    let t = texts(&d);
    assert!(has(&t, "a") && !has(&t, "b") && !has(&t, "c"), "{t:?}");
}

/// The card lists the keys where they are (docs/design/local-maps.md):
/// a buffer's own keys in that buffer — over the global binding of the
/// same keys, a group of their own — and nothing of them in another.
#[test]
fn a_which_key_lists_a_places_own_keys_only_there() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "map <buffer> n gg echo top");
    ex(&mut d, &mut app, "map <buffer> n ]za echo za");
    d.keys(&mut app, "g");
    let t = texts(&d);
    assert!(has(&t, "echo top"), "the buffer's `gg`: {t:?}");
    assert!(!has(&t, "goto file start"), "over the global one: {t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "]");
    let t = texts(&d);
    assert!(has(&t, "z"), "the buffer's `]z` group: {t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    // Another buffer in the pane: the global keys, none of the first's.
    ex(&mut d, &mut app, "enew");
    d.frame(&mut app);
    d.keys(&mut app, "g");
    let t = texts(&d);
    assert!(has(&t, "goto file start") && !has(&t, "echo top"), "{t:?}");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "]");
    let t = texts(&d);
    assert!(!has(&t, "z"), "no `]z` here: {t:?}");
}

/// The card fits the window (reported 2026-09-29: the root ran past
/// the window's top): its columns are as tall as the window holds and
/// as many as its width holds, what is past them counted in the title,
/// and a run of numbered keys — `<A-1>`…`<A-9>`, `memory pin 1`…`9` —
/// is one row.
#[test]
fn a_which_key_fits_the_window_and_folds_numbered_runs() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(700.0, 360.0);
    d.frame(&mut app);
    d.keys(&mut app, " ?");
    let t = texts(&d);
    let card = d.rect("whichkey").expect("the root card");
    assert!(
        card.y >= 0.0 && card.x >= 0.0 && card.y + card.h <= 360.0 && card.x + card.w <= 700.0,
        "inside the window: {card:?}"
    );
    assert!(
        t.iter()
            .any(|x| x.starts_with("normal mode · ") && x.ends_with(" more")),
        "what does not fit is counted: {t:?}"
    );
    d.key(&mut app, "escape", KeyMods::default());
    // A window wide and tall enough lists every key, the runs folded.
    let mut d = Drive::new(1600.0, 1200.0);
    d.frame(&mut app);
    d.keys(&mut app, " ?");
    let t = texts(&d);
    assert!(has(&t, "normal mode"), "nothing past the card: {t:?}");
    assert!(
        caps(&d, "<A-1>") && has(&t, "…9") && has(&t, "memory pin 1…9"),
        "{t:?}"
    );
    assert!(!caps(&d, "<A-5>") && !has(&t, "memory pin 5"), "{t:?}");
    // The font's keys are ⌘ ones on macOS, Ctrl ones elsewhere.
    let reset = if cfg!(target_os = "macos") {
        "<D-0>"
    } else {
        "<C-0>"
    };
    assert!(
        caps(&d, reset) && has(&t, "font reset"),
        "not part of the run: {t:?}"
    );
    // A ⌘ chord is offered where there is a ⌘ (asked 2026-10-04: "hide
    // the `<D-…>` bindings off macOS"); elsewhere it is bound all the
    // same, and its other spelling is the one listed.
    let mac = cfg!(target_os = "macos");
    assert_eq!(caps(&d, "<D-s>"), mac, "{t:?}");
    assert_eq!(caps(&d, "<D-1>"), mac, "{t:?}");
    assert!(caps(&d, "<C-s>") && caps(&d, "<C-S-1>"), "{t:?}");
    assert!(
        app.ed
            .keymap
            .bindings(kawoosh_editor::Mode::Normal)
            .iter()
            .any(|(k, b)| k == "<D-s>" && b.command == "write"),
        "bound on every system"
    );
}

/// A column's commands start in one line whatever the width of their
/// keys: the UI font is proportional, an `m` wider than an `l`.
#[test]
fn a_columns_commands_line_up_past_keys_of_any_width() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(1600.0, 1200.0);
    d.frame(&mut app);
    d.keys(&mut app, " o");
    let x = |s: &str| {
        d.core
            .nodes()
            .iter()
            .find(|n| n.text.as_deref() == Some(s))
            .unwrap_or_else(|| panic!("{s} in {:?}", texts(&d)))
            .rect
            .x
    };
    let (l, m, f) = (x("theme lab"), x("markdown toggle"), x("fonts"));
    assert!(
        (l - m).abs() < 0.5 && (l - f).abs() < 0.5,
        "l {l}, m {m}, f {f}"
    );
}

#[test]
fn contextual_help_preserves_backward_search_and_visual_selection() {
    let mut app = Kawoosh::new("t", "first\nlast");
    let mut d = Drive::new(810., 420.);
    d.frame(&mut app);
    ex(&mut d, &mut app, "set keys.hints");
    d.press(&mut app, "?first");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("first"));
    assert_eq!(
        app.ed.prompt_kind(),
        Some(kawoosh_editor::Prompt::Search { backwards: true })
    );
    d.press(&mut app, "<Esc><Esc>");
    assert!(app.ed.prompt_view().is_none());
    assert_eq!(app.ed.settings.bool("keys.hints"), Some(true));
    d.press(&mut app, "V<leader>?");
    assert!(has(&texts(&d), "Close help"));
    assert!(has(&texts(&d), "Build selections…"), "{:?}", texts(&d));
    d.press(&mut app, "<Esc>");
    assert!(texts(&d).is_empty());
    assert_eq!(app.focused_mode(), kawoosh_editor::Mode::Visual);
    d.press(&mut app, "<Esc>i?<Esc>");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "?first\nlast"
    );
}

#[test]
fn contextual_question_uses_the_resolved_key_on_non_latin_layouts() {
    use kui_native::{InputEvent, KeyCode, KeyPress, LayoutScript};
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(850., 450.);
    d.frame(&mut app);
    d.press(&mut app, ":set keys.hints<CR>V<Space>");
    let press = KeyPress::from_layout_in(
        KeyCode::Char(','),
        KeyCode::Char('/'),
        KeyMods::NONE.with_shift(),
        LayoutScript::NonLatin,
    )
    .with_text(",".to_string());
    d.input(&mut app, InputEvent::KeyDown(press.clone()));
    d.input(&mut app, InputEvent::KeyUp(press.released()));
    d.frame(&mut app);
    assert!(has(&texts(&d), "Close help"));
    d.press(&mut app, "<Esc>");
    assert_eq!(app.focused_mode(), kawoosh_editor::Mode::Visual);
}

#[test]
fn explicit_full_help_respects_whichkey_independently_of_hints() {
    for hints in [false, true] {
        for enabled in [false, true] {
            let mut app = Kawoosh::new("t", "abc");
            let mut d = Drive::new(900., 470.);
            d.frame(&mut app);
            if hints {
                ex(&mut d, &mut app, "set keys.hints");
            }
            if !enabled {
                ex(&mut d, &mut app, "set -whichkey");
            }
            ex(&mut d, &mut app, "keys i");
            assert_eq!(!texts(&d).is_empty(), enabled);
            d.press(&mut app, "<Esc><Space>?");
            assert_eq!(!texts(&d).is_empty(), enabled || hints);
            assert_eq!(
                texts(&d).iter().any(|s| s.contains(":keys for all")),
                enabled && hints
            );
        }
    }
}

#[test]
fn an_explicit_printable_keys_mapping_requests_full_help() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900., 470.);
    d.frame(&mut app);
    ex(&mut d, &mut app, "set keys.hints");
    ex(&mut d, &mut app, "map n X keys");
    ex(&mut d, &mut app, "keys");
    let full = texts(&d);
    assert!(!full.is_empty());
    d.press(&mut app, "<Esc>X");
    assert_eq!(texts(&d), full);
    d.press(&mut app, "<Esc>:set -whichkey<CR>X");
    assert!(texts(&d).is_empty());
}

#[test]
fn a_command_condition_consumes_the_chord_before_reporting_why() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    ex(&mut d, &mut app, "map n <leader>zx terminal raw");
    d.press(&mut app, "<Space>zx");
    assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), "abc");
    assert!(
        app.ed.message.contains("only in a terminal pane"),
        "{}",
        app.ed.message
    );
}

#[test]
fn a_disabled_local_prefix_cannot_hide_a_working_global_motion_in_the_card() {
    let mut app = Kawoosh::new("t", "abc\ndef");
    let mut d = Drive::new(1000., 700.);
    d.frame(&mut app);
    ex(&mut d, &mut app, "map <buffer> n ggx terminal raw");
    d.press(&mut app, "jg");
    d.advance(1.);
    d.frame(&mut app);
    assert!(has(&texts(&d), "goto file start"));
    d.press(&mut app, "g");
    assert_eq!(
        app.ed.views[app.focused_view().unwrap()]
            .sels
            .primary()
            .head,
        0
    );
}

#[test]
fn unavailable_visual_chord_and_gated_normal_prefix_consume_the_last_key() {
    for mode in ["v", "n"] {
        let mut app = Kawoosh::new("t", "abc");
        let mut d = Drive::new(900., 500.);
        d.frame(&mut app);
        ex(
            &mut d,
            &mut app,
            &format!("map {mode} <leader>zx terminal raw"),
        );
        if mode == "v" {
            d.press(&mut app, "vl");
        } else {
            app.ed.keymap.bind_local(
                "buffer:t",
                kawoosh_editor::Mode::Normal,
                "<leader>z",
                "normal",
                &[kawoosh_editor::Cond::parse("readonly")],
            );
        }
        d.press(&mut app, "<Space>zx");
        assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), "abc");
        assert!(
            app.ed.message.contains("only in a terminal pane"),
            "{}",
            app.ed.message
        );
    }
}

#[test]
fn visual_card_resolves_inherited_normal_motion_like_dispatch() {
    for mode in ["n", "v"] {
        let mut app = Kawoosh::new("t", "abc\ndef");
        let mut d = Drive::new(1000., 700.);
        d.frame(&mut app);
        ex(
            &mut d,
            &mut app,
            &format!("map <buffer> {mode} ggx terminal raw"),
        );
        d.press(&mut app, "jvg");
        d.advance(1.);
        d.frame(&mut app);
        assert!(has(&texts(&d), "goto file start"));
        d.press(&mut app, "g");
        assert_eq!(
            app.ed.views[app.focused_view().unwrap()]
                .sels
                .primary()
                .head,
            0
        );
    }
}
#[test]
fn disabled_pane_and_insert_chords_do_not_replay_their_final_key() {
    for pane in [true, false] {
        let mut app = Kawoosh::new("t", "abc");
        let mut d = Drive::new(900., 500.);
        d.frame(&mut app);
        if pane {
            d.press(&mut app, "yy");
            ex(&mut d, &mut app, "map p Qx terminal raw");
            ex(&mut d, &mut app, "memory texts");
            d.press(&mut app, "Qx");
        } else {
            app.ed.keymap.unbind(kawoosh_editor::Mode::Insert, "<C-x>");
            ex(&mut d, &mut app, "map i <C-x>b terminal raw");
            d.press(&mut app, "i<C-x>b");
            assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), "abc");
        }
        assert!(
            app.ed.message.contains("only in a terminal pane"),
            "pane={pane} {}",
            app.ed.message
        );
    }
}

#[test]
fn a_disabled_local_exact_key_does_not_release_a_disabled_insert_chord() {
    use kawoosh_editor::{Cond, Mode};
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    app.ed.keymap.unbind(Mode::Insert, "<C-g>");
    app.ed.keymap.bind(Mode::Insert, "<C-g>x", "terminal raw");
    app.ed.keymap.bind_local(
        "buffer:t",
        Mode::Insert,
        "<C-g>",
        "normal",
        &[Cond::parse("readonly")],
    );
    d.press(&mut app, "i<C-g>x");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "abc");
    assert!(
        app.ed.message.contains("only in a terminal pane"),
        "{}",
        app.ed.message
    );
    d.press(&mut app, "z");
    assert_eq!(app.ed.buffer_of(v).text(), "zabc");
}

#[test]
fn a_live_visual_card_prefix_shadows_a_normal_motion() {
    let mut app = Kawoosh::new("t", "abc\ndef\nghi");
    let mut d = Drive::new(1000., 700.);
    d.frame(&mut app);
    ex(&mut d, &mut app, "map <buffer> v ggx goto file end");
    d.press(&mut app, "jvg");
    d.advance(1.);
    d.frame(&mut app);
    assert!(!has(&texts(&d), "goto file start"));
    d.press(&mut app, "g");
    d.advance(1.);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels.primary().head, 4);
    assert!(has(&texts(&d), "goto file end"));
    d.press(&mut app, "x");
    assert_eq!(app.ed.views[v].sels.primary().head, 8);
}

#[test]
fn a_gated_visual_exact_key_shows_the_inherited_normal_motion() {
    use kawoosh_editor::{Cond, Mode};
    let mut app = Kawoosh::new("t", "abc\ndef");
    let mut d = Drive::new(1000., 700.);
    d.frame(&mut app);
    app.ed.keymap.bind_local(
        "buffer:t",
        Mode::Visual,
        "gg",
        "normal",
        &[Cond::parse("readonly")],
    );
    d.press(&mut app, "jvg");
    d.advance(1.);
    d.frame(&mut app);
    assert!(has(&texts(&d), "goto file start"));
    d.press(&mut app, "g");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels.primary().head, 0);
}
#[test]
fn gated_visual_and_unavailable_normal_descendant_inherit_gg() {
    inherited_gg(Some(kawoosh_editor::Mode::Normal));
}

#[test]
fn gated_visual_and_unavailable_visual_descendant_inherit_gg() {
    inherited_gg(Some(kawoosh_editor::Mode::Visual));
}

#[test]
fn a_shadowed_normal_descendant_does_not_delay_inherited_gg() {
    inherited_gg(None);
}

fn inherited_gg(disabled: Option<kawoosh_editor::Mode>) {
    use kawoosh::{Kawoosh, harness::Harness};
    use kawoosh_editor::{Cond, Mode};
    let mut app = Kawoosh::new("t", "abc\ndef");
    let mut d = Harness::new(1000., 700.);
    d.frame(&mut app);
    if let Some(mode) = disabled {
        app.ed
            .keymap
            .bind_local("buffer:t", mode, "ggx", "terminal raw", &[]);
    } else {
        app.ed.keymap.bind(Mode::Normal, "ggx", "goto file end");
    }
    app.ed.keymap.bind_local(
        "buffer:t",
        Mode::Visual,
        "gg",
        "normal",
        &[Cond::parse("readonly")],
    );
    d.press(&mut app, "jvg");
    d.advance(1.);
    d.frame(&mut app);
    let advertised = {
        let nodes = d.core.nodes();
        let i = nodes
            .iter()
            .position(|n| n.label.as_deref() == Some("whichkey"))
            .unwrap();
        nodes[i + 1..]
            .iter()
            .take_while(|n| n.depth > nodes[i].depth)
            .any(|n| n.text.as_deref() == Some("goto file start"))
    };
    d.press(&mut app, "g");
    let head = app.ed.views[app.focused_view().unwrap()]
        .sels
        .primary()
        .head;
    assert_eq!(
        (advertised, head),
        (true, 0),
        "pending = {:?}",
        app.ed.pending
    );
}
