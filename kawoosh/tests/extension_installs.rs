//! Extension offers through real settings, statusline clicks, a live log and toasts.
mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_editor::{Layer, Setting};

fn launch() -> (Drive, Kawoosh) {
    let mut d = Drive::new(900., 600.);
    let mut app = Kawoosh::new("t", "hello");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    (d, app)
}

fn lua(d: &mut Drive, app: &mut Kawoosh, code: &str) {
    app.run_lua_source("debugtools", code);
    d.frame(app);
    d.frame(app);
}

const OFFER: &str = r#"
    kawoosh.setting("debugtools.install", { installer = "install" })
    i = kawoosh.installer
    spec = { label = "Dbg", title = "Install debugger", run = function(token)
        previous, active = active, token
        i.log(token, "starting")
        i.progress(token, 25, "fetching")
    end }
    i.offer("debugtools.install", spec)
"#;

fn click(d: &mut Drive, app: &mut Kawoosh, key: &str) {
    let r = d
        .rect(key)
        .or_else(|| {
            d.core
                .nodes()
                .iter()
                .find(|n| n.text.as_deref() == Some(key))
                .map(|n| n.rect)
        })
        .unwrap_or_else(|| panic!("missing {key}: {}", app.ed.message));
    d.click(app, r.x + r.w / 2., r.y + r.h / 2.);
    d.frame(app);
}

#[test]
fn the_shared_ring_opens_a_live_log_and_retry_gets_a_new_attempt() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, OFFER);
    let view = app.focused_view();
    click(&mut d, &mut app, "installer run debugtools.install 1");
    assert_eq!(view, app.focused_view());
    let tree = d.core.access_tree();
    let ring = tree
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("Install debugger · fetching · Open live log"))
        .unwrap();
    assert_eq!(ring.number, Some(25.));
    click(&mut d, &mut app, "installer logs debugtools.install");
    let log = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(log).read_only);
    assert!(app.ed.buffer_of(log).text().contains("fetching 25%"));
    lua(
        &mut d,
        &mut app,
        "i.progress(active, 80, 'fetching'); i.log(active, 'verifying')",
    );
    let text = app.ed.buffer_of(log).text();
    assert!(
        !text.contains("25%") && text.contains("80%") && text.contains("verifying"),
        "{text}"
    );
    lua(&mut d, &mut app, "i.finish(active, 'bad archive')");
    assert!(app.ed.buffer_of(log).text().contains("bad archive"));
    assert!(d.rect("installer logs debugtools.install").is_none());
    click(&mut d, &mut app, "Retry");
    lua(
        &mut d,
        &mut app,
        "i.finish(previous, 'late failure'); i.log(previous, 'stale')",
    );
    assert!(d.rect("installer logs debugtools.install").is_some());
    lua(
        &mut d,
        &mut app,
        "i.finish(active); i.offer('debugtools.install', spec)",
    );
    let text = app.ed.buffer_of(log).text();
    assert_eq!(text.matches("starting").count(), 2);
    assert!(!text.contains("late failure") && !text.contains("stale") && text.contains("Finished"));
    assert!(d.rect("installer logs debugtools.install").is_none());
    assert!(
        d.core
            .nodes()
            .iter()
            .all(|n| n.text.as_deref() != Some("Dbg"))
    );
    assert!(d.warnings().is_empty(), "{:?}", d.warnings());
}

