//! Formatters (docs/design/formatters.md): a program over stdin,
//! defined as `format.NAME`, chosen for a buffer by its config's
//! nearness, its answer put in as a line diff. The formatters here are
//! `/bin/sh` one-liners, defined in the settings as a user would.
#![cfg(unix)]

mod drive;

use std::path::{Path, PathBuf};

use drive::{Drive, fake_lsp};
use kawoosh::Kawoosh;
use kawoosh_editor::{Layer, Setting};
use kui_native::KeyMods;

fn app_in(d: &mut Drive, dir: &Path) -> Kawoosh {
    let mut app = Kawoosh::new("t", "hello\n");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app.set_cwd(dir);
    d.frame(&mut app);
    app
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

fn project(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-fmt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, text) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

fn open(d: &mut Drive, app: &mut Kawoosh, dir: &Path, name: &str) -> kawoosh_doc::BufferId {
    app.open(&dir.join(name));
    d.frame(app);
    let v = app.focused_view().unwrap();
    app.ed.views[v].buffer
}

/// `format.NAME` as a user's file would set it: `/bin/sh -c SCRIPT`,
/// the path `$0` — so `$1` `$2` are a range's.
fn def(app: &mut Kawoosh, name: &str, script: &str, languages: &[&str], when: Setting) {
    let s = |v: &str| Setting::Str(v.into());
    let set = |app: &mut Kawoosh, k: &str, v: Setting| {
        app.ed
            .settings
            .set(Layer::User, &format!("format.{name}.{k}"), v)
    };
    set(app, "cmd", s("/bin/sh"));
    set(
        app,
        "args",
        Setting::List(vec![s("-c"), s(script), s("{path}")]),
    );
    set(
        app,
        "languages",
        Setting::List(languages.iter().map(|l| s(l)).collect()),
    );
    set(app, "when", when);
}

/// `keys`, then `<Esc>`: the drive types a `<…>` as its letters.
fn type_esc(d: &mut Drive, app: &mut Kawoosh, keys: &str) {
    d.keys(app, keys);
    d.key(app, "escape", KeyMods::default());
}

fn files(f: &[&str]) -> Setting {
    Setting::List(f.iter().map(|x| Setting::Str(x.to_string())).collect())
}

fn text(app: &Kawoosh, id: kawoosh_doc::BufferId) -> String {
    app.ed.buffers[id].text()
}

/// Frames until `pred` holds, letting the server thread answer.
fn until(d: &mut Drive, app: &mut Kawoosh, mut pred: impl FnMut(&Kawoosh) -> bool) -> bool {
    for _ in 0..300 {
        d.frame(app);
        if pred(app) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// The nearest config's formatter formats the buffer: its answer put
/// in as the lines that changed — a caret on a line it left stays —
/// one `u` taking it back; a failure leaves the text and says why.
#[test]
fn the_nearest_configs_formatter_formats() {
    let dir = project(
        "near",
        &[
            (".indentrc", ""),
            ("web/.shoutrc", ""),
            ("a.ts", "if (a) {\nb;\n}\nkeep\n"),
            ("web/b.ts", "x\n"),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    // The scripted server for typescript, not whatever one this machine
    // has: it says it formats once it has answered `initialize`.
    app.add_lsp_server(fake_lsp("typescript"));
    def(
        &mut app,
        "indent",
        "sed 's/^b;/  b;/'",
        &["typescript"],
        files(&[".indentrc"]),
    );
    def(
        &mut app,
        "shout",
        "tr a-z A-Z",
        &["typescript"],
        files(&[".shoutrc"]),
    );
    def(
        &mut app,
        "boom",
        "echo 'line 1: boom' >&2; exit 2",
        &["typescript"],
        files(&[]),
    );

    let a = open(&mut d, &mut app, &dir, "a.ts");
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.starts_with("indent: .indentrc"),
        "{}",
        app.ed.message
    );
    d.keys(&mut app, "3j");
    let v = app.focused_view().unwrap();
    let caret = app.ed.views[v].sels.primary().head;
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "if (a) {\n  b;\n}\nkeep\n");
    assert_eq!(app.ed.message, "formatted with indent (1 edit)");
    assert_eq!(
        app.ed.views[v].sels.primary().head,
        caret + 2,
        "on `keep` still"
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(app.ed.message, "already formatted");
    d.keys(&mut app, "u");
    assert_eq!(text(&app, a), "if (a) {\nb;\n}\nkeep\n", "one undo node");

    // The nearer config wins.
    let b = open(&mut d, &mut app, &dir, "web/b.ts");
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, b), "X\n");

    // Named; and a failure says the tool's line and leaves the text.
    ex(&mut d, &mut app, "format boom");
    assert_eq!(app.ed.message, "not formatted: sh: line 1: boom");
    assert_eq!(text(&app, b), "X\n");
    ex(&mut d, &mut app, "format nope");
    assert_eq!(app.ed.message, "no formatter nope (format.nope)");

    // The setting over the configs: through the buffer's scope — the
    // server's edit, not `shout`'s. Formatted once the server has said
    // it does, so what lands is its answer, whenever that comes.
    app.ed.settings.set(
        Layer::Session,
        "language.typescript.formatter",
        Setting::Str("lsp".into()),
    );
    ex(&mut d, &mut app, "format?");
    assert_eq!(app.ed.message, "lsp: the typescript server");
    assert!(
        until(&mut d, &mut app, |a| a
            .lsp
            .caps
            .get("typescript")
            .is_some_and(|c| c.format)),
        "the server answered `initialize`"
    );
    ex(&mut d, &mut app, "format");
    assert!(
        until(&mut d, &mut app, |a| text(a, b) == "// formatted\nX\n"),
        "the server's edit landed: {:?}",
        text(&app, b)
    );
    assert_eq!(app.ed.message, "formatted (1 edit)");
    std::fs::remove_dir_all(&dir).ok();
}

/// `:format?` asked each frame until what it says has `part` in it —
/// the server's answer to `initialize` is off the frame.
fn format_says(d: &mut Drive, app: &mut Kawoosh, part: &str) -> String {
    for _ in 0..300 {
        ex(d, app, "format?");
        if app.ed.message.contains(part) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.ed.message.clone()
}

/// A server that refuses `initialize` — typescript-language-server with
/// no TypeScript to run — is down, and says why; it is not a server
/// that does nothing. A `formatter` list goes past what cannot format —
/// a tool not installed, a server down or one that does not format —
/// to the next, and names them all when none can.
#[test]
fn a_list_goes_past_what_cannot_format() {
    let dir = project("list", &[("a.ts", "x\n")]);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let mut refusing = fake_lsp("typescript");
    refusing.args.push("--refuse".into());
    app.add_lsp_server(refusing);
    def(
        &mut app,
        "shout",
        "tr a-z A-Z",
        &["typescript"],
        Setting::Str("never".into()),
    );
    app.ed.settings.set(
        Layer::User,
        "format.missing.cmd",
        Setting::Str("/nonexistent/fmt".into()),
    );
    app.ed.settings.set(
        Layer::User,
        "format.missing.languages",
        files(&["typescript"]),
    );
    let list = |app: &mut Kawoosh, names: &[&str]| {
        app.ed.settings.set(
            Layer::Session,
            "language.typescript.formatter",
            files(names),
        )
    };
    list(&mut app, &["missing", "lsp"]);
    let a = open(&mut d, &mut app, &dir, "a.ts");
    // The project it refused in is named (asked 2026-10-01: one
    // project's refusal said nothing of which).
    let refused = format!(
        "the typescript server did not start in {}: \
         Could not find a valid TypeScript installation.",
        kawoosh_systems::fs::abbreviate_home(&dir)
    );
    assert_eq!(
        format_says(&mut d, &mut app, "did not start"),
        format!("no formatter for typescript: missing is not found; {refused}")
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "x\n");
    ex(&mut d, &mut app, "lsp format");
    assert_eq!(app.ed.message, refused);

    // Something after them formats.
    list(&mut app, &["missing", "lsp", "shout"]);
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "X\n");
    assert_eq!(app.ed.message, "formatted with shout (1 edit)");

    // `auto` finding a project's config: the project's formatter or
    // none — not another's style in its place.
    std::fs::write(dir.join(".missrc"), "").unwrap();
    app.ed
        .settings
        .set(Layer::User, "format.missing.when", files(&[".missrc"]));
    list(&mut app, &["auto", "shout"]);
    ex(&mut d, &mut app, "format?");
    assert_eq!(
        app.ed.message,
        "missing is not found, and .missrc says the project formats with it"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A server up that does not format is passed over as one down is.
#[test]
fn a_server_that_does_not_format_is_passed_over() {
    let dir = project("noformat", &[("a.ts", "x\n")]);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let mut server = fake_lsp("typescript");
    server.args.push("--no-format".into());
    app.add_lsp_server(server);
    def(
        &mut app,
        "shout",
        "tr a-z A-Z",
        &["typescript"],
        Setting::Str("never".into()),
    );
    app.ed.settings.set(
        Layer::Session,
        "language.typescript.formatter",
        files(&["lsp", "shout"]),
    );
    let a = open(&mut d, &mut app, &dir, "a.ts");
    assert!(
        until(&mut d, &mut app, |a| a.lsp.caps.contains_key("typescript")),
        "the server answered `initialize`"
    );
    assert!(!app.lsp.caps["typescript"].format);
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "X\n");
    app.ed.settings.set(
        Layer::Session,
        "language.typescript.formatter",
        Setting::Str("lsp".into()),
    );
    ex(&mut d, &mut app, "format?");
    assert_eq!(
        app.ed.message,
        "the typescript server does not do formatting"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A formatter that always runs for its language (gofmt) is the choice
/// without a config; one that never does only when named; a selection
/// goes as the range args, and one without them says so.
#[test]
fn always_named_and_a_range() {
    let dir = project(
        "range",
        &[
            ("main.go", "package main\n"),
            ("a.ts", "abcdef\n"),
            (".rangerc", ""),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    open(&mut d, &mut app, &dir, "main.go");
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.starts_with("gofmt: always for go"),
        "{}",
        app.ed.message
    );

    def(
        &mut app,
        "ranged",
        "cat; echo \"$1-$2\"",
        &["typescript"],
        files(&[".rangerc"]),
    );
    app.ed.settings.set(
        Layer::User,
        "format.ranged.range",
        files(&["{start}", "{end}"]),
    );
    let a = open(&mut d, &mut app, &dir, "a.ts");
    d.keys(&mut app, "lvll");
    ex(&mut d, &mut app, "format selection");
    assert_eq!(text(&app, a), "abcdef\n1-4\n");
    // `shfmt` ships as never: `:format?` in a shell script falls to
    // the syntax's indentation, the last resort.
    let sh = project("sh", &[("x.sh", "echo\n")]);
    let mut d2 = Drive::new(900.0, 500.0);
    let mut app2 = app_in(&mut d2, &sh);
    // Exercise the fallback independently of Bash server discovery.
    app2.ed
        .settings
        .set(Layer::User, "lsp.bash.enabled", Setting::Bool(false));
    open(&mut d2, &mut app2, &sh, "x.sh");
    app2.wait_for_syntax();
    ex(&mut d2, &mut app2, "format?");
    assert_eq!(
        app2.ed.message,
        "indent: the syntax's, nothing else formats bash"
    );
    app2.ed
        .settings
        .set(Layer::User, "format.shfmt.enabled", Setting::Bool(false));
    ex(&mut d2, &mut app2, "format shfmt");
    assert_eq!(app2.ed.message, "shfmt is off (format.shfmt.enabled)");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&sh).ok();
}

/// With `format_on_save`, a save formats first and writes what the
/// formatter made; a formatter that fails still lets the file be
/// written; `:w!` writes at once; `:wqa` formats each, and quits once
/// every write has landed.
#[test]
fn a_save_formats_first() {
    let dir = project(
        "save",
        &[
            (".indentrc", ""),
            ("a.ts", "if (a) {\nb;\n}\n"),
            ("b.ts", "if (b) {\nb;\n}\n"),
            ("c.go", "package c\n"),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let indent = "sed 's/^b;/  b;/'";
    def(
        &mut app,
        "indent",
        indent,
        &["typescript"],
        files(&[".indentrc"]),
    );
    app.ed.settings.set(
        Layer::User,
        "language.typescript.format_on_save",
        Setting::Bool(true),
    );
    let disk = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();

    let a = open(&mut d, &mut app, &dir, "a.ts");
    ex(&mut d, &mut app, "w");
    assert_eq!(disk("a.ts"), "if (a) {\n  b;\n}\n");
    assert!(!app.ed.buffers[a].modified);
    assert!(
        app.ed
            .message
            .ends_with("written; formatted with indent (1 edit)"),
        "{}",
        app.ed.message
    );

    // `:w!` writes as it is.
    d.keys(&mut app, "ggdd");
    ex(&mut d, &mut app, "w!");
    assert_eq!(disk("a.ts"), "  b;\n}\n");

    // A formatter that fails: written all the same, and said.
    let fail = "echo 'nope' >&2; exit 1";
    def(
        &mut app,
        "indent",
        fail,
        &["typescript"],
        files(&[".indentrc"]),
    );
    type_esc(&mut d, &mut app, "0ix");
    ex(&mut d, &mut app, "w");
    assert_eq!(disk("a.ts"), "x  b;\n}\n");
    assert!(
        app.ed.message.ends_with("written; not formatted: sh: nope"),
        "{}",
        app.ed.message
    );

    // Go's `format_on_save` is off.
    let go = open(&mut d, &mut app, &dir, "c.go");
    assert!(!app.ed.formats_on_save(go));

    // `:wqa`: both typescript buffers formatted and written, then the quit.
    def(
        &mut app,
        "indent",
        indent,
        &["typescript"],
        files(&[".indentrc"]),
    );
    let b = open(&mut d, &mut app, &dir, "b.ts");
    type_esc(&mut d, &mut app, "Ax");
    open(&mut d, &mut app, &dir, "a.ts");
    type_esc(&mut d, &mut app, "ggOb;");
    ex(&mut d, &mut app, "wqa");
    assert_eq!(disk("b.ts"), "if (b) {x\n  b;\n}\n");
    assert_eq!(disk("a.ts"), "  b;\nx  b;\n}\n");
    assert!(!app.ed.buffers[b].modified);
    assert!(app.quit, "{}", app.ed.message);
    std::fs::remove_dir_all(&dir).ok();
}

/// A project's own formatter — `node_modules/.bin`, or a config that is
/// code — runs when asked for, but not on a save until allowed: the
/// save writes as it is and a confirm offers the allow; `:format allow`
/// lets it, `:format revoke` takes it back.
#[test]
fn a_projects_own_formatter_is_allowed_before_it_runs_unasked() {
    use std::os::unix::fs::PermissionsExt;
    let dir = project(
        "own",
        &[
            (".ownrc", ""),
            ("node_modules/.bin/ownfmt", "#!/bin/sh\nsed 's/^b;/  b;/'\n"),
            ("a.ts", "if (a) {\nb;\n}\n"),
        ],
    );
    let bin = dir.join("node_modules/.bin/ownfmt");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let s = |v: &str| Setting::Str(v.into());
    for (k, v) in [
        ("cmd", s("ownfmt")),
        ("languages", files(&["typescript"])),
        ("when", files(&[".ownrc"])),
        ("node", Setting::Bool(true)),
    ] {
        app.ed
            .settings
            .set(Layer::User, &format!("format.own.{k}"), v);
    }
    app.ed
        .settings
        .set(Layer::User, "format_on_save", Setting::Bool(true));
    let disk = || std::fs::read_to_string(dir.join("a.ts")).unwrap();

    open(&mut d, &mut app, &dir, "a.ts");
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.contains("node_modules/.bin/ownfmt")
            && app.ed.message.ends_with(":format allow to run it on save"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "w");
    assert_eq!(disk(), "if (a) {\nb;\n}\n", "written as it is");
    assert!(
        app.ed.message.contains(":format allow"),
        "{}",
        app.ed.message
    );
    assert!(app.confirm.is_some(), "the allow offered");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert!(app.confirm.is_none(), "not now");

    // Asked for, it runs.
    ex(&mut d, &mut app, "format");
    assert_eq!(app.ed.message, "formatted with own (1 edit)");
    d.keys(&mut app, "u");

    ex(&mut d, &mut app, "format allow");
    assert!(
        app.ed.message.starts_with("own allowed in"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "w");
    assert_eq!(disk(), "if (a) {\n  b;\n}\n");
    ex(&mut d, &mut app, "trust?");
    assert!(
        app.ed.message.contains("1 formatter allowed"),
        "{}",
        app.ed.message
    );

    ex(&mut d, &mut app, "format revoke");
    assert!(
        app.ed.message.starts_with("own no longer allowed"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.ends_with("to run it on save"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// What a formatter says of the indent is read by formatting its probe
/// (formatters.md Decision 6) — its config read as the tool reads it,
/// whatever it is written in — and is the buffer's over its
/// `.editorconfig`; a saved config is read again, and a def changed
/// asks again.
#[test]
fn a_formatters_indent_is_read_by_formatting_a_probe() {
    let dir = project(
        "probe",
        &[
            // The tool's indent, as its config says it: three spaces.
            (".padrc", "   "),
            (
                ".editorconfig",
                "root = true\n[*]\nindent_style = space\nindent_size = 8\n",
            ),
            ("a.ts", "x\n"),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    // Indents a line starting `b` by what `.padrc` holds.
    let pad = r#"pre=$(cat .padrc); sed "s/^b/${pre}b/""#;
    def(&mut app, "pad", pad, &["typescript"], files(&[".padrc"]));
    app.ed.settings.set(
        Layer::User,
        "format.pad.probe.typescript",
        Setting::Str("if (a) {\nb;\n}\n".into()),
    );
    let a = open(&mut d, &mut app, &dir, "a.ts");
    d.frame(&mut app);
    assert_eq!(app.ed.shiftwidth_in(a), 3);
    assert!(app.ed.expandtab_in(a));
    ex(&mut d, &mut app, "set shiftwidth?");
    assert!(
        app.ed
            .message
            .ends_with(&format!("(pad: {})", dir.join(".padrc").display())),
        "over the .editorconfig's 8: {}",
        app.ed.message
    );
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.ends_with("indent: 3 spaces"),
        "{}",
        app.ed.message
    );
    // `<Tab>` in insert mode is the tool's.
    d.keys(&mut app, "O");
    d.key(&mut app, "tab", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(app.ed.buffers[a].line_text(0), "   ");
    d.keys(&mut app, "u");

    // The config saved: read again.
    std::fs::write(dir.join(".padrc"), "\t").unwrap();
    let started = std::time::Instant::now();
    while app.ed.expandtab_in(a) {
        assert!(
            started.elapsed().as_secs() < 10,
            "the saved config read again"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        d.frame(&mut app);
    }
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.ends_with("indent: tabs"),
        "{}",
        app.ed.message
    );

    // A def whose probe answers nothing indented leaves the lower tiers.
    def(&mut app, "pad", "cat", &["typescript"], files(&[".padrc"]));
    d.frame(&mut app);
    assert_eq!(app.ed.shiftwidth_in(a), 8, "the .editorconfig's again");
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed
            .message
            .ends_with("no indent read: its answer has no indented line"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The shipped clang-format, run for real where it is installed: chosen
/// by `.clang-format`, its indent probed from it, the file formatted.
#[test]
fn the_shipped_clang_format_runs_for_real() {
    let found =
        kawoosh_systems::spawn::output(std::process::Command::new("clang-format").arg("--version"))
            .is_ok_and(|o| o.status.success());
    if !found {
        eprintln!("clang-format is not installed: skipped");
        return;
    }
    let dir = project(
        "clang",
        &[
            (".clang-format", "BasedOnStyle: LLVM\nIndentWidth: 3\n"),
            ("a.c", "int f() {\nint a = 1;\nreturn a;\n}\n"),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let a = open(&mut d, &mut app, &dir, "a.c");
    d.frame(&mut app);
    assert_eq!(
        app.ed.shiftwidth_in(a),
        3,
        "read from .clang-format by the probe"
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "int f() {\n   int a = 1;\n   return a;\n}\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// `indent`: the syntax's indentation alone (docs/design/indent.md) —
/// `auto`'s last resort where nothing else formats (json with no
/// prettier config and no server), on save too, and named; a language
/// without indent rules says so.
#[test]
fn the_syntax_indents_as_a_last_resort() {
    let dir = project(
        "syntax",
        &[("a.json", "{\n\"a\": [\n1\n]\n}\n"), ("b.txt", "  x\n")],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    // json's server off: the syntax is the last resort when nothing else
    // formats json. On, `auto` counts on the server until the pool says
    // it is not installed — a word that came after the first ask under
    // the whole suite's load — and on a machine that has it, it answers.
    app.ed
        .settings
        .set(Layer::User, "lsp.json.enabled", Setting::Bool(false));
    let a = open(&mut d, &mut app, &dir, "a.json");
    app.wait_for_syntax();
    d.frame(&mut app);
    ex(&mut d, &mut app, "format?");
    assert_eq!(
        app.ed.message,
        "indent: the syntax's, nothing else formats json"
    );
    ex(&mut d, &mut app, "format");
    // At json's own width, two.
    assert_eq!(text(&app, a), "{\n  \"a\": [\n    1\n  ]\n}\n");
    assert_eq!(app.ed.message, "formatted with indent (3 edits)");
    ex(&mut d, &mut app, "format");
    assert_eq!(app.ed.message, "already formatted");
    // A save formats first.
    app.ed.settings.set(
        Layer::User,
        "language.json.format_on_save",
        Setting::Bool(true),
    );
    type_esc(&mut d, &mut app, "ggjI   ");
    ex(&mut d, &mut app, "w");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.json")).unwrap(),
        "{\n  \"a\": [\n    1\n  ]\n}\n"
    );
    // Last in a list, past a tool that is not installed.
    let s = |v: &str| Setting::Str(v.into());
    let set = |app: &mut Kawoosh, k: &str, v: Setting| app.ed.settings.set(Layer::User, k, v);
    set(&mut app, "format.gone.cmd", s("/nonexistent/fmt"));
    set(
        &mut app,
        "format.gone.languages",
        Setting::List(vec![s("json")]),
    );
    set(
        &mut app,
        "language.json.formatter",
        Setting::List(vec![s("gone"), s("indent")]),
    );
    set(&mut app, "format.gone.install", s("setup-gone"));
    ex(&mut d, &mut app, "format?");
    assert_eq!(app.ed.message, "indent: named");
    d.frame(&mut app);
    assert!(d.rect("format install gone").is_none());
    // Named where there are no rules; `auto` has nothing there.
    open(&mut d, &mut app, &dir, "b.txt");
    ex(&mut d, &mut app, "format indent");
    assert_eq!(app.ed.message, "no indent rules for text");
    ex(&mut d, &mut app, "format");
    assert_eq!(app.ed.message, "no formatter for text");
    std::fs::remove_dir_all(&dir).ok();
}

/// A `cmd` that is a relative path (`./scripts/fmt.sh`) is from where
/// the formatter runs — the config's directory — not the editor's: it
/// is found there, and runs.
#[test]
fn a_relative_cmd_is_from_where_it_runs() {
    let dir = project(
        "relative",
        &[
            ("web/.shoutrc", ""),
            ("web/scripts/fmt.sh", "#!/bin/sh\ntr a-z A-Z\n"),
            ("web/a.ts", "x\n"),
        ],
    );
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("web/scripts/fmt.sh");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    let s = |v: &str| Setting::Str(v.into());
    let set = |app: &mut Kawoosh, k: &str, v: Setting| app.ed.settings.set(Layer::User, k, v);
    set(&mut app, "format.local.cmd", s("./scripts/fmt.sh"));
    set(&mut app, "format.local.languages", files(&["typescript"]));
    set(&mut app, "format.local.when", files(&[".shoutrc"]));
    set(&mut app, "language.typescript.formatter", s("local"));
    let a = open(&mut d, &mut app, &dir, "web/a.ts");
    ex(&mut d, &mut app, "format?");
    assert!(
        app.ed.message.contains(&script.display().to_string()),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "X\n");
    assert_eq!(app.ed.message, "formatted with local (1 edit)");
    std::fs::remove_dir_all(&dir).ok();
}

/// Plain `cargo test` shares the process environment, so the package
/// install tests hold this while their PATH and servers folder are their
/// own. Nextest gives each a process, but the same lock is harmless there.
static PACKAGE_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A fake `npm` in `dir/tools`, first on the PATH, and kawoosh's folder
/// `dir/servers`: `npm view` says `dir/latest`; `npm install --prefix
/// DIR …` logs what it was asked to `dir/asked` and puts `fake-shout`,
/// a formatter upper-casing stdin, in `DIR/node_modules/.bin`. The caller
/// holds [`PACKAGE_ENV`] while it and the install run.
fn fake_npm(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let tools = dir.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::write(dir.join("latest"), "2.0.0\n").unwrap();
    let npm = tools.join("npm");
    std::fs::write(
        &npm,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = view ]; then echo view >> '{d}/views'; cat '{d}/latest'; exit 0; fi\n\
             echo \"$*\" >> '{d}/asked'\n\
             while [ \"$1\" != --prefix ]; do shift; done\n\
             mkdir -p \"$2/node_modules/.bin\"\n\
             printf '#!/bin/sh\\ntr a-z A-Z\\n' > \"$2/node_modules/.bin/fake-shout\"\n\
             chmod +x \"$2/node_modules/.bin/fake-shout\"\n",
            d = dir.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let servers = dir.join("servers");
    unsafe {
        std::env::set_var("PATH", format!("{}:{path}", tools.display()));
        std::env::set_var("KAWOOSH_SERVERS", &servers);
    }
    servers
}

/// `format.shout`: `fake-shout` for typescript where a `.shoutrc` is,
/// installed by npm.
fn shout_installed_by_npm(app: &mut Kawoosh) {
    let s = |v: &str| Setting::Str(v.into());
    let set = |app: &mut Kawoosh, k: &str, v: Setting| app.ed.settings.set(Layer::User, k, v);
    set(app, "format.shout.cmd", s("fake-shout"));
    set(app, "format.shout.languages", files(&["typescript"]));
    set(app, "format.shout.when", files(&[".shoutrc"]));
    set(app, "format.shout.install.npm", s("fake-shout"));
}

/// A missing managed formatter can be installed from the status line
/// without changing focus. The next format uses the newly installed tool.
#[test]
fn a_formatter_is_installed_into_kawooshs_folder_and_runs_from_there() {
    let dir = project("install", &[(".shoutrc", ""), ("a.ts", "x\n")]);
    let _package_env = PACKAGE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let servers = fake_npm(&dir);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    shout_installed_by_npm(&mut app);
    let a = open(&mut d, &mut app, &dir, "a.ts");
    ex(&mut d, &mut app, "format?");
    assert_eq!(
        app.ed.message,
        "shout is not found, and .shoutrc says the project formats with it; :format install shout"
    );

    let panes = app.layout.all_panes().len();
    app.ed.settings.set(
        Layer::Session,
        "format.install",
        Setting::Str("never".into()),
    );
    d.frame(&mut app);
    assert!(d.rect("format install shout").is_none());
    app.ed.settings.unset(Layer::Session, "format.install");
    d.frame(&mut app);
    let offer = d
        .rect("format install shout")
        .expect("missing formatter offer");
    d.click(&mut app, offer.x + 4., offer.y + 4.);
    d.frame(&mut app);
    assert_eq!(app.layout.all_panes().len(), panes);
    let pkg = servers.join("npm/fake-shout");
    let program = pkg.join("node_modules/.bin/fake-shout");
    assert!(until(&mut d, &mut app, |_| pkg
        .join(kawoosh_systems::servers::RECORD)
        .exists()));
    d.frame(&mut app);
    assert!(d.rect("format install shout").is_none());
    let record =
        std::fs::read_to_string(pkg.join(kawoosh_systems::servers::RECORD)).unwrap_or_default();
    assert!(record.contains("\"version\": \"2.0.0\""), "{record}");
    assert!(record.contains("\"formatter\""), "{record}");

    // A package earlier in directory order ships the same binary.
    // Format with the package the status line offers to update.
    let other = servers.join("npm/aaa");
    std::fs::create_dir_all(other.join("node_modules/.bin")).unwrap();
    std::fs::write(other.join("node_modules/.bin/fake-shout"), "").unwrap();
    std::fs::write(
        other.join(kawoosh_systems::servers::RECORD),
        record.replace("fake-shout", "aaa"),
    )
    .unwrap();

    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, a);
    ex(&mut d, &mut app, "format?");
    assert_eq!(
        app.ed.message,
        format!("shout: .shoutrc ({})", program.display())
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "X\n");

    ex(&mut d, &mut app, "format install nope");
    assert_eq!(
        app.ed.message,
        "format install: no formatter nope (format.nope)"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `format.ensure_installed`, as `lsp.ensure_installed`: a name not in
/// is installed in the background at the registry's latest, and the
/// buffer's formatter is found there; nothing is moved unasked, and the
/// next launch's check says what an `:format update` would bring.
#[test]
fn format_ensure_installed_installs_and_says_updates() {
    let dir = project("ensure", &[(".shoutrc", ""), ("a.ts", "x\n")]);
    let _package_env = PACKAGE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let servers = fake_npm(&dir);
    let asked = || std::fs::read_to_string(dir.join("asked")).unwrap_or_default();
    let program = servers.join("npm/fake-shout/node_modules/.bin/fake-shout");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    shout_installed_by_npm(&mut app);
    let a = open(&mut d, &mut app, &dir, "a.ts");
    app.ed
        .settings
        .set(Layer::Session, "format.ensure_installed", files(&["shout"]));
    assert!(
        until(&mut d, &mut app, |_| program.is_file()),
        "installed: {}",
        asked()
    );
    assert!(asked().contains("fake-shout@2.0.0"), "{}", asked());
    let record = servers
        .join("npm/fake-shout")
        .join(kawoosh_systems::servers::RECORD);
    assert!(
        until(&mut d, &mut app, |_| std::fs::read_to_string(&record)
            .is_ok_and(|r| r.contains("\"formatter\""))),
        "the record, a formatter's"
    );
    ex(&mut d, &mut app, "format");
    assert_eq!(text(&app, a), "X\n");

    // A newer one: said on the next launch, not installed.
    std::fs::write(dir.join("latest"), "2.1.0\n").unwrap();
    // As if never checked.
    let old = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, without_checked(&old)).unwrap();
    let before = asked();
    let mut next = Kawoosh::new("t", "hello\n");
    shout_installed_by_npm(&mut next);
    next.ed
        .settings
        .set(Layer::Session, "format.ensure_installed", files(&["shout"]));
    next.ed
        .settings
        .set(Layer::Session, "format.update", Setting::Str("ask".into()));
    let said = "1 formatter update: fake-shout 2.0.0 → 2.1.0 (:format update)";
    assert!(
        until(&mut d, &mut next, |a| a
            .notes
            .shown
            .iter()
            .any(|s| s.text == said)),
        "{said}"
    );
    assert_eq!(asked(), before, "an update said, not made");
    open(&mut d, &mut next, &dir, "a.ts");
    assert!(d.rect("format update shout").is_some());
    next.ed.settings.set(
        Layer::Session,
        "format.update",
        Setting::Str("never".into()),
    );
    d.frame(&mut next);
    assert!(d.rect("format update shout").is_none());
    next.ed
        .settings
        .set(Layer::Session, "format.update", Setting::Str("auto".into()));
    assert!(until(&mut d, &mut next, |_| std::fs::read_to_string(
        &record
    )
    .is_ok_and(|r| r.contains("\"version\": \"2.1.0\""))));
    d.frame(&mut next);
    assert!(d.rect("format update shout").is_none());
    assert_eq!(asked().lines().count(), 2);
    let views = || std::fs::read_to_string(dir.join("views")).unwrap();
    let before = views();
    next.ed
        .settings
        .set(Layer::Session, "format.update", Setting::Str("ask".into()));
    d.frame(&mut next);
    next.wait_for_jobs();
    assert_eq!(
        views(),
        before,
        "accepting a checked update preserves its daily cache"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn automatic_formatter_install_streams_output_and_retries_only_on_request() {
    let dir = project("auto-install", &[(".shoutrc", ""), ("a.ts", "x\n")]);
    let _package_env = PACKAGE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let servers = fake_npm(&dir);
    let npm = dir.join("tools/npm");
    let release = dir.join("release");
    let original = std::fs::read_to_string(&npm).unwrap();
    std::fs::write(&npm, original.replace("while [", &format!(
        "echo waiting-for-release; for i in 1 2 3 4 5 6; do test -f '{}' && break; sleep 1; done; echo failed-install >&2; exit 7\nwhile [", release.display()
    ))).unwrap();
    let mut d = Drive::new(900., 500.);
    let mut app = app_in(&mut d, &dir);
    shout_installed_by_npm(&mut app);
    app.ed
        .settings
        .set(Layer::User, "format.install", Setting::Str("auto".into()));
    app.ed.settings.set(
        Layer::Project,
        "format.shout.install.npm",
        Setting::Str("project-package".into()),
    );
    open(&mut d, &mut app, &dir, "a.ts");
    assert!(d.rect("format install shout").is_none());
    assert!(d.rect("format logs").is_none());
    app.ed
        .settings
        .unset(Layer::Project, "format.shout.install.npm");
    d.frame(&mut app);
    let r = d.rect("format logs").expect("clickable formatter spinner");
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    let view = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(view).name, "*format logs*");
    assert!(until(&mut d, &mut app, |a| a
        .ed
        .buffer_of(view)
        .text()
        .contains("waiting-for-release")));
    std::fs::write(&release, "").unwrap();
    assert!(until(&mut d, &mut app, |a| a.notes.shown.iter().any(
        |note| note.level == kawoosh::notify::Level::Error
            && note.actions.len() == 2
            && note.actions[0].command == "format logs"
            && note.actions[1].command == "format install shout"
    )));
    assert!(app.ed.buffer_of(view).text().contains("failed-install"));
    std::fs::write(npm, original).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("asked"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let r = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("Retry"))
        .unwrap()
        .rect;
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    assert!(until(&mut d, &mut app, |a| a
        .ed
        .buffer_of(view)
        .text()
        .contains("Installed shout")));
    assert!(
        servers
            .join("npm/fake-shout/node_modules/.bin/fake-shout")
            .exists()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A record's `checked` taken out, so the next check asks the registry.
fn without_checked(record: &str) -> String {
    record
        .lines()
        .filter(|l| !l.trim_start().starts_with("\"checked\""))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(",\n}", "\n}")
}

/// A buffer's formatter is worked out again only when what it was worked
/// out from moves — its path, its `formatter` setting, the `format`
/// defs, the formats allowed — not at every settings change. Each
/// working-out walks the buffer's directories for every def's `when`
/// files and reads a `package.json` whole at each level: a tab switch
/// into another project (its layer read again), a picker's `kawoosh.opt`,
/// any `:set`, cost 2.6 ms a buffer — 105 ms with forty TypeScript files
/// open under a monorepo's `package.json`, in the `settings` lap
/// (reported 2026-10-14: "settings 300ms, 670ms" on a tab switch).
#[test]
fn a_settings_change_leaves_the_formatters_worked_out() {
    let dir = project(
        "resolved",
        &[
            (".padrc", "  "),
            ("a.ts", "x\n"),
            ("b.ts", "y\n"),
            ("c.ts", "z\n"),
        ],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    def(&mut app, "pad", "cat", &["typescript"], files(&[".padrc"]));
    for f in ["a.ts", "b.ts", "c.ts"] {
        open(&mut d, &mut app, &dir, f);
    }
    d.frame(&mut app);
    let worked = app.formatters_worked_out();
    assert!(worked >= 3, "each buffer's once: {worked}");
    // Settings no formatter reads: nothing worked out again.
    ex(&mut d, &mut app, "set relativenumber");
    app.run_lua_source("t", "kawoosh.opt('picker.share', 0.4)");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        app.formatters_worked_out(),
        worked,
        "a settings change no formatter reads"
    );
    // The `formatter` setting: every buffer's again.
    ex(&mut d, &mut app, "set formatter=pad");
    d.frame(&mut app);
    assert_eq!(app.formatters_worked_out(), worked + 3, "`formatter` set");
    // A def changed: every buffer's again.
    let worked = app.formatters_worked_out();
    def(
        &mut app,
        "pad",
        "cat -u",
        &["typescript"],
        files(&[".padrc"]),
    );
    d.frame(&mut app);
    assert_eq!(app.formatters_worked_out(), worked + 3, "a def changed");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_draft_persisted_during_formatting_stops_save_as_and_quit() {
    let dir = project(
        "draft-during-save",
        &[(".indentrc", ""), ("a.ts", "Alpha"), ("b.ts", "Beta")],
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    app.open_store(Some(&dir.join("state.db")));
    def(
        &mut app,
        "indent",
        "while [ ! -f ready ]; do sleep 0.01; done; cat",
        &["typescript"],
        files(&[".indentrc"]),
    );
    app.ed.settings.set(
        Layer::User,
        "language.typescript.format_on_save",
        Setting::Bool(true),
    );
    let id = open(&mut d, &mut app, &dir, "a.ts");
    d.keys(&mut app, "x");
    app.jobs_inline = false;
    ex(&mut d, &mut app, "wq b.ts");
    let b = dir.join("b.ts");
    let key = kawoosh::history::file_key(&b);
    app.store
        .as_ref()
        .unwrap()
        .save_history(&key, b"eta", "{}", false)
        .unwrap();
    std::fs::write(dir.join("ready"), "").unwrap();
    assert!(until(&mut d, &mut app, |app| app
        .ed
        .message
        .contains("unsaved draft")));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "Beta");
    assert!(!app.quit);
    assert!(app.ed.buffers[id].modified);
    assert_eq!(app.ed.buffers[id].path.as_ref(), Some(&dir.join("a.ts")));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_external_write_during_formatting_stops_the_save_and_quit() {
    let dir = project("during-save", &[(".indentrc", ""), ("a.ts", "abc\n")]);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_in(&mut d, &dir);
    def(
        &mut app,
        "indent",
        r#"printf 'external edit\n' > "$0"; cat"#,
        &["typescript"],
        files(&[".indentrc"]),
    );
    app.ed.settings.set(
        Layer::User,
        "language.typescript.format_on_save",
        Setting::Bool(true),
    );
    let id = open(&mut d, &mut app, &dir, "a.ts");
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "wq");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.ts")).unwrap(),
        "external edit\n"
    );
    assert!(!app.quit);
    assert!(app.ed.buffers[id].modified);
    assert_eq!(text(&app, id), "bc\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bulk_formatter_updates_stream_to_the_log_and_retry_in_the_background() {
    let dir = project("bulk", &[("file.txt", "")]);
    let mut d = Drive::new(900., 500.);
    let mut app = app_in(&mut d, &dir);
    let panes = app.layout.all_panes().len();
    // Substitute a local CLI. The first attempt fails after writing to stderr.
    app.lsp.cli = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"echo "running $0 $1"
        if [ ! -e tried ]; then
            touch tried
            echo "offline" >&2
            exit 1
        fi
        echo "second attempt""#
            .into(),
        "lsp".into(),
    ];
    ex(&mut d, &mut app, "format update");
    assert!(until(&mut d, &mut app, |a| a.notes.shown.iter().any(|n| {
        n.actions.len() == 2
            && n.actions[0].command == "format logs"
            && n.actions[1].command == "format update"
            && n.text.contains("offline")
    })));
    assert_eq!(app.layout.all_panes().len(), panes);
    ex(&mut d, &mut app, "format logs");
    let log = app.focused_view().unwrap();
    let text = app.ed.buffer_of(log).text();
    assert!(
        text.contains("running format update") && text.contains("offline"),
        "{text}"
    );
    let retry = d
        .core
        .nodes()
        .iter()
        .find(|n| n.text.as_deref() == Some("Retry"))
        .expect("Retry button")
        .rect;
    d.click(&mut app, retry.x + retry.w / 2., retry.y + retry.h / 2.);
    assert!(until(&mut d, &mut app, |a| a
        .ed
        .buffer_of(log)
        .text()
        .contains("Formatters updated")));
    assert!(app.ed.buffer_of(log).text().contains("second attempt"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn shell_formatter_waits_for_a_click_then_logs_and_retries_without_a_terminal() {
    let dir = project("shell-install", &[(".shoutrc", ""), ("a.ts", "x\n")]);
    let mut d = Drive::new(900., 500.);
    let mut app = app_in(&mut d, &dir);
    shout_installed_by_npm(&mut app);
    app.ed
        .settings
        .set(Layer::User, "format.install", Setting::Str("auto".into()));
    // The user's login shell may be Nushell or fish. Let sh interpret
    // the fixture, just as an installer would use its own interpreter.
    std::fs::write(
        dir.join("setup.sh"),
        r#"if [ -t 0 ]; then exit 99; fi
        if [ ! -e attempted ]; then
            touch attempted
            echo starting
            for i in 1 2 3 4 5; do test -e release && break; sleep 1; done
            echo failed-shell >&2
            exit 7
        fi
        echo retried"#,
    )
    .unwrap();
    app.ed.settings.set(
        Layer::User,
        "format.shout.install",
        Setting::Str("sh ./setup.sh".into()),
    );
    open(&mut d, &mut app, &dir, "a.ts");
    d.frame(&mut app);
    let r = d
        .rect("format install shout")
        .expect("shell recipe requires a click");
    assert!(!dir.join("attempted").exists());
    let view = app.focused_view();
    d.click(&mut app, r.x + 4., r.y + 4.);
    d.frame(&mut app);
    assert_eq!(app.focused_view(), view);
    assert!(app.terms.map.is_empty());
    let r = d.rect("format logs").expect("live formatter install");
    d.click(&mut app, r.x + 4., r.y + 4.);
    let log = app.focused_view().unwrap();
    assert!(until(&mut d, &mut app, |a| a
        .ed
        .buffer_of(log)
        .text()
        .contains("starting")));
    std::fs::write(dir.join("release"), "").unwrap();
    assert!(
        until(&mut d, &mut app, |a| a.notes.shown.iter().any(|n| n.level
            == kawoosh::notify::Level::Error
            && n.actions.len() == 2
            && n.actions[0].command == "format logs"
            && n.actions[1].command == "format install shout")),
        "{}",
        app.ed.buffer_of(log).text()
    );
    assert!(app.ed.buffer_of(log).text().contains("failed-shell"));
    // The shell recipe still needs the original project's ./setup.sh.
    let other = tempfile::tempdir().unwrap();
    app.set_cwd(other.path());
    let r = d
        .core
        .nodes()
        .iter()
        .find(|n| n.text.as_deref() == Some("Retry"))
        .unwrap()
        .rect;
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    assert!(until(&mut d, &mut app, |a| a
        .ed
        .buffer_of(log)
        .text()
        .contains("Installed shout")));
    assert!(app.ed.buffer_of(log).text().contains("retried"));
    assert!(app.terms.map.is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn interactive_formatter_shell_keeps_a_terminal_and_can_rerun() {
    let dir = project("shell-terminal", &[("file.txt", "")]);
    let mut d = Drive::new(900., 500.);
    let mut app = app_in(&mut d, &dir);
    for (key, value) in [
        ("terminal.shell", Setting::Str("/bin/sh".into())),
        ("format.custom.cmd", Setting::Str("missing-custom".into())),
        (
            "format.custom.install.shell",
            Setting::Str("test -t 0 && echo tty >> runs".into()),
        ),
        ("format.custom.install.interactive", Setting::Bool(true)),
    ] {
        app.ed.settings.set(Layer::User, key, value);
    }
    ex(&mut d, &mut app, "format install custom");
    let term = app.term_of_focused().expect("opted into a terminal");
    assert!(until(&mut d, &mut app, |a| a
        .terms
        .done
        .contains_key(&term)));
    // Another pane is already running this installer.
    let live = app.terms.spawned[&term].clone();
    app.terms.spawned.insert(u64::MAX, live);
    d.keys(&mut app, "r");
    assert_eq!(app.term_of_focused(), Some(term));
    app.terms.spawned.remove(&u64::MAX);
    d.keys(&mut app, "r");
    let rerun = app.term_of_focused().unwrap();
    assert_ne!(term, rerun);
    assert!(until(&mut d, &mut app, |a| a
        .terms
        .done
        .contains_key(&rerun)));
    assert_eq!(
        std::fs::read_to_string(dir.join("runs")).unwrap(),
        "tty\ntty\n"
    );
    d.keys(&mut app, "q");
    ex(&mut d, &mut app, "format logs");
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .text()
            .matches("Installed custom")
            .count(),
        2
    );
    std::fs::remove_dir_all(dir).ok();
}
