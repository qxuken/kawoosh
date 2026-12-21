//! The help (roadmap step 53, `kawoosh/src/help.rs`): `:help` and a
//! topic's page, read-only and rendered; a command and a key found in
//! the generated pages; `gx` from page to page; `:tutor`; and every link
//! in every page reaching a page and a heading that exist.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::help::PAGES;
use kui_native::KeyMods;

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn app_with_lua(d: &mut Drive) -> Kawoosh {
    let mut app = Kawoosh::new("t", "text");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app
}

fn settle(d: &mut Drive, app: &mut Kawoosh) {
    for _ in 0..40 {
        app.wait_for_open();
        d.frame(app);
        if app
            .focused_view()
            .is_some_and(|v| app.ed.buffer_of(v).loading().is_none())
        {
            break;
        }
    }
}

/// The page on show and the caret's line in it.
fn shown(app: &Kawoosh) -> (String, String) {
    let v = app.focused_view().unwrap();
    let b = app.ed.buffer_of(v);
    let line = b.line_of(app.ed.views[v].sels.primary().head);
    (b.name.clone(), b.slice(b.line_range(line)))
}

#[test]
fn help_opens_a_topic_read_only_and_links_follow() {
    let mut d = Drive::new(1000.0, 700.0);
    let mut app = app_with_lua(&mut d);
    ex(&mut d, &mut app, "help");
    settle(&mut d, &mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).name, "index.md");
    assert!(app.ed.buffer_of(v).read_only, "a page is read-only");
    // A page by name, a command and a key in the generated pages.
    ex(&mut d, &mut app, "help panes");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "panes.md");
    ex(&mut d, &mut app, "help open link");
    settle(&mut d, &mut app);
    let (page, line) = shown(&app);
    assert_eq!(page, "commands.md");
    assert!(line.starts_with("- `:open link`"), "{line}");
    ex(&mut d, &mut app, "help gx");
    settle(&mut d, &mut app);
    let (page, line) = shown(&app);
    assert_eq!(page, "keys.md");
    assert!(line.starts_with("- `gx` — `:open link`"), "{line}");
    // What a plugin added is there: the fonts pane's command.
    ex(&mut d, &mut app, "help fonts");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "commands.md");
    // `gx` on a link in the index follows it.
    ex(&mut d, &mut app, "help");
    settle(&mut d, &mut app);
    d.keys(&mut app, "/");
    d.keys(&mut app, "files.md");
    d.key(&mut app, "enter", KeyMods::default());
    d.press(&mut app, "gx");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "files.md", "{}", app.ed.message);
    let v = app.focused_view().unwrap();
    assert!(
        app.ed.buffer_of(v).read_only,
        "a page a link reached is too"
    );
    ex(&mut d, &mut app, "help no such thing at all");
    assert_eq!(app.ed.message, "no help for no such thing at all");
    // The tutorial is a scratch to edit.
    ex(&mut d, &mut app, "tutor");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).name, "tutor");
    assert!(!app.ed.buffer_of(v).read_only);
    assert!(app.ed.buffer_of(v).line_count() > 50);
    // Its links reach the pages: a scratch has no directory of its own.
    d.keys(&mut app, "G?");
    d.keys(&mut app, r"\[start\]");
    d.key(&mut app, "enter", KeyMods::default());
    d.press(&mut app, "gx");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "start.md", "{}", app.ed.message);
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).read_only);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn familiar_terms_lead_to_workflows_without_shadowing_commands() {
    let mut d = Drive::new(1000., 700.);
    let mut app = app_with_lua(&mut d);
    for (term, heading) in [
        ("Find in Files", "## Project search"),
        ("visual block", "## Multiple selections"),
        ("csv column", "### Selection builder"),
        ("registers", "## The memory pane"),
        ("jumplist", "## Jumps"),
        ("terminal history", "## Copy mode"),
    ] {
        ex(&mut d, &mut app, &format!("help {term}"));
        settle(&mut d, &mut app);
        assert_eq!(shown(&app).1, heading, "{term}");
    }
    assert!(app.ed.commands.spec("registers").is_none());
    app.run_lua_source("test", r#"kawoosh.command("registers", function() end)"#);
    d.frame(&mut app);
    ex(&mut d, &mut app, "help registers");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "commands.md");
    assert!(shown(&app).1.starts_with("- `:registers`"));
}

