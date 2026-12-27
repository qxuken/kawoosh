//! The project search's panel (docs/design/search.md Decision 11): one
//! pane, a column of its own, the bar the results buffer's header over
//! its text. Asked from the second of two panes, its results stay in
//! it, and `<CR>` in them opens the file in that second pane — not the
//! first, as when the bar and the results were two panes found apart.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::layout::{Content, PaneId};
use kui_native::KeyMods;

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("kawoosh-search-panel-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

fn launch(tag: &str) -> (Drive, Kawoosh, std::path::PathBuf) {
    let dir = tmp(tag);
    std::fs::write(dir.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(dir.join("b.txt"), "beta\n").unwrap();
    std::fs::write(dir.join("c.txt"), "one\nneedle here\nthree\n").unwrap();
    let mut d = Drive::new(1200.0, 600.0);
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    (d, app, dir)
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

/// The name of the buffer pane `p` shows.
fn shows(app: &Kawoosh, p: PaneId) -> String {
    match app.layout.content(p) {
        Some(Content::Editor(v)) => app.ed.buffer_of(v).name.clone(),
        other => format!("{other:?}"),
    }
}

/// Whether the bar's `find` field draws its caret: the caret the frame
/// declared — what anchors the input method — inside the field's row,
/// the strip given the time to scroll the panel into view.
fn find_caret(d: &mut Drive, app: &mut Kawoosh) -> bool {
    for _ in 0..10 {
        d.advance(0.1);
        d.frame(app);
    }
    let Some(field) = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.label.as_deref() == Some("field:lua:search/find"))
    else {
        return false;
    };
    let f = field.rect;
    d.core.ime_rect().is_some_and(|r| {
        r.x >= f.x - 0.5
            && r.y >= f.y - 0.5
            && r.x + r.w <= f.x + f.w + 0.5
            && r.y + r.h <= f.y + f.h + 0.5
    })
}

/// Frames until the results say a file, the search being on a thread.
fn searched(d: &mut Drive, app: &mut Kawoosh) {
    for _ in 0..200 {
        app.wait_for_jobs();
        d.frame(app);
        let done = app
            .ed
            .buffers
            .values()
            .any(|b| b.name == "*search*" && b.text().contains("c.txt"));
        if done {
            return;
        }
    }
    panic!(
        "the search never answered: message={}, buffers={:?}",
        app.ed.message,
        app.ed
            .buffers
            .values()
            .map(|b| (&b.name, b.text()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn find_and_project_search_belong_to_the_tab() {
    let (mut d, mut app, _dir) = launch("tab-local");
    let first = app.layout.tab().id;
    d.press(&mut app, "/alpha<CR>");
    ex(&mut d, &mut app, "tabnew");
    assert_ne!(app.layout.tab().id, first);
    assert!(
        app.ed.search.is_none(),
        "a new tab starts with no buffer Find"
    );
    ex(&mut d, &mut app, "e b.txt");
    d.press(&mut app, "/beta<CR>");
    ex(&mut d, &mut app, "tab goto 1");
    assert_eq!(app.ed.search.as_ref().unwrap().pattern, "alpha");

    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    let first_results = app.ed.buffer_of(app.focused_view().unwrap()).text();
    app.run_lua_source(
        "tab-options",
        r#"
        kawoosh.search_ui.flip("word")
        kawoosh.field_set("search", "include", "*.txt")
        kawoosh.field_set("search", "replace", "replacement")
    "#,
    );
    d.frame(&mut app);
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "tab goto 2");
    app.run_lua_source(
        "tab-query",
        "kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    assert_eq!(app.ed.message, "", "a second tab has its own project query");
    app.run_lua_source(
        "tab-options",
        r#"
        local s = kawoosh.search_ui.state().stages[1]
        assert(not s.word and s.include == "", "fresh project options")
        assert(kawoosh.field_text("search", "replace") == "", "fresh replacement")
        kawoosh.echo("fresh")
    "#,
    );
    assert_eq!(app.ed.message, "fresh");
    ex(&mut d, &mut app, "search project beta");
    for _ in 0..100 {
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    let second_results = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(second_results.contains("b.txt"));
    assert!(!second_results.contains("c.txt"));
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "tab goto 1");
    app.run_lua_source(
        "tab-query",
        "kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    assert_eq!(app.ed.message, "needle");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        first_results
    );
    app.run_lua_source(
        "tab-options",
        r#"
        local s = kawoosh.search_ui.state().stages[1]
        assert(s.word and s.include == "*.txt", "restored project options")
        assert(kawoosh.field_text("search", "replace") == "replacement", "restored replacement")
        kawoosh.echo("restored")
    "#,
    );
    assert_eq!(app.ed.message, "restored");

    app.layout.move_tab_to(1);
    d.frame(&mut app);
    assert_eq!(app.layout.tab().id, first);
    app.run_lua_source(
        "tab-reorder",
        "kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    assert_eq!(
        app.ed.message, "needle",
        "reordering preserves the tab's state"
    );

    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "tab goto 1");
    ex(&mut d, &mut app, "tabclose");
    ex(&mut d, &mut app, "tabnew");
    assert!(app.ed.search.is_none(), "a closed tab's Find is discarded");
    app.run_lua_source(
        "tab-closed",
        "kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    assert_eq!(
        app.ed.message, "",
        "a closed tab's project search is discarded"
    );
}

#[test]
fn find_uses_the_active_tab_when_the_dock_has_focus() {
    let (mut d, mut app, _dir) = launch("find-dock");
    app.ed.set_search("alpha", true).unwrap();
    ex(&mut d, &mut app, "tabnew");
    ex(&mut d, &mut app, "e b.txt");
    app.ed.set_search("beta", false).unwrap();
    let buffer = app.ed.views[app.focused_view().unwrap()].buffer;
    let view = app.ed.add_view(buffer);
    let pane = app.layout.new_pane(Content::Editor(view));
    app.layout.set_dock(pane);
    app.layout.dock_open = true;
    app.layout.dock_focused = true;
    app.layout.tab = 0;
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), pane);
    assert_eq!(app.ed.search.as_ref().unwrap().pattern, "alpha");
    assert!(app.ed.search.as_ref().unwrap().ignore_case);
    app.layout.tab = 1;
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), pane);
    assert_eq!(app.ed.search.as_ref().unwrap().pattern, "beta");
    assert!(!app.ed.search.as_ref().unwrap().ignore_case);
}

fn search_count(d: &Drive) -> String {
    d.core
        .nodes()
        .iter()
        .filter_map(|n| n.text.as_deref())
        .find(|s| s.contains(" matches in ") || s.contains(" match in "))
        .expect("the project search count")
        .to_owned()
}

#[test]
fn which_key_previews_only_a_live_safe_search_example() {
    for case in [
        "keep",
        "drop",
        "private",
        "masked",
        "after mask",
        "multiline",
        "stale",
        "disabled",
    ] {
        let (mut d, mut app, dir) = launch(&format!("example-hint-{case}"));
        std::fs::write(dir.join("c.txt"), "needle approved\nneedle waiting\n").unwrap();
        if matches!(case, "masked" | "after mask") {
            ex(&mut d, &mut app, "e c.txt");
            app.wait_for_open();
            d.frame(&mut app);
            ex(
                &mut d,
                &mut app,
                if case == "masked" {
                    "lua kawoosh.buf.mask({{7,15}})"
                } else {
                    "lua kawoosh.buf.mask({{0,6}})"
                },
            );
        }
        ex(&mut d, &mut app, "search project needle");
        searched(&mut d, &mut app);
        if case == "stale" {
            d.keys(&mut app, "x");
        }
        if case == "disabled" {
            app.shell_command("set", &["-whichkey".into()], None);
        }
        d.press(&mut app, "<C-j>ggj0wve");
        if case == "multiline" {
            d.press(&mut app, "j");
        }
        let v = app.focused_view().unwrap();
        if case == "private" {
            let id = app.ed.buffer_at(&dir.join("c.txt")).unwrap();
            app.ed.buffers[id].private = true;
        }
        let before = app.ed.views[v].sels.clone();
        d.press(&mut app, "<Space>s");
        d.frame(&mut app);
        assert_eq!(app.ed.views[v].sels, before);
        assert_eq!(app.ed.mode(v), kawoosh_editor::Mode::Visual);
        let nodes = d.core.nodes();
        let labels = nodes
            .iter()
            .filter_map(|n| n.text.as_deref())
            .collect::<Vec<_>>();
        if matches!(case, "keep" | "drop") {
            assert!(
                labels.contains(&"Keep lines containing “approved”"),
                "{labels:?}"
            );
            assert!(labels.contains(&"Drop lines containing “approved”"));
            d.keys(&mut app, if case == "keep" { "k" } else { "d" });
            d.frame(&mut app);
            assert_eq!(search_count(&d), "1 match in 1 file");
        } else {
            assert!(
                !labels
                    .iter()
                    .any(|text| text.contains("lines containing “")),
                "{case}: {labels:?}"
            );
        }
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn filtering_incomplete_project_results_keeps_the_limit_warning() {
    let (mut d, mut app, dir) = launch("limited-stages");
    std::fs::write(dir.join("a.log"), "payment\n".repeat(10_000)).unwrap();
    std::fs::write(dir.join("z.log"), "payment REQ-42\n").unwrap();
    ex(&mut d, &mut app, "search project payment");
    assert_eq!(search_count(&d), "10000 matches in 1 file (stopped: more)");

    // 'keep' misses the only matching request because the first search
    // stopped before z.log. The zero must not look conclusive.
    d.press(&mut app, "<A-a>");
    d.frame(&mut app);
    d.press(&mut app, "<A-k>REQ-42<CR>");
    d.frame(&mut app);
    assert_eq!(
        search_count(&d),
        "0 matches in 0 files (partial: stage 1 search)"
    );
    // Cycle to 'drop', then 'in', then pass the files on with no pattern.
    for (keys, matches) in [
        ("<A-k><CR>", "10000 matches in 1 file"),
        ("<A-k><CR>", "0 matches in 0 files"),
        ("<C-u><CR>", "10000 matches in 1 file"),
    ] {
        d.press(&mut app, keys);
        d.frame(&mut app);
        assert_eq!(
            search_count(&d),
            format!("{matches} (partial: stage 1 search)")
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_line_filter_can_hit_its_own_match_limit() {
    let (mut d, mut app, dir) = launch("limited-filter");
    std::fs::write(dir.join("a.log"), "payment\n".repeat(10_000) + "REQ-42\n").unwrap();
    std::fs::write(dir.join("z.log"), "payment REQ-42\n").unwrap();
    ex(&mut d, &mut app, "search project REQ-42");
    assert_eq!(search_count(&d), "2 matches in 2 files");

    // Both keep and drop search the files for "payment". Only that
    // second search stops early, so changing its pattern clears the warning.
    d.press(&mut app, "<A-a>");
    d.frame(&mut app);
    for (keys, kind, matches) in [
        ("<A-k>payment<CR>", "keep", "0 matches in 0 files"),
        ("<A-k><CR>", "drop", "1 match in 1 file"),
    ] {
        d.press(&mut app, keys);
        d.frame(&mut app);
        let count = search_count(&d);
        assert_eq!(
            count,
            format!("{matches} (partial: stage 2 {kind})"),
            "{keys}"
        );
    }
    d.press(&mut app, "<C-u>REQ-42<CR>");
    d.frame(&mut app);
    assert_eq!(search_count(&d), "0 matches in 0 files");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_failed_filter_never_replaces_the_broader_results() {
    let (mut d, mut app, dir) = launch("failed-filter");
    for i in 0..18 {
        std::fs::write(dir.join(format!("p{i:02}.txt")), "alpha draft\n").unwrap();
    }
    std::fs::write(dir.join("c.txt"), "alpha approved\n").unwrap();
    ex(&mut d, &mut app, "search project alpha");
    assert_eq!(search_count(&d), "20 matches in 20 files");
    d.press(&mut app, "<Tab>BETA<A-a>");
    d.frame(&mut app);
    d.press(&mut app, "<A-k><A-r>[<CR>");
    d.frame(&mut app);
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref().is_some_and(|s| s.contains("bad pattern")))
    );
    let panel = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(panel).text().contains("a.txt"));

    // A page change must not turn the fallback excerpts back into targets.
    app.run_lua_source("page", "kawoosh.cmd('search page next')");
    d.frame(&mut app);
    assert!(app.ed.buffer_of(panel).text().contains("p17.txt"));
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "tabnew");
    ex(&mut d, &mut app, "tab goto 1");
    d.frame(&mut app);
    for command in ["search replace one", "search replace all"] {
        app.run_lua_source("replace", &format!("kawoosh.cmd('{command}')"));
        d.frame(&mut app);
        assert!(
            !app.ed
                .buffers
                .values()
                .any(|b| b.path.is_some() && b.modified),
            "{command} changed a file: {}",
            app.ed.message
        );
    }

    // A successful retry authorizes only its own matches.
    app.run_lua_source("query", "kawoosh.cmd('search query')");
    d.frame(&mut app);
    d.press(&mut app, "<C-u>approved<CR>");
    d.frame(&mut app);
    assert_eq!(search_count(&d), "1 match in 1 file");
    d.press(&mut app, "<A-CR>");
    d.frame(&mut app);
    let modified: Vec<_> = app
        .ed
        .buffers
        .values()
        .filter(|b| b.path.is_some() && b.modified)
        .map(|b| (b.name.as_str(), b.text()))
        .collect();
    assert_eq!(modified, [("c.txt", "BETA approved\n".to_string())]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn rerunning_a_filter_after_replacement_recounts_the_source_matches() {
    for (kind, keys) in [("keep", "<A-k>approved"), ("drop", "<A-k><A-k>draft")] {
        for save in [false, true] {
            let (mut d, mut app, dir) = launch(kind);
            let path = dir.join("spec.txt");
            std::fs::write(&path, "REQ-52 approved\nREQ-52 draft\n").unwrap();
            ex(&mut d, &mut app, "search project REQ-52");
            d.press(&mut app, "<Tab>REQ-53<A-a>");
            d.frame(&mut app);
            d.press(&mut app, keys);
            d.press(&mut app, "<CR>");
            d.frame(&mut app);
            assert_eq!(search_count(&d), "1 match in 1 file");
            d.press(&mut app, "<A-CR>");
            d.frame(&mut app);
            let changed = "REQ-53 approved\nREQ-52 draft\n";
            assert_eq!(
                app.ed.buffers[app.ed.buffer_at(&path).unwrap()].text(),
                changed
            );
            if save {
                app.run_lua_source("save", "kawoosh.cmd('write')");
                d.frame(&mut app);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
            }
            d.press(&mut app, "<CR>");
            d.frame(&mut app);
            assert_eq!(
                search_count(&d),
                "0 matches in 0 files",
                "{kind} save={save}"
            );
            drop((d, app));
            kawoosh_systems::fs::remove(&dir).unwrap();
        }
    }
}

#[test]
fn blank_drop_stage_uses_include_and_exclude_as_file_filters() {
    for (field, keys, chosen) in [
        ("include", "<Tab><Tab>", "events.log"),
        ("exclude", "<Tab><Tab><Tab>", "a.txt"),
    ] {
        let (mut d, mut app, dir) = launch(field);
        std::fs::write(dir.join("events.log"), "alpha\n").unwrap();
        ex(&mut d, &mut app, "search project alpha");
        d.press(&mut app, "<Tab>BETA<A-a>");
        d.frame(&mut app);
        d.press(&mut app, &format!("<A-k><A-k>{keys}*.log<CR>"));
        d.frame(&mut app);
        assert_eq!(search_count(&d), "1 match in 1 file");
        d.press(&mut app, "<A-CR>");
        d.frame(&mut app);
        let modified: Vec<_> = app
            .ed
            .buffers
            .values()
            .filter(|b| b.path.is_some() && b.modified)
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(modified, [chosen], "{field}");
        drop((d, app));
        kawoosh_systems::fs::remove(&dir).unwrap();
    }
}

#[test]
fn replace_all_waits_for_the_narrowed_project_search() {
    let (mut d, mut app, dir) = launch("replace-pending");
    let excluded = app.ed.buffer_at(&dir.join("a.txt")).unwrap();
    std::fs::write(dir.join("c.txt"), "ALPHA here\n").unwrap();
    ex(&mut d, &mut app, "search project alpha");
    searched(&mut d, &mut app);
    let panel = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(panel).text().contains("a.txt"));

    d.press(&mut app, "<Tab>changed<Tab>c.txt");
    d.frame(&mut app);
    // Dispatch Enter and Alt-Enter before the next frame can take the
    // worker's answer, even on a machine that finishes the search at once.
    app.jobs_inline = false;
    app.run_lua_source(
        "narrow-and-replace",
        // A case toggle while the search runs is for the next query.
        "kawoosh.cmd('search run'); kawoosh.cmd('search replace all'); kawoosh.cmd('search case')",
    );
    assert_eq!(app.ed.buffers[excluded].text(), "alpha\n");
    app.wait_for_jobs();
    d.frame(&mut app);
    assert!(!app.ed.buffer_of(panel).text().contains("a.txt"));
    d.press(&mut app, "<A-CR>");
    d.frame(&mut app);
    assert!(app.ed.buffer_of(panel).text().contains("ALPHA here"));
    assert!(app.ed.message.contains("Enter to refresh"));
    // Restoring the submitted flags makes those results usable again.
    d.press(&mut app, "<A-c><A-CR>");
    d.frame(&mut app);
    assert!(app.ed.buffer_of(panel).text().contains("changed here"));
    assert_eq!(app.ed.buffers[excluded].text(), "alpha\n");
    assert!(app.ed.message.contains("1 match replaced in 1 file"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_late_project_answer_stays_with_its_originating_tab() {
    let (mut d, mut app, dir) = launch("late-tab-answer");
    app.open_store(Some(&dir.join("state.db")));
    d.frame(&mut app);
    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    app.run_lua_source(
        "defer-search",
        r#"
        local s = kawoosh.search_ui
        s.kind("deferred", { run = function(prev, _, done)
            finish_search = function() done(prev) end
        end })
        s.add()
        s.stages[2].kind = "deferred"
        s.stages[2].find = "submitted"
        s.run(2)
        kawoosh.field_set("search", "find", "draft")
    "#,
    );
    d.frame(&mut app);
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "tabnew");
    let pane = app.layout.focused();
    app.run_lua_source(
        "finish-search",
        "finish_search(); kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    d.frame(&mut app);
    assert_eq!(
        app.layout.focused(),
        pane,
        "a background answer leaves focus alone"
    );
    assert_ne!(shows(&app, pane), "*search*");
    app.run_lua_source(
        "other-tab-query",
        "kawoosh.echo(kawoosh.search_ui.state().stages[1].find)",
    );
    assert_eq!(app.ed.message, "");
    ex(&mut d, &mut app, "tab goto 1");
    d.frame(&mut app);
    app.flush_moments();
    app.run_lua_source(
        "recalled-query",
        r#"
        for _, row in ipairs(kawoosh.memory { kind = "search.project" }) do
            if row.meta.stages[2] then
                kawoosh.echo(row.subject .. "/" .. row.meta.stages[2].find)
            end
        end
    "#,
    );
    assert_eq!(app.ed.message, "needle › deferred submitted/submitted");
    app.run_lua_source(
        "finished-owner",
        r#"
        local s = kawoosh.search_ui.state()
        assert(not s.running and s.stages[2].matches == 1)
        kawoosh.echo(s.stages[1].find)
    "#,
    );
    assert_eq!(app.ed.message, "needle");
    assert!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .text()
            .contains("c.txt")
    );
}

#[test]
fn the_panel_is_one_pane_and_opens_files_where_it_was_asked_from() {
    let (mut d, mut app, _dir) = launch("two");
    let first = app.layout.focused();
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    ex(&mut d, &mut app, "e b.txt");
    let second = app.layout.focused();
    assert_ne!(first, second);
    let before = app.layout.visible_panes().len();

    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    let panel = app.layout.focused();
    assert_eq!(
        app.layout.visible_panes().len(),
        before + 1,
        "the bar and its results are one pane"
    );
    assert_eq!(shows(&app, panel), "*search*");
    assert_eq!(shows(&app, first), "a.txt", "the first pane left alone");
    assert_eq!(
        shows(&app, second),
        "b.txt",
        "the pane asked from left alone"
    );
    // The keys on the bar's field, the pane the results'.
    assert!(app.header_field().is_some(), "the find field has the keys");

    // `:` from the field's normal mode: the command line has the keys,
    // not the field under it.
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert!(find_caret(&mut d, &mut app), "the field draws its caret");
    d.press(&mut app, ":");
    d.frame(&mut app);
    assert!(app.ed.prompt_view().is_some(), "the prompt is open");
    assert!(
        !find_caret(&mut d, &mut app),
        "one caret on the screen: the prompt's"
    );
    d.keys(&mut app, "zz");
    d.frame(&mut app);
    let prompt = app.ed.prompt_view().unwrap();
    assert_eq!(
        app.ed.buffer_of(prompt).text(),
        "zz",
        "typed into the prompt"
    );
    app.run_lua_source("t", r#"kawoosh.echo(kawoosh.field_text("search", "find"))"#);
    assert_eq!(app.ed.message, "needle", "the field untouched");
    // The prompt's own normal mode first, then closed.
    d.press(&mut app, "<Esc><Esc>");
    d.frame(&mut app);
    assert!(app.ed.prompt_view().is_none());
    assert!(app.header_field().is_some(), "back on the field");
    d.press(&mut app, "i");
    d.frame(&mut app);

    // The legend: hidden until `<A-/>` asks for it, the bar growing by
    // its rows and the results giving them up; again, gone. Every
    // pane's legend is so (docs/design/icons.md Decision 6), the bar's
    // the panel's pane's.
    let legend = |app: &mut Kawoosh| app.legend_full(panel);
    let view = |app: &Kawoosh| match app.layout.content(panel) {
        Some(Content::Editor(v)) => v,
        _ => unreachable!(),
    };
    let bar = |app: &Kawoosh| app.header_height(panel, view(app));
    assert!(!legend(&mut app), "hidden at first");
    let short = bar(&app);
    let rows = app.ed.views[view(&app)].rows;
    d.press(&mut app, "<A-/>");
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(legend(&mut app), "<A-/> shows it");
    assert!(bar(&app) > short, "the bar taller: {} > {short}", bar(&app));
    assert!(app.ed.views[view(&app)].rows < rows, "the results shorter");
    d.press(&mut app, "<A-/>");
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!legend(&mut app), "and hides it");
    assert!((bar(&app) - short).abs() < 0.5);

    // `<C-j>` down to the results; the field lets go.
    d.press(&mut app, "<C-j>");
    d.frame(&mut app);
    assert!(app.header_field().is_none());
    assert_eq!(app.layout.focused(), panel);
    // `<C-S-k>` `<C-S-j>` (`pane up` / `pane down`): the bar and the
    // results are two stops inside the one pane; up again, the field it
    // had; up past the bar, the pane leaves only if there is one above.
    d.press(&mut app, "<C-S-k>");
    d.frame(&mut app);
    assert!(app.header_field().is_some(), "up into the bar");
    assert_eq!(app.layout.focused(), panel);
    d.press(&mut app, "<C-S-j>");
    d.frame(&mut app);
    assert!(app.header_field().is_none(), "down into the results");
    assert_eq!(app.layout.focused(), panel);
    d.press(&mut app, "<C-w>k");
    d.frame(&mut app);
    assert!(app.header_field().is_some(), "<C-w>k the same");
    // In insert mode `<C-w>` takes a word back: from the field's normal.
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert!(
        app.header_field().is_some(),
        "one <Esc> is the field's normal mode"
    );
    d.press(&mut app, "<C-w>j");
    d.frame(&mut app);
    assert!(app.header_field().is_none());

    // The match's line, and `<CR>`: c.txt in the second pane, the panel
    // still the results.
    d.press(&mut app, "/needle<CR>");
    d.frame(&mut app);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(
        app.layout.focused(),
        second,
        "opened where it was asked from"
    );
    assert_eq!(shows(&app, second), "c.txt");
    let v = app.focused_view().unwrap();
    let b = app.ed.buffer_of(v);
    assert_eq!(
        b.line_of(app.ed.views[v].sels.primary().head),
        1,
        "at the match"
    );
    assert_eq!(shows(&app, first), "a.txt");
    assert_eq!(shows(&app, panel), "*search*", "the panel stays");

    // Asked again from the first pane: the same panel, the bar's field
    // with the keys, and `<CR>` now opens in the first.
    app.layout.focus(first);
    ex(&mut d, &mut app, "search project");
    assert_eq!(
        app.layout.focused(),
        panel,
        "the panel on show, not another"
    );
    assert_eq!(app.layout.visible_panes().len(), before + 1);
    assert!(app.header_field().is_some());
    d.press(&mut app, "<Esc><Esc>");
    d.frame(&mut app);
    assert!(
        app.header_field().is_none(),
        "<Esc> in normal mode hands the keys down"
    );
    d.press(&mut app, "gg/needle<CR>");
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), first);
    assert_eq!(shows(&app, first), "c.txt");
    assert_eq!(shows(&app, second), "c.txt");

    // `<C-v>`: a column of its own beside the panel.
    app.layout.focus(panel);
    d.frame(&mut app);
    let n = app.layout.visible_panes().len();
    d.press(&mut app, "<C-v>");
    d.frame(&mut app);
    assert_eq!(app.layout.visible_panes().len(), n + 1);
    assert_eq!(shows(&app, app.layout.focused()), "c.txt");
    assert_eq!(shows(&app, panel), "*search*");

    // `<C-c>` in the bar closes the panel; the keys go back.
    app.layout.focus(panel);
    ex(&mut d, &mut app, "search project");
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);
    assert!(
        !app.layout.visible_panes().contains(&panel),
        "the panel closed"
    );
}

/// The bar is the fewest rows that hold it (asked 2026-10-02: "compress
/// navigation inside a search panel again"): the pattern with its
/// toggles and count, the globs with the way to the keys — two rows of
/// its fields' height; the stages' row only once there is a second
/// stage to walk to. It was three, the third a lone chip saying the
/// pattern again.
#[test]
fn the_bar_is_two_rows_until_there_are_stages_to_walk() {
    let (mut d, mut app, _dir) = launch("rows");
    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    d.frame(&mut app);
    let panel = app.layout.focused();
    let view = match app.layout.content(panel) {
        Some(Content::Editor(v)) => v,
        other => panic!("{other:?}"),
    };
    let nodes = d.core.nodes();
    // The find field's line: a row as tall as the bar's every row.
    let field = nodes
        .iter()
        .find(|n| n.label.as_deref() == Some("field:lua:search/find"))
        .expect("the find field")
        .rect
        .h;
    let one = app.header_height(panel, view);
    assert!(
        one < 3.0 * field,
        "two rows and their padding: {one} px for fields of {field}"
    );
    assert!(
        !nodes.iter().any(|n| n.text.as_deref() == Some("needle  1")),
        "no lone stage chip"
    );
    // A second stage: its row under the globs, the stages on it.
    d.press(&mut app, "<A-a>");
    d.frame(&mut app);
    d.frame(&mut app);
    let two = app.header_height(panel, view);
    assert!(two >= one + field, "the stages' row: {two} after {one}");
    let nodes = d.core.nodes();
    let texts: Vec<&str> = nodes.iter().filter_map(|n| n.text.as_deref()).collect();
    assert!(texts.contains(&"needle  1"), "the first stage: {texts:?}");
    assert!(texts.contains(&"in …"), "the new one: {texts:?}");
}

/// A session brings the panel back as the search, not a scratch: the
/// bar over `*search*` where it was, the workspace's last search back
/// in its fields and run again, so the results are as the files are
/// now.
#[test]
fn a_session_brings_the_panel_back_with_its_search() {
    let (mut d, mut app, dir) = launch("session");
    let db = dir.join("state.db");
    app.open_store(Some(&db));
    d.frame(&mut app);
    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    // A change the next run finds: the results are run again, not kept.
    std::fs::write(dir.join("b.txt"), "beta needle\n").unwrap();
    d.press(&mut app, "<C-j>");
    ex(&mut d, &mut app, "qa");
    assert!(app.quit);
    drop(app);

    let mut d = Drive::new(1200.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.open_store(Some(&db));
    app.set_cwd(&dir);
    assert!(app.restore_session());
    searched(&mut d, &mut app);
    let panel = app
        .layout
        .visible_panes()
        .into_iter()
        .find(|p| shows(&app, *p) == "*search*")
        .expect("the panel is back");
    let v = match app.layout.content(panel) {
        Some(Content::Editor(v)) => v,
        _ => unreachable!(),
    };
    assert!(
        app.ed.is_multi(app.ed.views[v].buffer),
        "a multibuffer, not a scratch"
    );
    assert_eq!(
        app.header_of(v).map(|h| h.view.as_str()),
        Some("search"),
        "the bar over it"
    );
    let text = app.ed.buffer_of(v).text();
    assert!(text.contains("b.txt"), "run again: {text}");
    assert_eq!(
        app.ed
            .buffers
            .values()
            .filter(|b| b.name == "*search*")
            .count(),
        1,
        "the stand-in gave way"
    );
    app.run_lua_source("t", r#"kawoosh.echo(kawoosh.field_text("search", "find"))"#);
    assert_eq!(app.ed.message, "needle", "the search back in the bar");
    // No field focused since launch: `<C-S-k>` from the results goes up
    // to the one the header names, `find`.
    app.layout.focus(panel);
    d.frame(&mut app);
    assert!(app.header_field().is_none(), "the keys on the results");
    d.press(&mut app, "<C-S-k>");
    d.frame(&mut app);
    let f = app
        .header_field()
        .expect("up into the bar after a relaunch");
    assert_eq!(app.ed.field_name(f), Some("lua:search/find"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A file opened from the results and closed is the results' still
/// (asked 2026-10-03: "when i open multibuffer and then go to result
/// and then i close a buffer result point to it becomes gray. how about
/// buffer would not close but stays open by multibuffer?"). The
/// multibuffer holds it as a pane does: `:bd` takes it out of `:ls` and
/// the pane, and it is borrowed again — its excerpt live, `<CR>` the
/// same buffer — until the last multibuffer showing it goes.
#[test]
fn a_file_closed_while_the_results_show_it_stays_theirs() {
    let (mut d, mut app, _dir) = launch("hold");
    let first = app.layout.focused();
    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    let panel = app.layout.focused();
    let results = match app.layout.content(panel) {
        Some(Content::Editor(v)) => app.ed.views[v].buffer,
        other => panic!("{other:?}"),
    };
    d.press(&mut app, "<Esc><Esc>");
    d.frame(&mut app);
    d.press(&mut app, "gg/needle<CR>");
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(shows(&app, first), "c.txt");
    let c = app.ed.buffer_of(app.focused_view().unwrap()).path.clone();
    let c = app.ed.buffer_at(c.as_deref().unwrap()).unwrap();
    assert!(app.ed.listed_buffers().contains(&c), "shown, listed");

    ex(&mut d, &mut app, "bd");
    assert_eq!(shows(&app, first), "a.txt", "the pane went back");
    assert!(app.ed.buffers.contains_key(c), "the results still hold it");
    assert!(
        !app.ed.listed_buffers().contains(&c),
        "out of :ls, as one only the search opened"
    );
    assert!(app.ed.multi_holds(c), "its excerpt live, not washed");
    // The match's line maps into it, and an edit there is taken.
    let at = app
        .ed
        .multi_offset(results, c, "one\n".len())
        .expect("the excerpt maps into the file");
    assert_eq!(app.ed.multi_refuses(results, &[(at..at, "x")]), None);

    // `<CR>` from the results again: the same buffer, not a fresh read.
    app.layout.focus(panel);
    d.frame(&mut app);
    d.press(&mut app, "gg/needle<CR>");
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, c);
    ex(&mut d, &mut app, "bd");
    assert!(app.ed.buffers.contains_key(c));

    // The results closed: nothing holds it, and it goes with them.
    app.layout.focus(panel);
    d.frame(&mut app);
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "bd");
    assert!(!app.ed.buffers.contains_key(results), "the results closed");
    d.frame(&mut app);
    assert!(
        !app.ed.buffers.contains_key(c),
        "closed with the last multibuffer that held it"
    );
}

#[test]
fn broad_results_page_through_files_and_replace_across_pages() {
    let (mut d, mut app, dir) = launch("result-pages");
    for i in 0..40 {
        std::fs::write(dir.join(format!("p{i:02}.txt")), "NEEDLE\n").unwrap();
    }
    ex(&mut d, &mut app, "search project needle");
    searched(&mut d, &mut app);
    let results = |app: &Kawoosh| {
        app.ed
            .buffers
            .values()
            .find(|b| b.name == "*search*")
            .unwrap()
            .text()
    };
    assert!(results(&app).contains("p00.txt"));
    assert!(!results(&app).contains("p39.txt"));
    // A case toggle for the next search doesn't change the results
    // already shown, including the pages we haven't seen yet.
    d.press(&mut app, "<A-c>");
    app.run_lua_source("next-page", "kawoosh.cmd('search page next')");
    d.frame(&mut app);
    assert!(results(&app).contains("p20.txt"));
    assert!(!results(&app).contains("p00.txt"));
    app.run_lua_source(
        "replace-all-pages",
        "kawoosh.field_set('search', 'replace', 'changed')",
    );
    d.frame(&mut app);
    app.run_lua_source("replace", "kawoosh.search_ui.replace(false)");
    d.frame(&mut app);
    assert!(app.ed.message.contains("Enter to refresh"));
    assert!(results(&app).contains("NEEDLE"));
    d.press(&mut app, "<A-c><A-CR>");
    for _ in 0..5 {
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    for i in 0..40 {
        let id = app.ed.buffer_at(&dir.join(format!("p{i:02}.txt"))).unwrap();
        assert_eq!(app.ed.buffers[id].text(), "changed\n");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn hints_keep_search_input_literal_and_explain_replace_scope() {
    let (mut d, mut app, dir) = launch("key-hints");
    ex(&mut d, &mut app, "set keys.hints");
    ex(&mut d, &mut app, "search project");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    d.press(&mut app, "?");
    let field = app.header_field().unwrap();
    assert_eq!(app.ed.buffer_of(field).text(), "?");
    d.press(&mut app, "<A-/>");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("replace all in bar, one in results"))
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn corrected_concealed_project_search_is_never_recalled() {
    let (mut d, mut app, dir) = launch("concealed");
    let db = dir.join("state.db");
    app.open_store(Some(&db));
    d.frame(&mut app);
    d.press(&mut app, ":search project ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "needleX", true);
    d.press(&mut app, "<BS><CR>");
    searched(&mut d, &mut app);
    assert!(app.ed.search.as_ref().unwrap().secret);
    d.press(&mut app, "<C-j>n");
    d.frame(&mut app);
    assert!(!app.ed.message.contains("needle"));
    assert!(!app.notes.render_log().contains("needle"));
    app.flush_moments();
    let check = r#"kawoosh.echo(tostring(#kawoosh.memory {kind="search.project"}))"#;
    app.run_lua_source("private-search", check);
    assert_eq!(app.ed.message, "0");
    drop(app);
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    let mut d = Drive::new(960., 540.);
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    app.open_store(Some(&db));
    d.frame(&mut app);
    app.run_lua_source("reopened-search", check);
    assert_eq!(app.ed.message, "0");
    std::fs::remove_dir_all(dir).ok();
}

fn assert_no_private_search(app: &mut Kawoosh) {
    app.flush_moments();
    app.run_lua_source(
        "private-search",
        r#"kawoosh.echo(tostring(#kawoosh.memory {kind="search.project"}))"#,
    );
    assert_eq!(app.ed.message, "0");
}

#[test]
fn concealed_paste_in_find_is_not_remembered() {
    let (mut d, mut app, dir) = launch("private-find");
    app.open_store(Some(&dir.join("state.db")));
    ex(&mut d, &mut app, "search project");
    let field = app.header_field().unwrap();
    app.ed.paste_text_marked(field, "needleX", true);
    d.press(&mut app, "<BS><CR>");
    searched(&mut d, &mut app);
    assert_no_private_search(&mut app);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn deleting_a_private_search_field_keeps_the_register_secret() {
    let (mut d, mut app, dir) = launch("private-erase");
    app.open_store(Some(&dir.join("state.db")));
    d.press(&mut app, ":search project ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "needle", true);
    d.press(&mut app, "<CR>");
    searched(&mut d, &mut app);
    assert!(app.ed.buffer_of(app.header_field().unwrap()).private);
    d.press(&mut app, "<Esc>0d$");
    let moment = app.ed.memory.head().unwrap();
    assert_eq!(moment.text, "needle");
    assert!(moment.secret);
    assert_no_private_search(&mut app);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn visual_search_of_private_build_output_is_not_remembered() {
    let (mut d, mut app, dir) = launch("private-seed");
    app.open_store(Some(&dir.join("state.db")));
    d.press(&mut app, ":compile echo ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "needle", true);
    d.press(&mut app, "<CR>");
    for _ in 0..300 {
        d.frame(&mut app);
        if !app.compile.running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
    d.press(&mut app, "ggjj0viw<Space>ss<CR>");
    searched(&mut d, &mut app);
    assert_no_private_search(&mut app);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn register_puts_in_find_remain_private() {
    for keys in ["<Esc>p", "foo<Esc>0viwP"] {
        let (mut d, mut app, dir) = launch("private-put");
        app.open_store(Some(&dir.join("state.db")));
        d.press(
            &mut app,
            ":set -clipboard.system<CR>:mask private on<CR>yiw:mask private off<CR>",
        );
        assert!(app.ed.memory.head().unwrap().secret);
        ex(&mut d, &mut app, "search project");
        d.press(&mut app, keys);
        let field = app.ed.buffer_of(app.header_field().unwrap());
        assert_eq!(field.text(), "alpha");
        assert!(field.private);
        d.press(&mut app, "<CR>");
        for _ in 0..10 {
            d.frame(&mut app);
        }
        assert_no_private_search(&mut app);
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn resetting_find_drops_private_undo() {
    let (mut d, mut app, dir) = launch("private-reset");
    ex(&mut d, &mut app, "search project");
    let field = app.header_field().unwrap();
    app.ed.paste_text_marked(field, "needle", true);
    d.press(&mut app, "<Esc>A!<Esc><A-x><Esc>u");
    assert_eq!(app.ed.buffer_of(field).text(), "");
    assert!(!app.ed.buffer_of(field).private);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_late_find_paste_cannot_land_in_the_source() {
    let (mut d, mut app, dir) = launch("private-late");
    let source = app.focused_view().unwrap();
    ex(&mut d, &mut app, "search project");
    app.menu_edit("paste");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<C-c>");
    assert!(app.header_field().is_none());
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "late".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(source).text(), "alpha\n");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_late_find_paste_cannot_land_in_a_new_search_stage() {
    let (mut d, mut app, dir) = launch("private-next-stage");
    ex(&mut d, &mut app, "search project");
    app.menu_edit("paste");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<A-a>");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "late".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(app.header_field().unwrap()).text(), "");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_explicit_second_paste_survives_a_cancelled_find_request() {
    for close in [false, true] {
        let (mut d, mut app, _) = launch("paste-again");
        ex(&mut d, &mut app, "search project");
        app.menu_edit("paste");
        d.frame(&mut app);
        assert!(d.core.awaiting_paste());
        d.press(&mut app, if close { "<C-c>i" } else { "<A-a>" });
        app.menu_edit("paste");
        d.frame(&mut app);
        let v = app.keyed_view().unwrap();
        let before = app.ed.buffer_of(v).text();
        d.input(
            &mut app,
            kui_native::InputEvent::Paste {
                text: "late".into(),
                marks: kui_native::ClipboardMarks::SECRET,
            },
        );
        d.frame(&mut app);
        d.frame(&mut app);
        assert_eq!(app.ed.buffer_of(v).text(), before);
        assert!(d.core.awaiting_paste());
        d.input(
            &mut app,
            kui_native::InputEvent::Paste {
                text: "fresh".into(),
                marks: Default::default(),
            },
        );
        d.frame(&mut app);
        assert_eq!(app.ed.buffer_of(v).text(), format!("fresh{before}"));
        assert!(!d.core.awaiting_paste());
    }
}