#[test]
fn dismissal_survives_restart_is_versioned_and_can_be_restored() {
    let temp = tempfile::tempdir().unwrap();
    let open = || {
        let (mut d, mut app) = launch();
        app.open_store(Some(&temp.path().join("state.db")));
        lua(&mut d, &mut app, OFFER);
        (d, app)
    };
    let key = "installer run debugtools.install 1";
    {
        let (mut d, mut app) = open();
        let r = d.rect(key).unwrap();
        d.move_to(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
        assert_eq!(d.rect(key), Some(r));
        click(&mut d, &mut app, "dismiss");
        assert!(d.rect(key).is_none());
    }
    let (mut d, mut app) = open();
    assert!(d.rect(key).is_none());
    lua(
        &mut d,
        &mut app,
        "spec.version = '2'; i.offer('debugtools.install', spec)",
    );
    assert!(d.rect("installer run debugtools.install 2").is_some());
    lua(
        &mut d,
        &mut app,
        "spec.version = nil; i.offer('debugtools.install', spec)",
    );
    assert!(d.rect("installer run debugtools.install 3").is_none());
    app.shell_command("suggestions reset", &[], None);
    d.frame(&mut app);
    assert!(d.rect("installer run debugtools.install 3").is_some());
    lua(&mut d, &mut app, "i.offer('debugtools.install', nil)");
    assert!(d.rect("installer run debugtools.install 3").is_none());
}

#[test]
fn auto_respects_project_suppression_and_never_loops_on_errors() {
    let (mut d, mut app) = launch();
    let path = "debugtools.update";
    let src = r#"
        kawoosh.setting("debugtools.update", { installer = "update" })
        kawoosh.installer.offer("debugtools.update", {label = "Dbg", run = function()
            error("unavailable")
        end})
    "#;
    lua(&mut d, &mut app, src);
    assert!(d.rect("installer run debugtools.update 1").is_none());
    app.ed
        .settings
        .set(Layer::Project, path, Setting::Str("never".into()));
    app.ed
        .settings
        .set(Layer::User, path, Setting::Str("auto".into()));
    d.frame(&mut app);
    assert!(
        app.notes
            .shown
            .iter()
            .all(|n| !n.text.contains("unavailable"))
    );
    app.ed.settings.unset(Layer::Project, path);
    d.frame(&mut app);
    lua(&mut d, &mut app, src);
    assert!(
        app.notes
            .shown
            .iter()
            .any(|n| n.text.contains("unavailable"))
    );
    assert!(d.rect("installer run debugtools.update 2").is_some());
    click(&mut d, &mut app, "Open log");
    let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert_eq!(text.matches("Failed:").count(), 1, "{text}");
}

#[cfg(unix)]
#[test]
fn a_relative_installer_directory_stays_with_the_original_project() {
    let (mut d, mut app) = launch();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    for dir in [&a, &b] {
        std::fs::create_dir(dir.path().join("tools")).unwrap();
    }
    app.set_cwd(a.path());
    lua(
        &mut d,
        &mut app,
        r#"
        kawoosh.setting("debugtools.install", { installer = "install" })
        kawoosh.installer.offer("debugtools.install", {
            label = "Dbg", cwd = "./tools",
            cmd = { "/bin/sh", "-c", "echo run >> attempts; exit 7" },
        })
    "#,
    );
    click(&mut d, &mut app, "installer run debugtools.install 1");
    app.wait_for_jobs();
    d.frame(&mut app);
    app.set_cwd(b.path());
    d.frame(&mut app);
    click(&mut d, &mut app, "Retry");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(a.path().join("tools/attempts")).unwrap(),
        "run\nrun\n"
    );
    assert!(!b.path().join("tools/attempts").exists());
}

#[cfg(unix)]
#[test]
fn background_command_streams_both_outputs_and_reports_exit_status() {
    let (mut d, mut app) = launch();
    let panes = app.layout.all_panes().len();
    lua(
        &mut d,
        &mut app,
        r#"
        kawoosh.setting("debugtools.install", { installer = "install" })
        local cmd = { "/bin/sh", "-c", "echo $LABEL; echo failed >&2; exit 7" }
        local env = { LABEL = "starting" }
        kawoosh.installer.offer("debugtools.install", { label = "Dbg", cmd = cmd, env = env })
        cmd[3], env.LABEL = "exit 0", "changed"
    "#,
    );
    click(&mut d, &mut app, "installer run debugtools.install 1");
    app.wait_for_jobs();
    d.frame(&mut app);
    assert_eq!(app.layout.all_panes().len(), panes);
    click(&mut d, &mut app, "Open log");
    let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(
        text.contains("starting") && text.contains("failed") && text.contains("code 7"),
        "{text}"
    );
}