#[test]
fn the_first_tutor_edit_changes_three_words_and_undo_restores_them() {
    let mut d = Drive::new(900., 540.);
    let mut app = app_with_lua(&mut d);
    ex(&mut d, &mut app, "tutor");
    d.press(&mut app, "5G0<C-n><C-n><C-n>cblue<Esc><Esc>");
    assert_eq!(shown(&app).1, "blue door, blue car, blue kite");
    d.press(&mut app, "u");
    assert_eq!(shown(&app).1, "red door, red car, red kite");
    d.press(&mut app, "<Esc>wiTEST<Esc>");
    assert_eq!(shown(&app).1, "red door, red car, red TESTkite");
    assert!(include_str!("../help/tutor.md").contains("Escape once more to keep one caret"));
}

#[test]
fn fork_lesson_opens_the_saved_selections_in_a_sibling_tab() {
    let mut d = Drive::new(900., 540.);
    let mut app = app_with_lua(&mut d);
    // The new sibling sits between the lesson and the unrelated tab.
    ex(&mut d, &mut app, "tabnew");
    d.press(&mut app, "<C-S-Tab>");
    ex(&mut d, &mut app, "tutor fork");
    d.frame(&mut app);
    d.press(&mut app, "G0<C-n><C-n><C-o>8G");
    assert_eq!(shown(&app).1, "120 ms before the spinner appears");
    ex(&mut d, &mut app, "jumps");
    d.frame(&mut app);
    d.press(&mut app, "j<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 3);
    d.press(&mut app, "c500<Esc><Esc>");
    assert_eq!(
        shown(&app).1,
        "500 ms before retry, 500 ms before reconnect"
    );
    d.press(&mut app, "<C-S-Tab>");
    assert_eq!(shown(&app).1, "120 ms before the spinner appears");
}

#[test]
fn json_lesson_uses_the_real_action_picker_on_a_scratch() {
    let mut d = Drive::new(900., 540.);
    let mut app = app_with_lua(&mut d);
    ex(&mut d, &mut app, "tutor json");
    d.frame(&mut app);
    app.wait_for_syntax();
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(v).path.is_none());
    let original = app.ed.buffer_of(v).text();
    d.press(&mut app, "G0g:expand<CR>");
    d.frame(&mut app);
    app.wait_for_syntax();
    d.frame(&mut app);
    let expanded = app.ed.buffer_of(v).text();
    assert!(expanded.contains("\"delays\": [\n"), "{expanded}");
    d.press(&mut app, "g:compact<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).text(), original);
}

#[test]
fn tutorial_links_to_workflows_and_help_finds_them_by_name() {
    let mut d = Drive::new(900., 540.);
    let mut app = app_with_lua(&mut d);
    ex(&mut d, &mut app, "tutor");
    d.press(&mut app, "/workflows.md<CR>gx");
    settle(&mut d, &mut app);
    assert_eq!(shown(&app).0, "workflows.md");
    for (topic, page) in [
        ("search by example", "search.md"),
        ("since last pass", "code.md"),
        ("keep the fork", "editing.md"),
        ("rehearse crash recovery", "memory.md"),
    ] {
        ex(&mut d, &mut app, &format!("help {topic}"));
        settle(&mut d, &mut app);
        let (name, line) = shown(&app);
        assert_eq!(name, page);
        assert_eq!(line.trim_start_matches('#').trim().to_lowercase(), topic);
    }
}

/// Every link in every page reaches a page there is — one of the
/// shipped ones or a generated one — and, when it names a heading, a
/// heading that page has; the tutorial's too.
#[test]
fn every_link_in_the_pages_reaches_a_page_and_a_heading() {
    let pages: Vec<(&str, &str)> = PAGES
        .iter()
        .copied()
        .chain([("tutor", kawoosh::help::TUTOR)])
        .collect();
    let anchors = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with('#'))
            .map(|l| kawoosh::markdown::slug(l.trim_start_matches('#').trim()))
            .collect()
    };
    let mut bad = Vec::new();
    for (name, text) in &pages {
        let mut rest = *text;
        while let Some(i) = rest.find("](") {
            rest = &rest[i + 2..];
            let Some(end) = rest.find(')') else { break };
            let dest = &rest[..end];
            rest = &rest[end..];
            if dest.contains("://") || dest.starts_with("mailto:") {
                continue;
            }
            let (file, anchor) = dest.split_once('#').unwrap_or((dest, ""));
            let target = if file.is_empty() {
                Some(*text)
            } else {
                let stem = file.trim_end_matches(".md");
                if stem == "commands" || stem == "keys" {
                    None
                } else {
                    match pages.iter().find(|(n, _)| *n == stem) {
                        Some((_, t)) => Some(*t),
                        None => {
                            bad.push(format!("{name}.md: no page {dest}"));
                            continue;
                        }
                    }
                }
            };
            if !anchor.is_empty()
                && let Some(t) = target
                && !anchors(t).iter().any(|a| a == anchor)
            {
                bad.push(format!("{name}.md: no heading {dest}"));
            }
        }
    }
    assert_eq!(bad, Vec::<String>::new());
}

