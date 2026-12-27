//! The thesis (mvp.md): two panes on files in one workspace, one
//! rust-analyzer — a crate of the test's own. Skipped when
//! rust-analyzer is not installed.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_systems::lsp::DIAG_LAYER;
use kui_native::KeyMods;

#[test]
fn two_panes_one_rust_analyzer() {
    if !kawoosh_systems::spawn::output(std::process::Command::new("rust-analyzer").arg("--version"))
        .is_ok_and(|output| output.status.success())
    {
        eprintln!("rust-analyzer not installed; skipping");
        return;
    }
    // A crate of its own, not this workspace: rust-analyzer publishes no
    // diagnostics until it has loaded the workspace, build scripts and
    // proc macros checked by `cargo`, and this one's, in a target
    // directory the test run itself is using, took past the minute
    // after a merge (2026-09-26). A crate with no dependencies and its
    // own target directory loads in a moment, and the thesis is the
    // same: two files, one workspace, one server.
    let root = std::env::temp_dir().join(format!("kawoosh-thesis-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"thesis\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub mod other;\n\npub fn one() -> u8 {\n    1\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/other.rs"),
        "pub fn two() -> u8 {\n    2\n}\n",
    )
    .unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let a = root.join("src/lib.rs");
    let b = root.join("src/other.rs");
    // No cache priming: rust-analyzer (1.99.0) indexes the whole sysroot
    // before its first `cargo check`, 1.2 s on an idle machine and 40 s
    // with every core busy, as under `cargo xtask verify` — `core` alone 17 s
    // (2026-10-23) — and an edit reaching it meanwhile is lost (below).
    // Nothing here needs it: the diagnostic asks for what it reads.
    // Said as it starts, `init`, and as it asks, `settings`.
    let mut app = Kawoosh::new("*scratch*", "");
    for key in ["init", "settings.rust-analyzer"] {
        app.ed.settings.set(
            kawoosh_editor::Layer::Session,
            &format!("lsp.rust.{key}.cachePriming.enable"),
            kawoosh_editor::Setting::Bool(false),
        );
    }
    app.open_first(&a);
    let mut d = Drive::new(1000.0, 600.0);
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "v");
    d.keys(&mut app, ":");
    d.keys(&mut app, &format!("e {}", b.display()));
    d.key(&mut app, "enter", KeyMods::default());
    // Wait for the pool to report one server with two documents.
    let mut ok = false;
    for _ in 0..600 {
        d.frame(&mut app);
        if app.lsp.status.len() == 1 && app.lsp.status[0].2 == 2 {
            ok = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(ok, "one server, two docs: {:?}", app.lsp.status);
    assert_eq!(app.lsp.status[0].1, "rust-analyzer");
    assert_eq!(app.lsp.status[0].0, root);
    // Typed into once the server is idle, its first `cargo check` done:
    // rust-analyzer (1.98.1) publishes nothing for edits that reach it
    // during a cache priming (2026-09-27, Windows; below).
    let mut checked = false;
    for _ in 0..1500 {
        d.frame(&mut app);
        let progress = &app.notes.progress;
        checked |= progress
            .iter()
            .any(|p| p.done && p.title.contains("cargo check"));
        if checked && progress.iter().all(|p| p.done) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        checked,
        "rust-analyzer's first check: {:?}",
        d.corner_texts()
    );
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    // Break the second file in memory and expect a diagnostic within a
    // reasonable while. Idle is only the best guess the progress lines
    // give: rust-analyzer primes its caches again when it likes (after
    // `Building compile-time-deps`, say), and an edit reaching it then
    // is lost — every `didChange` arrives, each restarts the priming,
    // and no `publishDiagnostics` follows, not after the priming ends
    // nor after a `cargo check` (a trace, 2026-09-30). The next edit
    // is heard at once, so one more keeps the line broken, as typing
    // on would, every five seconds without an answer.
    d.keys(&mut app, "ggOfn broken( {");
    d.key(&mut app, "escape", KeyMods::default());
    let mut got = false;
    let mut seen: Vec<String> = Vec::new();
    for i in 0..3000 {
        d.frame(&mut app);
        if !app.ed.buffers[id].runs(DIAG_LAYER, 0..200).is_empty() {
            got = true;
            break;
        }
        if i > 0 && i % 250 == 0 {
            d.keys(&mut app, "Ax");
            d.key(&mut app, "escape", KeyMods::default());
            seen.push(format!("typed on: {:?}", app.ed.buffers[id].text()));
        }
        if i % 50 == 0 {
            let now = format!("{:?} {:?}", app.lsp.status, d.corner_texts());
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Let the pool stop the real server before the test process exits
    // and before removing its working directory on Windows.
    d.press(&mut app, "<Esc>:lsp disable<CR>");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !app.lsp.status.is_empty() && std::time::Instant::now() < deadline {
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.lsp.status.is_empty(), "server still running");
    drop((d, app));
    kawoosh_systems::fs::remove(&root).unwrap();
    assert!(got, "a diagnostic from rust-analyzer; meanwhile: {seen:#?}");
}