#[test]
fn retry_keeps_the_original_work_across_same_version_publications() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, OFFER);
    click(&mut d, &mut app, "installer run debugtools.install 1");
    lua(
        &mut d,
        &mut app,
        r#"
        i.finish(active, "failed")
        spec.title = "Another command"
        spec.run = function(token) i.finish(token, "wrong command") end
        i.offer("debugtools.install", spec)
    "#,
    );
    click(&mut d, &mut app, "Retry");
    assert!(d.rect("installer logs debugtools.install").is_some());
    click(&mut d, &mut app, "installer logs debugtools.install");
    let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert_eq!(text.matches("starting").count(), 2);
    assert!(!text.contains("Another command"));
}

#[test]
fn replacing_an_offer_invalidates_old_actions_and_reload_removes_it() {
    let (mut d, mut app) = launch();
    let temp = tempfile::tempdir().unwrap();
    let init = temp.path().join("init.lua");
    std::fs::write(&init, OFFER).unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    click(&mut d, &mut app, "installer run debugtools.install 1");
    lua(
        &mut d,
        &mut app,
        "i.finish(active, 'failed'); spec.version = '2'; i.offer('debugtools.install', spec)",
    );
    click(&mut d, &mut app, "Retry");
    assert!(d.rect("installer run debugtools.install 3").is_some());
    assert!(d.rect("installer logs debugtools.install").is_none());
    std::fs::write(&init, "").unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    assert!(d.rect("installer run debugtools.install 3").is_none());
}

#[test]
fn withdrawing_an_active_offer_keeps_the_spinner_and_its_log() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, OFFER);
    click(&mut d, &mut app, "installer run debugtools.install 1");
    lua(
        &mut d,
        &mut app,
        "i.offer('debugtools.install', nil); i.progress(active, nil, 'verifying')",
    );
    click(&mut d, &mut app, "installer logs debugtools.install");
    lua(&mut d, &mut app, "i.finish(active, 'bad signature')");
    let log = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(log.contains("verifying") && log.contains("bad signature"));
    assert!(d.rect("installer logs debugtools.install").is_none());
    let note = app
        .notes
        .shown
        .iter()
        .find(|n| n.text.contains("bad signature"))
        .unwrap();
    assert_eq!(note.actions.len(), 1);
    assert!(!note.waits());
    assert_eq!(note.actions[0].label, "Open log");
}

#[test]
fn offers_require_an_extension_policy_and_can_be_placed_by_path() {
    let (mut d, mut app) = launch();
    lua(
        &mut d,
        &mut app,
        r#"
        local i = kawoosh.installer
        local spec = { label = "Dbg", run = function(token) i.finish(token) end }
        assert(not pcall(i.offer, "debugtools.install", spec))
        assert(not pcall(i.offer, "lsp.install", spec))
        kawoosh.setting("debugtools.install", { installer = "install" })
        assert(not pcall(i.offer, "debugtools.install", { label = "Dbg", cmd = "echo" }))
        kawoosh.opt("statusline.layout", {"mode", "gap", "debugtools.install", "position"})
        i.offer("debugtools.install", spec)
    "#,
    );
    click(&mut d, &mut app, "installer run debugtools.install 1");
    assert!(d.rect("installer logs debugtools.install").is_none());
    assert!(
        d.core
            .nodes()
            .iter()
            .all(|n| n.text.as_deref() != Some("Dbg"))
    );
}