/// The commands' and the settings' own descriptions — `:help commands`,
/// the palette, the settings pane — read for the host's keyboard as the
/// pages do: no span left open, and off a Mac none of its signs nor a
/// chord on the system's key.
#[test]
fn the_descriptions_say_the_hosts_keys() {
    let mut d = Drive::new(900.0, 600.0);
    let app = app_with_lua(&mut d);
    let mut docs: Vec<(String, String)> = app
        .ed
        .commands
        .specs()
        .into_iter()
        .map(|s| (format!(":{}", s.name), s.doc.clone()))
        .collect();
    docs.extend(
        app.ed
            .settings
            .schema()
            .into_iter()
            .map(|(p, d)| (p, d.doc)),
    );
    assert!(
        docs.len() > 200,
        "the commands and the settings: {}",
        docs.len()
    );
    for (name, doc) in docs {
        assert!(
            !doc.contains("{{mac:") && !doc.contains("{{pc:"),
            "{name}: {doc}"
        );
        if !cfg!(target_os = "macos") {
            for sign in ["⌘", "⌥", "⌃", "⇧", "win+", "super+", "<D-"] {
                assert!(!doc.contains(sign), "{name}: {sign} in {doc}");
            }
        }
    }
}

#[test]
fn returning_from_help_uses_the_tutorial_just_left() {
    let mut d = Drive::new(1000.0, 700.0);
    let mut app = app_with_lua(&mut d);
    ex(&mut d, &mut app, "tutor");
    let v = app.focused_view().unwrap();
    let first = app.ed.views[v].buffer;
    ex(&mut d, &mut app, "tutor");
    let second = app.ed.views[v].buffer;
    assert_ne!(first, second);
    d.keys(&mut app, "ggIsecond");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "help");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "b tutor");
    assert_eq!(app.ed.views[v].buffer, second);
    assert!(shown(&app).1.starts_with("second"));
    ex(&mut d, &mut app, "help");
    settle(&mut d, &mut app);
    d.press(&mut app, "<C-o>");
    assert_eq!(app.ed.views[v].buffer, second);
}

#[test]
fn help_describes_secret_yanks_and_internal_deletes() {
    let page = include_str!("../help/memory.md");
    assert!(page.contains("A plain `y` copies"));
    assert!(page.contains("Secret deletes and changes stay inside"));
    assert!(!page.contains("one way a secret reaches"));
}

#[test]
fn csv_walkthrough_ends_with_one_caret() {
    let mut app = Kawoosh::new("t", "name,price\none,1\ntwo,2");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "2GVG<Space>vbc2<CR>c9.99<Esc>u<Esc>");
    assert_eq!(app.ed.views[app.focused_view().unwrap()].sels.len(), 1);
    d.press(&mut app, "0iTEST<Esc>");
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .text()
            .matches("TEST")
            .count(),
        1
    );
    assert!(
        include_str!("../help/editing.md")
            .contains("Press `u` to undo, then Escape to keep one caret.")
    );
}