// Deliberately share a version. The tool ID must distinguish the offers.
const TOOLS: &str = r#"
    i = kawoosh.installer
    policy = "debugtools.install"
    kawoosh.setting(policy, { installer = "install" })
    tokens = {}
    function offer(id, version)
        i.offer(policy, { id = id, label = id:upper(), version = version, run = function(token)
            tokens[id] = token
            i.log(token, "starting " .. id)
            i.progress(token, id == "gdb" and 20 or 75, "fetching")
        end })
    end
    offer("gdb", "1")
    offer("lldb", "1")
"#;

#[test]
fn independent_attempts_share_one_policy_and_one_layout_slot() {
    let (mut d, mut app) = launch();
    lua(
        &mut d,
        &mut app,
        "kawoosh.opt('statusline.layout', {'mode', 'gap', 'debugtools.install'})",
    );
    lua(&mut d, &mut app, TOOLS);
    click(&mut d, &mut app, "installer run debugtools.install:gdb 1");
    click(&mut d, &mut app, "installer run debugtools.install:lldb 2");
    let tree = d.core.access_tree();
    for (label, pct) in [("GDB", 20.), ("LLDB", 75.)] {
        let help = format!("Install {label} 1 · fetching · Open live log");
        let ring = tree
            .nodes
            .iter()
            .find(|n| n.name.as_deref() == Some(&help))
            .unwrap();
        assert_eq!(ring.number, Some(pct));
    }
    click(&mut d, &mut app, "installer logs debugtools.install:gdb");
    let gdb = app.ed.views[app.focused_view().unwrap()].buffer;
    click(&mut d, &mut app, "installer logs debugtools.install:lldb");
    let lldb = app.ed.views[app.focused_view().unwrap()].buffer;
    assert_ne!(gdb, lldb);
    lua(
        &mut d,
        &mut app,
        "i.finish(tokens.gdb, 'bad archive'); i.progress(tokens.lldb, 85)",
    );
    click(&mut d, &mut app, "Retry");
    assert!(d.rect("installer logs debugtools.install:gdb").is_some());
    assert!(d.rect("installer logs debugtools.install:lldb").is_some());
    lua(
        &mut d,
        &mut app,
        "i.finish(tokens.gdb); i.finish(tokens.lldb)",
    );
    let first = app.ed.buffers[gdb].text();
    let second = app.ed.buffers[lldb].text();
    assert_eq!(first.matches("starting gdb").count(), 2, "{first}");
    assert!(
        !first.contains("starting lldb") && !first.contains("85%"),
        "{first}"
    );
    assert_eq!(second.matches("starting lldb").count(), 1, "{second}");
    assert!(
        second.contains("85%") && !second.contains("bad archive"),
        "{second}"
    );
    assert!(d.warnings().is_empty(), "{:?}", d.warnings());
}

#[test]
fn tool_dismissals_are_independent_across_versions_restarts_and_memory() {
    let temp = tempfile::tempdir().unwrap();
    let open = || {
        let (mut d, mut app) = launch();
        app.open_store(Some(&temp.path().join("state.db")));
        lua(&mut d, &mut app, TOOLS);
        (d, app)
    };
    let gdb = "installer run debugtools.install:gdb 1";
    let lldb = "installer run debugtools.install:lldb 2";
    {
        let (mut d, mut app) = open();
        let r = d.rect(gdb).unwrap();
        d.move_to(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
        click(&mut d, &mut app, "dismiss");
        assert!(d.rect(gdb).is_none());
        assert!(d.rect(lldb).is_some());
    }
    let (mut d, mut app) = open();
    assert!(d.rect(gdb).is_none());
    assert!(d.rect(lldb).is_some());
    lua(&mut d, &mut app, "offer('gdb', '2')");
    assert!(d.rect("installer run debugtools.install:gdb 3").is_some());
    lua(&mut d, &mut app, "offer('gdb', '1')");
    assert!(d.rect("installer run debugtools.install:gdb 4").is_none());
    app.shell_command("memory dismissed", &[], None);
    d.frame(&mut app);
    d.land(&mut app);
    let restore = d.key_named("Restore gdb · debugtools.install · 1").unwrap();
    let r = d.rect_of(restore).unwrap();
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    d.frame(&mut app);
    assert!(d.rect("installer run debugtools.install:gdb 4").is_some());
    assert!(d.rect(lldb).is_some());
}

#[test]
fn tool_withdrawal_and_policy_changes_only_start_eligible_offers() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, TOOLS);
    lua(
        &mut d,
        &mut app,
        r#"
        for _, id in ipairs({"", "tool name", "a:b", "a@b", "a\nb"}) do
            assert(not pcall(offer, id, "1"))
        end
        i.withdraw(policy, "gdb")
        kawoosh.opt(policy, "auto")
    "#,
    );
    assert!(d.rect("installer logs debugtools.install:gdb").is_none());
    assert!(d.rect("installer logs debugtools.install:lldb").is_some());
    lua(&mut d, &mut app, "offer('gdb', '1'); i.finish(tokens.lldb)");
    assert!(d.rect("installer logs debugtools.install:gdb").is_some());
    assert!(d.rect("installer logs debugtools.install:lldb").is_none());
    lua(&mut d, &mut app, "i.finish(tokens.gdb)");
    assert!(d.rect("installer logs debugtools.install:gdb").is_none());
}

#[test]
fn explicit_tool_layout_wins_over_family_and_rest_without_duplicates() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, TOOLS);
    lua(
        &mut d,
        &mut app,
        r#"
        kawoosh.opt("statusline.layout", { "...", "debugtools.install:lldb", "gap", "debugtools.install" })
    "#,
    );
    let gdb = d.rect("installer run debugtools.install:gdb 1").unwrap();
    let lldb = d.rect("installer run debugtools.install:lldb 2").unwrap();
    assert!(lldb.x < gdb.x);
    for label in ["GDB", "LLDB"] {
        assert_eq!(
            d.core
                .nodes()
                .iter()
                .filter(|n| n.text.as_deref() == Some(label))
                .count(),
            1
        );
    }
}

#[test]
fn auto_rechecks_the_policy_after_each_callback() {
    let (mut d, mut app) = launch();
    lua(
        &mut d,
        &mut app,
        r#"
        local policy = "debugtools.install"
        local i = kawoosh.installer
        kawoosh.setting(policy, { installer = "install" })
        kawoosh.opt(policy, "auto")
        i.offer(policy, {id="a", label="A", run=function(token)
            kawoosh.opt(policy, "ask")
            i.finish(token)
        end})
        i.offer(policy, {id="b", label="B", run=function() end})
    "#,
    );
    assert!(d.rect("installer run debugtools.install:b 2").is_some());
    click(&mut d, &mut app, "installer run debugtools.install:b 2");
    assert!(d.rect("installer logs debugtools.install:b").is_some());
}

#[test]
fn a_republished_offer_survives_the_old_attempt_finishing() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, OFFER);
    click(&mut d, &mut app, "installer run debugtools.install 1");
    lua(
        &mut d,
        &mut app,
        r#"
        i.withdraw('debugtools.install')
        i.offer('debugtools.install', spec)
        i.finish(active)
    "#,
    );
    assert!(d.rect("installer run debugtools.install 3").is_some());
}

#[test]
fn never_hides_offers_but_keeps_explicit_extension_commands() {
    let (mut d, mut app) = launch();
    app.ed.settings.set(
        Layer::User,
        "installer.default",
        Setting::Str("never".into()),
    );
    lua(&mut d, &mut app, OFFER);
    assert!(d.rect("installer run debugtools.install 1").is_none());
    app.shell_command("installer run", &["debugtools.install".into()], None);
    d.frame(&mut app);
    assert!(d.rect("installer logs debugtools.install").is_some());
}

#[test]
fn queued_install_runs_the_callback_published_at_that_point() {
    let (mut d, mut app) = launch();
    lua(
        &mut d,
        &mut app,
        r#"
        local path, i = "debugtools.install", kawoosh.installer
        kawoosh.setting(path, { installer = "install" })
        kawoosh.opt(path, "auto")
        local function offer(version)
            i.offer(path, { label = "Dbg", version = version, run = function(token)
                i.log(token, "ran " .. version)
                i.finish(token)
            end })
        end
        offer("v1")
        kawoosh.run("installer run " .. path)
        offer("v2")
    "#,
    );
    app.shell_command("installer logs", &["debugtools.install".into()], None);
    let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(text.contains("ran v1"), "{text}");
    assert_eq!(text.matches("ran v2").count(), 1, "{text}");
}

#[test]
fn saving_init_keeps_attempts_and_prunes_missing_tools() {
    let (mut d, mut app) = launch();
    let temp = tempfile::tempdir().unwrap();
    let init = temp.path().join("init.lua");
    let code = r#"
        local path, i = "debugtools.install", kawoosh.installer
        kawoosh.setting(path, { installer = "install" })
        kawoosh.opt(path, "auto")
        local function offer(id)
            i.offer(path, { id = id, label = id, run = function(token)
                runs = (runs or 0) + 1
                if id == "busy" then active = token
                elseif id == "broken" then i.finish(token, "offline")
                else i.finish(token) end
            end })
        end
        offer("done")
        offer("broken")
        offer("busy")
    "#;
    std::fs::write(&init, format!("{code}\noffer('removed')")).unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    std::fs::write(&init, format!("{code}\n-- saved")).unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    lua(&mut d, &mut app, "kawoosh.installer.finish(active)");
    app.run_lua_source("count", "kawoosh.echo(tostring(runs))");
    assert_eq!(app.ed.message, "4");
    assert!(d.rect("installer logs debugtools.install:busy").is_none());
    std::fs::write(&init, format!("{code}\noffer('removed')")).unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    app.run_lua_source("count", "kawoosh.echo(tostring(runs))");
    assert_eq!(app.ed.message, "5");
}

#[test]
fn removing_an_init_offer_keeps_the_plugins_other_tools() {
    let (mut d, mut app) = launch();
    lua(&mut d, &mut app, OFFER);
    let temp = tempfile::tempdir().unwrap();
    let init = temp.path().join("init.lua");
    std::fs::write(
        &init,
        r#"
        i.offer("debugtools.install", { id = "personal", label = "Personal",
            run = function(token) removed_ran = true i.finish(token) end })
        kawoosh.on_settings(function()
            if kawoosh.opt("tabstop") ~= 13 then return end
            return i.offer("debugtools.install", { id = "hook", label = "Hook",
                run = function(token) removed_hook = true i.finish(token) end })
        end)
        return i.offer("debugtools.install", { id = "tail", label = "Tail",
            run = function(token) removed_tail = true i.finish(token) end })
    "#,
    )
    .unwrap();
    app.run_init(&init);
    d.frame(&mut app);
    assert!(
        d.rect("installer run debugtools.install:personal 2")
            .is_some()
    );
    app.ed
        .settings
        .set(Layer::Session, "tabstop", Setting::Int(13));
    d.frame(&mut app);
    assert!(d.rect("installer run debugtools.install:hook 4").is_some());
    std::fs::write(&init, "").unwrap();
    app.run_init(&init);
    app.ed.settings.set(
        Layer::Session,
        "debugtools.install",
        Setting::Str("auto".into()),
    );
    d.frame(&mut app);
    app.run_lua_source(
        "check",
        "kawoosh.echo(tostring(removed_ran) .. '/' .. tostring(removed_tail) .. '/' .. tostring(removed_hook))",
    );
    assert_eq!(app.ed.message, "nil/nil/nil");
    assert!(d.rect("installer logs debugtools.install").is_some());
}
