//! Grammars installed on demand (docs/design/grammars.md): a base is a
//! folder of `manifest.json` and one sqlite archive a grammar, here a
//! `file://` one with an archive made in the test — tree-sitter-json's
//! parser out of the cargo registry, built with `cc` under another
//! name, since the build links `json` itself. Skipped where there is no
//! `cc`, no `curl`, or no such source.

mod drive;

use std::path::{Path, PathBuf};

use drive::{Drive, overflows};
use kawoosh::Kawoosh;
use kawoosh::notify::Level;
use kawoosh_editor::{Layer, Setting};
use kawoosh_systems::ts::{SYNTAX_LAYER, Token};
use kui_native::KeyMods;

/// The language the test installs: json's grammar, by a name and an
/// extension nothing has.
const NAME: &str = "jsonish";

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-grammar-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

fn url(dir: &Path) -> String {
    let p = dir.display().to_string().replace('\\', "/");
    format!("file://{}{p}", if p.starts_with('/') { "" } else { "/" })
}

/// json's parser as a shared library, or `None` with why on stderr.
fn library(dir: &Path) -> Option<Vec<u8>> {
    let mut curl = std::process::Command::new("curl");
    if kawoosh_systems::spawn::output(curl.arg("--version")).is_err() {
        eprintln!("no curl: skipped");
        return None;
    }
    let registry = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")))
        .map(|c| c.join("registry/src"))?;
    let mut src = None;
    for index in std::fs::read_dir(registry).ok()?.flatten() {
        for krate in std::fs::read_dir(index.path()).ok()?.flatten() {
            let name = krate.file_name().to_string_lossy().into_owned();
            if name.starts_with("tree-sitter-json-") && krate.path().join("src/parser.c").is_file()
            {
                src = Some(krate.path().join("src"));
            }
        }
    }
    let Some(src) = src else {
        eprintln!("no tree-sitter-json source in the cargo registry: skipped");
        return None;
    };
    let lib = dir.join(format!("built.{}", std::env::consts::DLL_EXTENSION));
    let mut cc = std::process::Command::new("cc");
    cc.args(["-shared", "-fPIC", "-O0", "-o"])
        .arg(&lib)
        .arg("-I")
        .arg(&src)
        .arg(src.join("parser.c"));
    let built = kawoosh_systems::spawn::status(&mut cc);
    match built {
        Ok(s) if s.success() => std::fs::read(&lib).ok(),
        other => {
            eprintln!("cc did not build the parser ({other:?}): skipped");
            None
        }
    }
}

/// The revision and the highlights of [`base`]'s release.
const REV: &str = "0123456789abcdef0123456789abcdef01234567";
const HIGHLIGHTS: &str = "(string) @string\n(number) @number\n(pair key: (string) @property)\n";

/// A base at `dir` holding [`NAME`], as first released.
fn base(dir: &Path, lib: &[u8]) -> String {
    release(dir, lib, REV, HIGHLIGHTS)
}

/// A base at `dir` holding [`NAME`] at `rev` with `highlights`: its
/// archive, rows stored as they are, and the manifest naming it.
fn release(dir: &Path, lib: &[u8], rev: &str, highlights: &str) -> String {
    let archive = dir.join(format!("{NAME}.sqlar"));
    let _ = std::fs::remove_file(&archive);
    let db = rusqlite::Connection::open(&archive).unwrap();
    db.execute_batch(
        "CREATE TABLE sqlar(name TEXT PRIMARY KEY, mode INT, mtime INT, sz INT, data BLOB);",
    )
    .unwrap();
    let here = format!(
        "lib/{}.{}",
        kawoosh_systems::grammars::target(),
        std::env::consts::DLL_EXTENSION
    );
    let files: [(&str, &[u8]); 4] = [
        (&here, lib),
        ("queries/highlights.scm", highlights.as_bytes()),
        (
            "queries/tags.scm",
            b"(pair key: (string) @name) @definition.field\n",
        ),
        ("LICENSE", b"MIT"),
    ];
    for (name, data) in files {
        db.execute(
            "INSERT INTO sqlar VALUES (?1, 33188, 0, ?2, ?3)",
            rusqlite::params![name, data.len() as i64, data],
        )
        .unwrap();
    }
    drop(db);
    let bytes = std::fs::read(&archive).unwrap();
    let manifest = serde_json::json!({
        "format": 1,
        "targets": [kawoosh_systems::grammars::target()],
        "grammars": { NAME: {
            "extensions": [NAME], "aliases": ["jsh"],
            "repo": "https://example.com/json", "rev": rev,
            "license": "MIT", "symbol": "tree_sitter_json", "abi": 14,
            "archive": format!("{NAME}.sqlar"), "size": bytes.len(),
            "blake3": blake3::hash(&bytes).to_hex().to_string(),
        }},
    });
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    url(dir)
}

fn app_with(d: &mut Drive, data: &Path, bases: &[String]) -> Kawoosh {
    let mut app = Kawoosh::new("t", "hello\n");
    app.load_grammars(data);
    let urls = bases.iter().map(|b| Setting::Str(b.clone())).collect();
    app.ed
        .settings
        .set(Layer::User, "grammars.urls", Setting::List(urls));
    d.frame(&mut app);
    app
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

/// Frames until `done` holds, letting the install's thread say its
/// steps.
fn until(d: &mut Drive, app: &mut Kawoosh, what: &str, done: impl Fn(&Kawoosh) -> bool) {
    // Even an up-to-date source runs Git to check the revision. Allow
    // the subprocess to finish on a busy Windows test runner.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        d.frame(app);
        if done(app) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never: {what}; the message is {:?}", app.ed.message);
}

fn tokens(app: &Kawoosh) -> Vec<Token> {
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    buf.runs(SYNTAX_LAYER, 0..buf.len())
        .iter()
        .map(|r| Token::from_style(r.style))
        .collect()
}

fn notes(app: &Kawoosh, level: Level) -> Vec<String> {
    app.notes
        .shown
        .iter()
        .filter(|s| s.level == level)
        .map(|s| s.text.clone())
        .collect()
}

/// What the build's manifest lists and does not link is a language of
/// files from launch: detected and nameable, with no grammar.
#[test]
fn a_listed_language_is_one_of_files_until_installed() {
    let t = temp("listed");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &t.join("grammars"), &[]);
    assert!(app.grammars.listed.contains_key("zig"));
    assert_eq!(app.languages.detect(Path::new("build.zig"), ""), "zig");
    assert_eq!(
        app.languages.detect(Path::new("Dockerfile"), ""),
        "dockerfile"
    );
    assert!(
        app.languages
            .by_name("rb")
            .is_some_and(|l| l.name == "ruby")
    );
    assert!(!app.languages.has_grammar("zig"));
    // Its comment tokens come with the listing (comments.md round 3):
    // the built-in manifest is r7's or later.
    assert_eq!(
        app.ed
            .settings
            .layer_value(Layer::Default, "language.zig.comment"),
        Some(&Setting::Str("//".into()))
    );
    assert_eq!(
        app.ed
            .settings
            .layer_value(Layer::Default, "language.html.comment_block"),
        Some(&Setting::List(vec![
            Setting::Str("<!--".into()),
            Setting::Str("-->".into())
        ]))
    );
    // And how its files indent, where its tools insist: r9's or later.
    for lang in ["make", "odin"] {
        assert_eq!(
            app.ed
                .settings
                .layer_value(Layer::Default, &format!("language.{lang}.expandtab")),
            Some(&Setting::Bool(false)),
            "{lang}'s tabs"
        );
        assert_eq!(
            app.ed
                .settings
                .layer_value(Layer::Default, &format!("language.{lang}.tabstop")),
            Some(&Setting::Int(4))
        );
    }
    assert_eq!(
        app.languages.detect(Path::new("sub/GNUmakefile"), ""),
        "make"
    );
    // A name the build links is not listed, and keeps its grammar.
    assert!(!app.grammars.listed.contains_key("rust") && app.languages.has_grammar("rust"));
    ex(&mut d, &mut app, "grammar install rust");
    assert_eq!(app.ed.message, "grammar: rust is built in");
    assert!(app.grammars.installing.is_empty());
    std::fs::remove_dir_all(t).ok();
}

/// Listing the languages at launch is no news: with the `log` macros
/// hooked as the app has them, the corner stays empty — a line a
/// language was what the first window showed. The bundled plugins load
/// as at launch: `man.lua`'s `man` language said "language man: no
/// grammar" every time (2026-10-07).
#[test]
fn the_languages_are_listed_without_a_word() {
    let t = temp("quiet");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    app.log_sink = kawoosh::logger::Logger::install(app.wake_handle(), Level::Debug);
    assert!(
        app.log_sink.is_some(),
        "the test's own process, so its own logger"
    );
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&t.join("grammars"));
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(app.grammars.listed.len() >= 8);
    assert_eq!(notes(&app, Level::Info), Vec::<String>::new());
    assert_eq!(d.corner_texts(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

/// `:grammar install NAME`: fetched from the base, checked, written
/// out and loaded — an open file of the language is claimed and
/// painted without a restart or a progress notification. The next
/// launch finds it with no base at all.
#[test]
fn an_install_colours_an_open_file_and_is_there_at_the_next_launch() {
    let t = temp("install");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    let file = t.join("a.jsonish");
    std::fs::write(&file, "{\"a\": 1}\n").unwrap();

    let mut d = Drive::new(900.0, 500.0);
    // A project's word on where grammars come from is passed over.
    let mut app = app_with(&mut d, &data, &[at]);
    let nowhere = Setting::List(vec![Setting::Str(url(&t.join("nowhere")))]);
    app.ed
        .settings
        .set(Layer::Project, "grammars.urls", nowhere);
    app.open(&file);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, "text");

    ex(&mut d, &mut app, "grammar install jsonish");
    assert!(app.grammars.installing.contains(NAME));
    until(&mut d, &mut app, "installed", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    assert_eq!(app.ed.message, "grammar: jsonish installed (0123456789ab)");
    assert!(app.languages.has_grammar(NAME));
    assert_eq!(
        &*app.ed.buffer_of(v).language,
        NAME,
        "the open file, claimed"
    );
    assert!(app.notes.progress.is_empty());
    app.wait_for_syntax();
    d.frame(&mut app);
    let seen = tokens(&app);
    assert!(
        seen.contains(&Token::Property) && seen.contains(&Token::Number),
        "painted by the installed grammar's query: {seen:?}"
    );
    let warned = notes(&app, Level::Warn);
    assert!(
        warned.len() == 1 && warned[0].contains("grammars.urls in a project's settings"),
        "{warned:?}"
    );
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert_eq!(d.warnings(), Vec::<String>::new());

    // The next launch, with nothing to fetch from.
    std::fs::remove_dir_all(&remote).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[]);
    assert!(app.languages.has_grammar(NAME) && app.grammars.installed.contains_key(NAME));
    assert!(app.languages.by_name("jsh").is_some_and(|l| l.name == NAME));
    app.open(&file);
    d.frame(&mut app);
    app.wait_for_syntax();
    d.frame(&mut app);
    assert!(tokens(&app).contains(&Token::Property));
    std::fs::remove_dir_all(t).ok();
}

/// An install that cannot be is an error under `grammar` saying why,
/// leaving the language as it was.
#[test]
fn an_install_that_fails_says_why() {
    let t = temp("fails");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[at]);

    ex(&mut d, &mut app, "grammar install nim");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    let errors = notes(&app, Level::Error);
    assert!(
        errors.len() == 1
            && errors[0].starts_with("nim was not installed: ")
            && errors[0].ends_with("has no grammar nim"),
        "{errors:?}"
    );
    assert!(app.notes.progress.is_empty() && app.languages.get("nim").is_none());

    let r = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("Open log"))
        .expect("grammar log action")
        .rect;
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    let log = app.ed.buffer_of(app.focused_view().unwrap());
    assert_eq!(log.name, "*grammar logs*");
    assert!(log.read_only && log.text().contains("has no grammar nim"));
    assert!(!app.notes.shown.iter().any(|s| s.level == Level::Error));
    ex(&mut d, &mut app, "close");

    // An archive that is not the one its manifest names.
    std::fs::write(remote.join(format!("{NAME}.sqlar")), b"something else").unwrap();
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    let errors = notes(&app, Level::Error);
    assert!(
        errors.last().unwrap().contains("its manifest says"),
        "{errors:?}"
    );
    assert!(!app.languages.has_grammar(NAME) && app.grammars.installed.is_empty());

    // A release with no library for this machine, of a grammar whose
    // source the list names: the other way in is said.
    base(&remote, &lib);
    let manifest = std::fs::read_to_string(remote.join("manifest.json")).unwrap();
    let elsewhere = manifest.replace(&kawoosh_systems::grammars::target(), "some-other");
    std::fs::write(remote.join("manifest.json"), elsewhere).unwrap();
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    let errors = notes(&app, Level::Error);
    assert!(
        errors.last().unwrap().contains("builds no libraries for")
            && errors
                .last()
                .unwrap()
                .ends_with("`:grammar build jsonish` builds it here"),
        "{errors:?}"
    );
    std::fs::remove_dir_all(t).ok();
}

/// The CPU time this thread has had, which other processes do not
/// stretch.
#[cfg(unix)]
fn thread_cpu() -> std::time::Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec for the call to fill.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(ok, 0);
    std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(windows)]
fn thread_cpu() -> std::time::Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
    // SAFETY: the current thread's pseudo-handle, four FILETIMEs to fill.
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(ok, 0);
    let ticks = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    // FILETIME counts 100 ns.
    std::time::Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

/// An install's grammar is loaded on the install's thread — the library
/// opened, its queries compiled — and the frame its end lands in only
/// takes it in: done there, a big grammar's queries and a new library's
/// first open (which macOS checks, a quarter of a second for a small
/// one) froze the window for as long. Counted in the frame's CPU time
/// against what loading the same grammar takes here, so a busy machine
/// stretches neither: a release whose highlights are a heavy query, and
/// the frame the install ends in spends under a quarter of its load.
#[test]
fn an_install_s_grammar_is_loaded_off_the_frame() {
    let t = temp("off-frame");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    let Some(lib) = library(&t) else { return };
    // A thousand nested patterns, each with a string of its own:
    // tree-sitter's analysis of them takes a fifth of a second here (the
    // frame without it, a millisecond or two).
    let heavy: String = (0..1000)
        .map(|i| {
            format!(
                "(object (pair key: (string (string_content) @property) value: (array (object (pair key: (string) @string value: (number) @number)))) (#eq? @property \"k{i}\"))\n"
            )
        })
        .collect();
    let at = release(&remote, &lib, REV, &heavy);

    // What the load costs on this thread: the same library and query.
    let here = t.join("here");
    std::fs::create_dir_all(here.join("queries")).unwrap();
    let file = format!("{NAME}.{}", std::env::consts::DLL_EXTENSION);
    std::fs::write(here.join(&file), &lib).unwrap();
    std::fs::write(here.join("queries/highlights.scm"), &heavy).unwrap();
    let said = kawoosh_languages::Locate {
        path: Some(here.clone()),
        symbol: Some("tree_sitter_json".into()),
        ..Default::default()
    };
    let found = kawoosh_languages::Library::find(NAME, &said, None)
        .unwrap()
        .unwrap();
    let before = thread_cpu();
    found.load().unwrap();
    let load = thread_cpu() - before;
    assert!(
        load > std::time::Duration::from_millis(40),
        "the query is to cost its load something: {load:?}"
    );

    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[at]);
    ex(&mut d, &mut app, "grammar install jsonish");
    let mut last = std::time::Duration::ZERO;
    for _ in 0..1000 {
        let before = thread_cpu();
        d.frame(&mut app);
        last = thread_cpu() - before;
        if app.grammars.installed.contains_key(NAME) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        app.grammars.installed.contains_key(NAME),
        "never installed: {:?}",
        app.ed.message
    );
    assert!(app.languages.has_grammar(NAME), "{:?}", app.ed.message);
    assert!(
        last < load / 4,
        "the frame the install ended in took {last:?} of the thread, the grammar's load {load:?}"
    );
}

/// `grammars.urls` is one list of the bases, in order, a URL said twice
/// counted once: a grammar several list is the first's, one only a
/// later base lists is there to install too, and an install falls
/// through to the next base that has it when the first does not
/// answer — the grammar saying where it came from, in
/// `kawoosh.grammars.list()` as on disk. With the first back, an update
/// takes it from there again.
#[test]
fn the_bases_are_one_list_and_a_grammar_comes_from_the_first_that_has_it() {
    let t = temp("urls");
    let (a, b, data) = (t.join("a"), t.join("b"), t.join("grammars"));
    for dir in [&a, &b, &data] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let Some(lib) = library(&t) else { return };
    let at_a = base(&a, &lib);
    // b's release is another build: another revision, another archive.
    const B_REV: &str = "fedcba9876543210fedcba9876543210fedcba98";
    let at_b = release(&b, &lib, B_REV, "(pair key: (string) @property)\n");
    // And b lists one a does not, out of the same archive.
    let path = b.join("manifest.json");
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut other = m["grammars"][NAME].clone();
    other["extensions"] = serde_json::json!(["jsonier"]);
    other["aliases"] = serde_json::json!([]);
    m["grammars"]["jsonier"] = other;
    std::fs::write(&path, m.to_string()).unwrap();

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&data);
    let urls = [at_a.clone(), at_b.clone(), format!("{at_a}/")]
        .into_iter()
        .map(Setting::Str)
        .collect();
    app.ed
        .settings
        .set(Layer::User, "grammars.urls", Setting::List(urls));
    d.frame(&mut app);
    let base_of = |app: &mut Kawoosh, name: &str| {
        lua(
            app,
            &format!(
                "for _, g in ipairs(kawoosh.grammars.list()) do \
                 if g.name == '{name}' then kawoosh.echo(g.state .. ' ' .. g.rev .. ' ' .. g.base) end end"
            ),
        )
    };
    // Each with how many times it was said: the same words twice are
    // one note, counted.
    let warned = |app: &Kawoosh| -> Vec<(String, u32)> {
        app.notes
            .shown
            .iter()
            .filter(|s| s.level == Level::Warn && s.text.starts_with("a base did not answer"))
            .map(|s| (s.text.clone(), s.count))
            .collect()
    };

    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "the list landed", |a| !a.grammars.listing);
    assert_eq!(
        base_of(&mut app, NAME),
        format!("available 0123456789ab {at_a}"),
        "the first's"
    );
    assert_eq!(
        base_of(&mut app, "jsonier"),
        format!("available fedcba987654 {at_b}"),
        "a later base's own is listed too"
    );
    assert_eq!(app.languages.detect(Path::new("x.jsonier"), ""), "jsonier");

    // a down: the install is b's, and says so.
    let gone = t.join("a-gone");
    std::fs::rename(&a, &gone).unwrap();
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    assert_eq!(app.ed.message, "grammar: jsonish installed (fedcba987654)");
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert_eq!(
        base_of(&mut app, NAME),
        format!("installed fedcba987654 {at_b}")
    );
    let on_disk = kawoosh_systems::grammars::installed_one(&data, NAME).unwrap();
    assert_eq!(on_disk.row.base, at_b, "grammar.json says it");

    // The list fetched with a down: said once, the URL being one base,
    // and a's grammars listed as they were.
    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "the list landed", |a| {
        !a.grammars.listing && a.grammars.installing.is_empty()
    });
    let said = warned(&app);
    assert!(
        said.len() == 1 && said[0].0.contains("a/manifest.json") && said[0].1 == 1,
        "{said:?}"
    );
    assert_eq!(app.grammars.listed[NAME].base, at_a);
    assert_eq!(
        app.ed.message,
        "grammar: jsonish is up to date (fedcba987654)"
    );

    // a back: an update takes jsonish from it.
    std::fs::rename(&gone, &a).unwrap();
    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "updated from a", |a| {
        a.ed.message.starts_with("grammar: jsonish updated")
    });
    assert_eq!(
        app.ed.message,
        "grammar: jsonish updated (fedcba987654 → 0123456789ab)"
    );
    assert_eq!(
        base_of(&mut app, NAME),
        format!("installed 0123456789ab {at_a}")
    );
    assert_eq!(warned(&app).len(), 1, "nothing more said");
    std::fs::remove_dir_all(t).ok();
}

/// The releases themselves, over the network: `zig` from the bases the
/// settings ship with, loaded and painting. Only when asked for
/// (`KAWOOSH_GRAMMARS_LIVE=1`): it needs the two hosts up.
#[test]
fn the_released_grammars_install_from_the_shipped_bases() {
    if std::env::var_os("KAWOOSH_GRAMMARS_LIVE").is_none() {
        return;
    }
    let t = temp("live");
    let file = t.join("build.zig");
    std::fs::write(
        &file,
        "const std = @import(\"std\");\npub fn main() void {}\n",
    )
    .unwrap();
    for skip in 0..2 {
        // Each base alone, so both are known to answer.
        let data = t.join(format!("grammars-{skip}"));
        let mut d = Drive::new(900.0, 500.0);
        let mut app = Kawoosh::new("t", "hello\n");
        app.load_grammars(&data);
        let shipped = app
            .ed
            .settings
            .get("grammars.urls")
            .unwrap()
            .as_list()
            .unwrap()
            .to_vec();
        assert_eq!(shipped.len(), 2);
        let one = Setting::List(vec![shipped[skip].clone()]);
        app.ed.settings.set(Layer::User, "grammars.urls", one);
        app.open(&file);
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert_eq!(
            &*app.ed.buffer_of(v).language,
            "zig",
            "listed in the build's manifest"
        );
        assert!(tokens(&app).is_empty());
        ex(&mut d, &mut app, "grammar install zig");
        for _ in 0..6000 {
            d.frame(&mut app);
            if app.grammars.installing.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            notes(&app, Level::Error),
            Vec::<String>::new(),
            "{:?}",
            shipped[skip]
        );
        assert!(app.languages.has_grammar("zig"), "{}", app.ed.message);
        app.wait_for_syntax();
        d.frame(&mut app);
        let seen = tokens(&app);
        assert!(
            seen.contains(&Token::Keyword) && seen.contains(&Token::String),
            "{seen:?}"
        );
        eprintln!("{:?}: {}", shipped[skip].as_str(), app.ed.message);
    }

    // A listed grammar built here instead, from its repository at the
    // list's revision, with git and this machine's compiler.
    let kdl = t.join("a.kdl");
    std::fs::write(&kdl, "node \"value\" key=1\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    app.load_grammars(&t.join("grammars-built"));
    app.open(&kdl);
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammar build kdl");
    for _ in 0..6000 {
        d.frame(&mut app);
        if app.grammars.installing.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert!(
        app.ed.message.starts_with("grammar: kdl built (")
            && app.grammars.installed["kdl"].row.built,
        "{}",
        app.ed.message
    );
    until(&mut d, &mut app, "painted", |a| !tokens(a).is_empty());
    eprintln!("{}", app.ed.message);

    // An installed grammar brings its indent query: a line opened under
    // a Ruby `def`, where no bracket says anything, is a level in.
    let ruby = t.join("a.rb");
    std::fs::write(&ruby, "def area\nend\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    app.load_grammars(&t.join("grammars-ruby"));
    app.open(&ruby);
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammar install ruby");
    until(&mut d, &mut app, "ruby installed", |a| {
        a.grammars.installed.contains_key("ruby")
    });
    app.wait_for_syntax();
    d.frame(&mut app);
    d.keys(&mut app, "ox");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let text = app.ed.buffer_of(v).text();
    let line = text.lines().nth(1).unwrap();
    assert!(
        line.ends_with('x') && line.len() > 1 && line.trim_start() == "x",
        "indented under the def: {text:?}"
    );
    std::fs::remove_dir_all(t).ok();
}

/// Five released grammars over the network, in one session: two with
/// no scanner (zig, java) and three whose scanner is C (ruby, html,
/// php), each loaded and painting a file of its own; a bare update that
/// finds them all up to date; and one removed while its library is
/// loaded, then installed again (`KAWOOSH_GRAMMARS_LIVE=1`). Run on
/// Windows 2026-10-03, where zig's mingw-built libraries had not been
/// loaded by an MSVC kawoosh before.
#[test]
fn several_released_grammars_paint_update_and_come_back() {
    if std::env::var_os("KAWOOSH_GRAMMARS_LIVE").is_none() {
        return;
    }
    let t = temp("live-several");
    let samples = [
        ("zig", "a.zig", "const x = \"s\";\npub fn main() void {}\n"),
        ("java", "A.java", "class A { String s = \"s\"; }\n"),
        ("ruby", "a.rb", "def area\n  \"s\"\nend\n"),
        ("html", "a.html", "<p class=\"s\">hi</p>\n"),
        ("php", "a.php", "<?php\nfunction f() { return \"s\"; }\n"),
    ];
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    app.load_grammars(&t.join("grammars"));
    d.frame(&mut app);
    let settle = |d: &mut Drive, app: &mut Kawoosh, what: &str| {
        for _ in 0..6000 {
            d.frame(app);
            if app.grammars.installing.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never: {what}; the message is {:?}", app.ed.message);
    };
    for (name, file, text) in samples {
        let path = t.join(file);
        std::fs::write(&path, text).unwrap();
        app.open(&path);
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert_eq!(&*app.ed.buffer_of(v).language, name);
        ex(&mut d, &mut app, &format!("grammar install {name}"));
        settle(&mut d, &mut app, name);
        assert_eq!(notes(&app, Level::Error), Vec::<String>::new(), "{name}");
        assert!(app.languages.has_grammar(name), "{}", app.ed.message);
        until(&mut d, &mut app, name, |a| {
            let seen = tokens(a);
            (seen.contains(&Token::Keyword) || seen.contains(&Token::Tag))
                && seen.contains(&Token::String)
        });
        eprintln!("{name}: {}", app.ed.message);
    }

    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "the list landed", |a| !a.grammars.listing);
    settle(&mut d, &mut app, "the update");
    assert!(
        app.ed
            .message
            .starts_with("grammar: 5 installed, up to date"),
        "{}",
        app.ed.message
    );

    // Ruby's file on show, its library loaded: removed, and back.
    app.open(&t.join("a.rb"));
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammar remove ruby");
    assert_eq!(app.ed.message, "grammar: ruby removed");
    for _ in 0..5 {
        d.frame(&mut app);
    }
    assert!(tokens(&app).is_empty());
    assert!(!t.join("grammars/ruby").exists(), "its directory gone");
    ex(&mut d, &mut app, "grammar install ruby");
    settle(&mut d, &mut app, "ruby again");
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    until(&mut d, &mut app, "ruby painted again", |a| {
        tokens(a).contains(&Token::Keyword)
    });
    std::fs::remove_dir_all(t).ok();
}

/// A project may suppress the button, but cannot request an auto-install.
#[test]
fn missing_grammars_are_offered_quietly_on_the_status_line() {
    let t = temp("ask");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &t.join("grammars"), &[]);
    let open = |d: &mut Drive, app: &mut Kawoosh, name: &str| {
        let file = t.join(name);
        std::fs::write(&file, "x\n").unwrap();
        app.open(&file);
        d.frame(app);
        d.frame(app);
    };
    open(&mut d, &mut app, "a.zig");
    assert!(d.rect("grammar install zig").is_some());
    assert!(
        app.notes
            .shown
            .iter()
            .all(|s| s.source.as_deref() != Some("grammar"))
    );
    open(&mut d, &mut app, "b.zig");
    assert!(d.rect("grammar install zig").is_some(), "still available");

    let word = |w: &str| Setting::Str(w.into());
    app.ed
        .settings
        .set(Layer::Project, "grammars.install", word("never"));
    open(&mut d, &mut app, "a.rb");
    assert!(d.rect("grammar install ruby").is_none());
    assert!(d.rect("grammar install zig").is_none());
    app.ed
        .settings
        .set(Layer::Project, "grammars.install", word("auto"));
    open(&mut d, &mut app, "Dockerfile");
    assert!(d.rect("grammar install dockerfile").is_some());
    assert!(app.grammars.installing.is_empty());

    app.ed
        .settings
        .set(Layer::Project, "grammars.install", word("ask"));
    app.ed
        .settings
        .set(Layer::User, "grammars.install", word("never"));
    open(&mut d, &mut app, "a.java");
    assert!(d.rect("grammar install java").is_none());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

#[test]
fn dismissing_a_grammar_is_local_to_the_language_and_survives_restart() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("main.zig");
    std::fs::write(&file, "").unwrap();
    let open = || {
        let mut d = Drive::new(420., 400.);
        let mut app = app_with(&mut d, &t.path().join("grammars"), &[]);
        app.open_store(Some(&t.path().join("state.db")));
        app.open(&file);
        d.frame(&mut app);
        d.frame(&mut app);
        (d, app)
    };
    {
        let (mut d, mut app) = open();
        let r = d.rect("grammar install zig").unwrap();
        assert!(d.rect("dismiss").is_none());
        d.move_to(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
        let close = d.rect("dismiss").expect("hover reveals a close button");
        assert!(close.x >= r.x + r.w);
        assert_eq!(d.rect("grammar install zig").unwrap(), r);
        d.move_to(&mut app, close.x + close.w / 2., close.y + close.h / 2.);
        assert!(d.rect("dismiss").is_some());
        d.click(&mut app, close.x + close.w / 2., close.y + close.h / 2.);
        assert!(app.grammars.installing.is_empty());
        assert!(d.rect("grammar install zig").is_none());
        let ruby = t.path().join("main.rb");
        std::fs::write(&ruby, "").unwrap();
        app.open(&ruby);
        d.frame(&mut app);
        d.frame(&mut app);
        assert!(d.rect("grammar install ruby").is_some());
    }
    {
        let (mut d, mut app) = open();
        assert!(d.rect("grammar install zig").is_none());
        ex(&mut d, &mut app, "suggestions reset");
        assert!(d.rect("grammar install zig").is_some());
        app.ed.settings.set(
            Layer::User,
            "grammars.install",
            Setting::Str("never".into()),
        );
        d.frame(&mut app);
        assert!(d.rect("grammar install zig").is_none());
    }
    assert!(open().0.rect("grammar install zig").is_some());
}

#[test]
fn statusline_installs_a_missing_grammar_and_retries_a_failed_download() {
    let t = temp("statusline");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    std::fs::copy(remote.join("manifest.json"), data.join("manifest.json")).unwrap();
    std::fs::remove_file(remote.join("jsonish.sqlar")).unwrap();
    let file = t.join("a.jsonish");
    std::fs::write(&file, "{\"a\": 1}\n").unwrap();
    let mut d = Drive::new(420.0, 400.0);
    let mut app = app_with(&mut d, &data, &[at]);
    app.open(&file);
    d.frame(&mut app);
    d.frame(&mut app);
    let view = app.focused_view();
    let click = |d: &mut Drive, app: &mut Kawoosh| {
        let r = d.rect("grammar install jsonish").expect("grammar button");
        assert_eq!(r.y, d.rect("statusline").unwrap().y);
        d.click(app, r.x + r.w / 2., r.y + r.h / 2.);
        assert!(app.grammars.installing.contains(NAME));
        let key = d
            .key_named("Installing jsonish grammar · fetching · Open live log")
            .expect("progress ring");
        let progress = d.rect_of(key).unwrap();
        assert_eq!(progress.w, r.w, "the button keeps its width");
        assert!(app.notes.progress.is_empty());
        assert!(d.rect("grammar install jsonish").is_none());
        assert_eq!(view, app.focused_view());
    };
    click(&mut d, &mut app);
    until(&mut d, &mut app, "failed", |a| {
        !notes(a, Level::Error).is_empty()
    });
    base(&remote, &lib);
    assert!(d.rect("grammar install jsonish").is_some());
    let r = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("Retry"))
        .expect("retry action")
        .rect;
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    until(&mut d, &mut app, "installed", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    app.wait_for_syntax();
    d.frame(&mut app);
    assert!(d.rect("grammar install jsonish").is_none());
    assert!(tokens(&app).contains(&Token::Property));
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

/// A background check is opt-in, quiet, and shared by ask and auto.
/// Enabling automatic updates takes the offer already on the line.
#[test]
fn grammar_updates_wait_for_personal_opt_in_and_auto_applies_an_offer_once() {
    let t = temp("background");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    let mut d = Drive::new(900., 500.);
    let mut app = app_with(&mut d, &data, &[at]);
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "installed", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    assert!(!app.grammars.listing);
    let next = "fedcba9876543210fedcba9876543210fedcba98";
    release(&remote, &lib, next, "(string) @string\n");
    let file = t.join("a.jsonish");
    std::fs::write(&file, "{}\n").unwrap();
    app.open(&file);
    let policy = |app: &mut Kawoosh, layer, value: &str| {
        app.ed
            .settings
            .set(layer, "grammars.update", Setting::Str(value.into()));
    };
    policy(&mut app, Layer::Project, "auto");
    d.frame(&mut app);
    assert!(!app.grammars.listing, "a project cannot start a check");
    policy(&mut app, Layer::User, "ask");
    policy(&mut app, Layer::Project, "never");
    d.frame(&mut app);
    assert!(!app.grammars.listing, "a project can suppress a check");
    policy(&mut app, Layer::Project, "auto");
    until(&mut d, &mut app, "checked", |a| {
        !a.grammars.listing && a.grammars.listed[NAME].rev == next
    });
    d.frame(&mut app);
    assert_eq!(app.grammars.installed[NAME].row.rev, REV);
    assert!(app.grammars.installing.is_empty());
    assert!(d.rect("grammar update jsonish").is_some());
    assert!(d.rect("grammar install jsonish").is_none());
    assert!(notes(&app, Level::Info).is_empty());
    let r = d.rect("grammar update jsonish").unwrap();
    d.move_to(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    let close = d.rect("dismiss").unwrap();
    d.click(&mut app, close.x + close.w / 2., close.y + close.h / 2.);
    policy(&mut app, Layer::User, "auto");
    d.frame(&mut app);
    assert!(app.grammars.installing.is_empty());
    assert_eq!(app.grammars.installed[NAME].row.rev, REV);
    assert!(d.rect("grammar update jsonish").is_none());
    ex(&mut d, &mut app, "suggestions reset");
    until(&mut d, &mut app, "auto-updated", |a| {
        a.grammars.installed[NAME].row.rev == next
    });
    d.frame(&mut app);
    assert!(d.rect("grammar update jsonish").is_none());
    assert!(app.grammars.installing.is_empty() && !app.grammars.listing);
    ex(&mut d, &mut app, "grammar logs");
    let log = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert_eq!(log.matches("Checking for grammar updates").count(), 1);
    std::fs::remove_dir_all(t).ok();
}

#[test]
fn a_checked_update_and_its_retry_reject_a_changed_mirror() {
    let t = temp("changed-mirror");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    let mut d = Drive::new(900., 500.);
    let mut app = app_with(&mut d, &data, &[at]);
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "installed", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    let next = "fedcba9876543210fedcba9876543210fedcba98";
    release(&remote, &lib, next, "(string) @string\n");
    app.ed
        .settings
        .set(Layer::User, "grammars.update", Setting::Str("ask".into()));
    until(&mut d, &mut app, "checked", |a| {
        a.grammars.listed[NAME].rev == next
    });
    release(
        &remote,
        &lib,
        "1111111111111111111111111111111111111111",
        "(number) @number\n",
    );
    ex(&mut d, &mut app, "grammar update jsonish");
    for retry in [false, true] {
        if retry {
            let r = d
                .core
                .nodes()
                .iter()
                .find(|n| n.text.as_deref() == Some("Retry"))
                .unwrap()
                .rect;
            d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
        }
        until(&mut d, &mut app, "rejected", |a| {
            a.grammars.installing.is_empty()
        });
        assert_eq!(app.grammars.installed[NAME].row.rev, REV);
        assert!(
            notes(&app, Level::Error)
                .iter()
                .any(|text| text.contains("checked archive"))
        );
    }
    ex(&mut d, &mut app, "grammar logs");
    let log = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert_eq!(log.matches("checked archive").count(), 2, "{log}");
    std::fs::remove_dir_all(t).ok();
}

#[test]
fn a_background_check_skips_local_builds_and_logs_network_failure_only_once() {
    let t = temp("background-failure");
    let mut d = Drive::new(900., 500.);
    let mut app = app_with(&mut d, &t.join("grammars"), &[]);
    app.ed
        .settings
        .set(Layer::User, "grammars.update", Setting::Str("auto".into()));
    d.frame(&mut app);
    assert!(!app.grammars.listing, "no installs to check");
    let mut row = app.grammars.listed["zig"].clone();
    row.built = true;
    app.grammars.installed.insert(
        "zig".into(),
        kawoosh_systems::grammars::Installed {
            row,
            dir: t.join("zig"),
        },
    );
    d.frame(&mut app);
    assert!(!app.grammars.listing, "no archives to check");
    app.grammars.installed.get_mut("zig").unwrap().row.built = false;
    until(&mut d, &mut app, "failed check", |a| !a.grammars.listing);
    assert!(notes(&app, Level::Error).is_empty());
    ex(&mut d, &mut app, "grammar logs");
    let log = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert_eq!(log.matches("the list was not fetched").count(), 1);
    assert_eq!(log.matches("Checking for grammar updates").count(), 1);
    std::fs::remove_dir_all(t).ok();
}

/// `auto` installs at the first file; `:grammar update` installs again
/// what its release moved and nothing else; `:grammar remove` takes
/// the grammar and its colours out, and the next launch has none.
#[test]
fn auto_installs_at_the_first_file_and_update_and_remove_follow() {
    let t = temp("auto");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    // The list a launch has from an earlier fetch names the language.
    std::fs::copy(remote.join("manifest.json"), data.join("manifest.json")).unwrap();
    let file = t.join("a.jsonish");
    std::fs::write(&file, "{\"a\": 1}\n").unwrap();

    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[at]);
    let auto = Setting::Str("auto".into());
    app.ed.settings.set(Layer::User, "grammars.install", auto);
    assert!(app.grammars.listed.contains_key(NAME));
    app.open(&file);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, NAME, "listed, so detected");
    until(&mut d, &mut app, "installed unasked", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    assert_eq!(app.ed.message, "grammar: jsonish installed (0123456789ab)");
    assert_eq!(
        notes(&app, Level::Info),
        Vec::<String>::new(),
        "not asked about"
    );
    app.wait_for_syntax();
    d.frame(&mut app);
    assert!(tokens(&app).contains(&Token::Number) && tokens(&app).contains(&Token::Property));

    // Nothing moved: nothing fetched but the list.
    ex(&mut d, &mut app, "grammar update jsonish");
    until(&mut d, &mut app, "the update ended", |a| {
        a.grammars.installing.is_empty()
    });
    assert_eq!(
        app.ed.message,
        "grammar: jsonish is up to date (0123456789ab)"
    );
    assert!(app.notes.progress.is_empty());

    // A release with another revision and a query that paints no number.
    release(
        &remote,
        &lib,
        "fedcba9876543210fedcba9876543210fedcba98",
        "(pair key: (string) @property)\n",
    );
    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "updated", |a| {
        a.ed.message.starts_with("grammar: jsonish updated")
    });
    assert_eq!(
        app.ed.message,
        "grammar: jsonish updated (0123456789ab → fedcba987654)"
    );
    // The buffer is parsed again with the grammar as it is now: the old
    // paint stands until that answer lands, so it is waited for.
    until(
        &mut d,
        &mut app,
        "painted by the new release's query",
        |a| {
            let seen = tokens(a);
            seen.contains(&Token::Property) && !seen.contains(&Token::Number)
        },
    );
    ex(&mut d, &mut app, "grammar update");
    until(&mut d, &mut app, "the list landed", |a| !a.grammars.listing);
    let more = app.grammars.listed.len() - 1;
    assert_eq!(
        app.ed.message,
        format!("grammar: 1 installed, up to date; {more} more to install")
    );
    assert!(app.grammars.installing.is_empty());
    ex(&mut d, &mut app, "grammar");
    assert_eq!(
        app.ed.message,
        format!("grammar: 1 installed (jsonish); {more} more to install")
    );

    ex(&mut d, &mut app, "grammar remove jsonish");
    assert_eq!(app.ed.message, "grammar: jsonish removed");
    assert!(!app.languages.has_grammar(NAME) && app.grammars.installed.is_empty());
    assert_eq!(
        &*app.ed.buffer_of(v).language,
        NAME,
        "its files are still its"
    );
    for _ in 0..5 {
        d.frame(&mut app);
    }
    assert!(tokens(&app).is_empty(), "the colours gone with it");
    assert!(
        app.grammars.installing.is_empty(),
        "and not installed again unasked"
    );
    assert!(!data.join(NAME).join("current").exists());
    ex(&mut d, &mut app, "grammar remove jsonish");
    assert_eq!(app.ed.message, "grammar: jsonish is not installed");
    ex(&mut d, &mut app, "grammar update jsonish");
    assert_eq!(
        app.ed.message,
        "grammar: jsonish is not installed (:grammar install jsonish)"
    );
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert_eq!(d.warnings(), Vec::<String>::new());

    // Installed again the same session, the same archive: the library
    // removed is still loaded — a process never lets one go — and on
    // Windows its file could not be deleted, so the directory its hash
    // names was not empty to be installed into.
    ex(&mut d, &mut app, "grammar install jsonish");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert_eq!(app.ed.message, "grammar: jsonish installed (fedcba987654)");
    until(&mut d, &mut app, "painted again", |a| {
        tokens(a).contains(&Token::Property)
    });
    ex(&mut d, &mut app, "grammar remove jsonish");
    assert_eq!(app.ed.message, "grammar: jsonish removed");
    drop(app);

    // Nothing of the grammar is left by the next launch but the list.
    // The libraries Windows would not delete were set aside, and stay
    // while this process has them loaded — a launch of its own takes
    // them out.
    let mut d = Drive::new(900.0, 500.0);
    let app = app_with(&mut d, &data, &[]);
    assert!(!app.languages.has_grammar(NAME) && app.grammars.listed.contains_key(NAME));
    let left: Vec<_> = std::fs::read_dir(&data)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with(".gone-"))
        .collect();
    assert_eq!(left, ["manifest.json"]);
    std::fs::remove_dir_all(t).ok();
}

/// `:grammars`, the pane: what is installed, what there is to install
/// and what is built in, read off `kawoosh.grammars.list()`; `j` `k`
/// walk it, `<CR>` installs the cursor's, `d` removes it, and one that
/// failed says why on its row — in a narrow window too, inside its
/// boxes.
#[test]
fn the_pane_lists_walks_installs_and_removes() {
    let t = temp("pane");
    let (remote, data) = (t.join("remote"), t.join("grammars"));
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let Some(lib) = library(&t) else { return };
    let at = base(&remote, &lib);
    std::fs::copy(remote.join("manifest.json"), data.join("manifest.json")).unwrap();

    let mut d = Drive::new(760.0, 700.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&data);
    let urls = Setting::List(vec![Setting::Str(at)]);
    app.ed.settings.set(Layer::User, "grammars.urls", urls);
    d.frame(&mut app);

    // The rows the cursor walks, as drawn, and one row's texts.
    let rows = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.label.clone())
            .filter_map(|l| l.strip_prefix("grammar ").map(str::to_string))
            .collect()
    };
    let row = |d: &Drive, name: &str| d.texts_under(&format!("grammar {name}")).join(" ");
    let all = |d: &Drive| d.texts_under("body").join(" ");

    ex(&mut d, &mut app, "grammars");
    d.frame(&mut app);
    let to_install = app.grammars.listed.len();
    let listed: Vec<String> = rows(&d).into_iter().take(to_install).collect();
    let mut sorted = listed.clone();
    sorted.sort();
    assert_eq!(listed, sorted, "by name");
    assert!(rows(&d).len() > to_install, "the built-in ones after");
    let at = listed.iter().position(|n| n == NAME).unwrap();
    let counts = |installed: usize| {
        format!(
            "{installed} installed · {} to install",
            to_install - installed
        )
    };
    assert!(all(&d).contains(&counts(0)), "{}", all(&d));
    assert!(
        all(&d).contains("built in") && row(&d, "rust").ends_with("built in"),
        "{}",
        all(&d)
    );
    assert_eq!(overflows(&d), Vec::<String>::new());

    // The cursor walked down to jsonish, its row scrolled into view:
    // its files, its size and its button. `<CR>` installs it, and it
    // moves up to the installed, at its revision, with no button.
    for _ in 0..at {
        d.press(&mut app, "j");
    }
    d.frame(&mut app);
    let jsonish = row(&d, NAME);
    assert!(
        jsonish.contains(".jsonish") && jsonish.contains("KiB") && jsonish.contains("install"),
        "{jsonish:?}"
    );
    d.press(&mut app, "<CR>");
    assert!(app.grammars.installing.contains(NAME), "{}", app.ed.message);
    until(&mut d, &mut app, "installed", |a| {
        a.grammars.installed.contains_key(NAME)
    });
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(rows(&d)[0], NAME, "the installed first");
    assert!(all(&d).contains(&counts(1)), "{}", all(&d));
    let jsonish = row(&d, NAME);
    assert!(
        jsonish.contains("0123456789ab") && !jsonish.contains("install"),
        "{jsonish:?}"
    );
    assert_eq!(overflows(&d), Vec::<String>::new());

    // `d` takes it out again; `d` on one that is not in says so.
    d.press(&mut app, "d");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "grammar: jsonish removed");
    d.frame(&mut app);
    assert!(row(&d, NAME).contains("install") && rows(&d)[at] == NAME);
    d.press(&mut app, "d");
    assert_eq!(
        app.ed.message,
        "grammars: nothing installed under the cursor"
    );

    // An install that fails says why on its row, with the way to try
    // it again.
    std::fs::write(remote.join(format!("{NAME}.sqlar")), b"something else").unwrap();
    d.press(&mut app, "i");
    until(&mut d, &mut app, "the install ended", |a| {
        a.grammars.installing.is_empty()
    });
    d.frame(&mut app);
    // The reason is the base's URL first; the harness reads a long
    // text's start.
    let body = all(&d);
    assert!(
        body.contains("jsonish .jsonish failed again file://"),
        "{body:?}"
    );
    let errors = notes(&app, Level::Error);
    assert!(
        errors.last().unwrap().contains("its manifest says"),
        "{errors:?}"
    );
    assert_eq!(overflows(&d), Vec::<String>::new());

    d.press(&mut app, "q");
    d.frame(&mut app);
    assert_eq!(rows(&d), Vec::<String>::new(), "closed");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

/// The grammars repository's indent queries, through the whole of it:
/// each grammar there with an `indents.scm`, installed from the
/// repository's own `dist` as a base, loaded as an install is, and its
/// sample reindented by the indenter — no line moves. Only when asked
/// (`KAWOOSH_GRAMMARS_REPO=PATH`, after `cargo run -- build` there):
/// the indenter is kawoosh's, so the repository cannot try this itself.
#[test]
fn the_repository_s_samples_reindent_as_they_are() {
    use kawoosh_languages::{Library, Locate};
    use kawoosh_systems::indent::{Unit, for_lines};
    let Some(repo) = std::env::var_os("KAWOOSH_GRAMMARS_REPO") else {
        return;
    };
    let repo = kawoosh_systems::fs::canonicalize(Path::new(&repo)).unwrap();
    let t = temp("repo");
    let base = [url(&repo.join("dist"))];
    // Every grammar: one whose queries are another's and more (objc's
    // are c's) has an indent query its own directory does not show.
    let mut names: Vec<String> = std::fs::read_dir(repo.join("grammars"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("grammar.toml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no grammars under {}", repo.display());
    let mut with_indents: Vec<&str> = Vec::new();
    let mut moved: Vec<String> = Vec::new();
    for name in &names {
        let installed =
            kawoosh_systems::grammars::install(name, &base, &t.join("grammars"), &|_| {})
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        let said = Locate {
            path: Some(installed.dir.clone()),
            symbol: Some(installed.row.symbol.clone()),
            ..Locate::default()
        };
        let grammar = Library::find(name, &said, None)
            .unwrap()
            .expect("the install's library")
            .load()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let Some(indents) = grammar.indents.as_ref() else {
            continue;
        };
        with_indents.push(name);
        let sample = std::fs::read_dir(repo.join("grammars").join(name))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_stem().is_some_and(|s| s == "sample") && p.is_file())
            .unwrap();
        let src = std::fs::read_to_string(&sample).unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&grammar.language).unwrap();
        let tree = parser.parse(&src, None).unwrap();
        let text = text_buffer::Buffer::with_text(src.as_bytes());
        // The sample's own unit: a tab, else its smallest indent.
        let width = src
            .lines()
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .filter(|n| *n > 0)
            .min()
            .unwrap_or(4);
        let unit = if src.lines().any(|l| l.starts_with('\t')) {
            Unit {
                text: "\t".into(),
                width: 4,
                tabstop: 4,
            }
        } else {
            Unit {
                text: " ".repeat(width),
                width,
                tabstop: width,
            }
        };
        let got = for_lines(indents, &tree, &text, 0..text.line_count(), &unit);
        for (i, (line, want)) in src.split('\n').zip(got).enumerate() {
            let own = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            if !line.trim().is_empty()
                && let Some(want) = want
                && want != own
            {
                moved.push(format!(
                    "{name}:{}: {own:?} -> {want:?}  {}",
                    i + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        moved.is_empty(),
        "lines that would move:\n{}",
        moved.join("\n")
    );
    assert!(with_indents.len() >= 30, "{with_indents:?}");
    eprintln!(
        "{} of {} grammars have an indent query, and their samples reindent as they are: {}",
        with_indents.len(),
        names.len(),
        with_indents.join(" ")
    );
    std::fs::remove_dir_all(t).ok();
}

/// A repository at `dir` holding json's parser, committed, with a
/// highlights query of its own: its path, as git reads it. `None`, with
/// why, where there is no git, no `cc` or no such source.
fn source_repo(t: &Path, dir: &Path) -> Option<String> {
    library(t)?;
    let registry = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")))
        .map(|c| c.join("registry/src"))?;
    let mut src = None;
    for index in std::fs::read_dir(registry).ok()?.flatten() {
        for krate in std::fs::read_dir(index.path()).ok()?.flatten() {
            let name = krate.file_name().to_string_lossy().into_owned();
            if name.starts_with("tree-sitter-json-") && krate.path().join("src/parser.c").is_file()
            {
                src = Some(krate.path().join("src"));
            }
        }
    }
    let src = src?;
    std::fs::create_dir_all(dir.join("src/tree_sitter")).unwrap();
    std::fs::create_dir_all(dir.join("queries")).unwrap();
    std::fs::copy(src.join("parser.c"), dir.join("src/parser.c")).unwrap();
    for header in std::fs::read_dir(src.join("tree_sitter"))
        .unwrap()
        .flatten()
    {
        std::fs::copy(
            header.path(),
            dir.join("src/tree_sitter").join(header.file_name()),
        )
        .unwrap();
    }
    std::fs::write(dir.join("queries/highlights.scm"), "(number) @number\n").unwrap();
    std::fs::write(dir.join("LICENSE"), "MIT").unwrap();
    let git = |args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args);
        kawoosh_systems::spawn::status(&mut cmd).is_ok_and(|s| s.success())
    };
    if !git(&["init", "-q", "-b", "main"]) {
        eprintln!("no git: skipped");
        return None;
    }
    assert!(git(&["add", "-A"]) && git(&["commit", "-q", "-m", "a grammar"]));
    Some(dir.display().to_string())
}

/// `:grammar build NAME`: a grammar of the user's own, named under
/// `grammars.sources` with its repository and its files, is a language
/// of files until it is built — fetched with git, compiled here — and
/// then painted, kept for the next launch, and up to date when asked
/// again. A project may name none.
#[test]
fn a_grammar_of_the_user_s_own_is_built_from_its_source() {
    let t = temp("build");
    let data = t.join("grammars");
    let Some(repo) = source_repo(&t, &t.join("upstream")) else {
        return;
    };
    let file = t.join("a.jsonb");
    std::fs::write(&file, "{\"a\": 1}\n").unwrap();
    let word = |w: &str| Setting::Str(w.into());
    let source = |repo: &str| {
        Setting::Table(
            [
                ("repo", word(repo)),
                ("rev", word("main")),
                ("symbol", word("tree_sitter_json")),
                ("extensions", Setting::List(vec![word("jsonb")])),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        )
    };

    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[]);
    // A project's word on what is built here is passed over.
    app.ed
        .settings
        .set(Layer::Project, "grammars.sources.sneaky", source(&repo));
    d.frame(&mut app);
    assert!(app.grammars.sources.is_empty() && app.languages.get("sneaky").is_none());
    ex(&mut d, &mut app, "grammar build sneaky");
    assert!(
        app.ed.message.starts_with("grammar: no source for sneaky"),
        "{}",
        app.ed.message
    );
    let warned = notes(&app, Level::Warn);
    assert!(
        warned.len() == 1 && warned[0].contains("grammars.sources in a project's settings"),
        "{warned:?}"
    );

    app.ed
        .settings
        .set(Layer::User, "grammars.sources.jsonb", source(&repo));
    app.open(&file);
    d.frame(&mut app);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, "jsonb", "its files are its");
    assert!(!app.languages.has_grammar("jsonb"));
    assert!(d.rect("grammar build jsonb").is_some());
    assert_eq!(
        notes(&app, Level::Info),
        Vec::<String>::new(),
        "nothing to install, so nothing asked"
    );

    ex(&mut d, &mut app, "grammar build jsonb");
    assert!(
        app.grammars.installing.contains("jsonb"),
        "{}",
        app.ed.message
    );
    until(&mut d, &mut app, "built", |a| {
        a.grammars.installed.contains_key("jsonb")
    });
    let installed = app.grammars.installed["jsonb"].clone();
    assert!(installed.row.built && installed.row.rev.len() == 40);
    assert_eq!(
        app.ed.message,
        format!("grammar: jsonb built ({})", &installed.row.rev[..12])
    );
    assert!(app.notes.progress.is_empty());
    until(&mut d, &mut app, "painted", |a| {
        tokens(a).contains(&Token::Number)
    });
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());

    // Asked again, at the same commit: nothing is compiled.
    ex(&mut d, &mut app, "grammar update jsonb");
    until(&mut d, &mut app, "the build ended", |a| {
        a.grammars.installing.is_empty()
    });
    assert_eq!(
        app.ed.message,
        format!(
            "grammar: jsonb is up to date ({})",
            &installed.row.rev[..12]
        )
    );
    assert_eq!(d.warnings(), Vec::<String>::new());

    // The next launch has it, with no source named at all.
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[]);
    assert!(app.languages.has_grammar("jsonb"));
    app.open(&file);
    d.frame(&mut app);
    until(&mut d, &mut app, "painted", |a| {
        tokens(a).contains(&Token::Number)
    });
    std::fs::remove_dir_all(t).ok();
}

/// A source that is a directory (`grammars.sources.NAME.dir`) is built
/// as it lies, no git in it: what is not committed too. Built again it
/// is compiled only when a file of it moved — a query edited is another
/// install, painted afresh.
#[test]
fn a_directory_is_built_as_it_lies() {
    let t = temp("dir");
    let data = t.join("grammars");
    let upstream = t.join("upstream");
    if source_repo(&t, &upstream).is_none() {
        return;
    }
    // Not a repository any more, and its query not what was committed.
    std::fs::remove_dir_all(upstream.join(".git")).unwrap();
    let file = t.join("a.jsond");
    std::fs::write(&file, "{\"a\": 1}\n").unwrap();
    let word = |w: &str| Setting::Str(w.into());
    let source = Setting::Table(
        [
            ("dir", word(&upstream.display().to_string())),
            ("symbol", word("tree_sitter_json")),
            ("extensions", Setting::List(vec![word("jsond")])),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    );

    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with(&mut d, &data, &[]);
    app.ed
        .settings
        .set(Layer::User, "grammars.sources.jsond", source);
    app.open(&file);
    d.frame(&mut app);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, "jsond");

    ex(&mut d, &mut app, "grammar build jsond");
    until(&mut d, &mut app, "built", |a| {
        a.grammars.installed.contains_key("jsond")
    });
    let first = app.grammars.installed["jsond"].clone();
    assert!(
        first
            .dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dir-"),
        "{}",
        first.dir.display()
    );
    assert_eq!(
        app.ed.message,
        format!("grammar: jsond built ({})", &first.row.rev[..12])
    );
    until(&mut d, &mut app, "painted", |a| {
        tokens(a).contains(&Token::Number)
    });
    assert!(!tokens(&app).contains(&Token::String));

    // Nothing of it moved: up to date, nothing compiled.
    ex(&mut d, &mut app, "grammar build jsond");
    until(&mut d, &mut app, "the build ended", |a| {
        a.grammars.installing.is_empty()
    });
    assert_eq!(
        app.ed.message,
        format!("grammar: jsond is up to date ({})", &first.row.rev[..12])
    );

    // The query edited where it lies: built again, and painted by it.
    std::fs::write(
        upstream.join("queries/highlights.scm"),
        "(string) @string\n",
    )
    .unwrap();
    ex(&mut d, &mut app, "grammar build jsond");
    until(&mut d, &mut app, "built again", |a| {
        a.grammars.installed["jsond"].dir != first.dir
    });
    let second = app.grammars.installed["jsond"].clone();
    assert_eq!(
        app.ed.message,
        format!(
            "grammar: jsond updated ({} → {})",
            &first.row.rev[..12],
            &second.row.rev[..12]
        )
    );
    until(&mut d, &mut app, "painted by the edited query", |a| {
        let seen = tokens(a);
        seen.contains(&Token::String) && !seen.contains(&Token::Number)
    });
    assert_eq!(notes(&app, Level::Error), Vec::<String>::new());
    assert_eq!(d.warnings(), Vec::<String>::new());

    // A directory that is not there says so: an absolute path, on
    // Windows too, where `/nowhere` is not one.
    let missing = t.join("tree-sitter-gone").display().to_string();
    let gone = Setting::Table([("dir".to_string(), word(&missing))].into_iter().collect());
    app.ed
        .settings
        .set(Layer::User, "grammars.sources.gone", gone);
    ex(&mut d, &mut app, "grammar build gone");
    until(&mut d, &mut app, "the build ended", |a| {
        a.grammars.installing.is_empty()
    });
    let errors = notes(&app, Level::Error);
    assert_eq!(
        errors,
        [format!("gone was not built: {missing}: no such directory")]
    );
    app.ed.settings.unset(Layer::User, "grammars.sources.gone");
    d.frame(&mut app);
    let r = d
        .core
        .nodes()
        .iter()
        .find(|n| n.text.as_deref() == Some("Retry"))
        .unwrap()
        .rect;
    d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
    until(&mut d, &mut app, "retried the original source", |a| {
        a.grammars.installing.is_empty() && notes(a, Level::Error) == errors
    });
    std::fs::remove_dir_all(t).ok();
}

/// In the pane a grammar of the user's own, which no release has an
/// archive of, says `build` where a listed one says `install`.
#[test]
fn a_grammar_that_can_only_be_built_says_so_in_the_pane() {
    let t = temp("pane-build");
    // Tall enough for every row to be on screen.
    let mut d = Drive::new(760.0, 4000.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&t.join("grammars"));
    let word = |w: &str| Setting::Str(w.into());
    let source = Setting::Table(
        [
            ("repo", word("https://example.com/tree-sitter-mine")),
            ("extensions", Setting::List(vec![word("mine")])),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    );
    app.ed
        .settings
        .set(Layer::User, "grammars.sources.mine", source);
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammars");
    d.frame(&mut app);
    let row = |d: &Drive, name: &str| d.texts_under(&format!("grammar {name}")).join(" ");
    let mine = row(&d, "mine");
    assert!(
        mine.contains(".mine") && mine.ends_with("build"),
        "{mine:?}"
    );
    let zig = row(&d, "zig");
    assert!(zig.ends_with("install"), "{zig:?}");
    assert_eq!(overflows(&d), Vec::<String>::new());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

fn lua(app: &mut Kawoosh, src: &str) -> String {
    app.run_lua_source("t", src);
    app.ed.message.clone()
}

/// The built-in grammars are rows of the pane, each tagged `built in`
/// with its files — c, which the releases list too, saying the linked
/// one is what is used — and `/` filters every part: what is typed
/// narrows the rows by a grammar's name or its files, the cursor on the
/// best match; `<Esc>` hands the keys back to the rows, which walk what
/// is shown, and `<Esc>` there empties the filter before it closes.
#[test]
fn the_pane_filters_by_name_and_file_and_tags_the_built_in() {
    let t = temp("pane-filter");
    // Tall enough for every row to be on screen.
    let mut d = Drive::new(760.0, 4000.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&t.join("grammars"));
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammars");
    d.frame(&mut app);
    let rows = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.label.clone())
            .filter_map(|l| l.strip_prefix("grammar ").map(str::to_string))
            .collect()
    };
    let row = |d: &Drive, name: &str| d.texts_under(&format!("grammar {name}")).join(" ");
    let all = |d: &Drive| d.texts_under("body").join(" ");
    let state = |app: &mut Kawoosh| {
        lua(
            app,
            "local s = kawoosh.grammars.state() \
             kawoosh.echo(s.query .. ' | ' .. s.cursor .. ' | ' .. table.concat(s.rows, ' '))",
        )
    };

    // Every grammar a row, the built-in ones last, each saying so.
    let whole = rows(&d);
    let built_in = app
        .grammars
        .shown
        .borrow()
        .iter()
        .filter(|g| g.state == "built in")
        .count();
    assert_eq!(whole.len(), app.grammars.listed.len() + built_in);
    let (zig, rust) = (
        whole.iter().position(|n| n == "zig").unwrap(),
        whole.iter().position(|n| n == "rust").unwrap(),
    );
    assert!(zig < rust, "{whole:?}");
    let rust_row = row(&d, "rust");
    assert!(
        rust_row.contains(".rs") && rust_row.ends_with("built in"),
        "{rust_row:?}"
    );
    let c = row(&d, "c");
    assert!(
        c.contains(".c .h built in") && c.ends_with("used over the release's c"),
        "{c:?}"
    );
    assert!(
        !row(&d, "lua").contains("release"),
        "only where a release lists it"
    );
    assert_eq!(overflows(&d), Vec::<String>::new());

    // `/`, then a name: the rows narrow as it is typed, the cursor on
    // the best, the count says how many of how many.
    d.press(&mut app, "/");
    d.press(&mut app, "zig");
    d.frame(&mut app);
    let shown = rows(&d);
    assert!(
        shown.contains(&"zig".to_string()) && shown.len() < whole.len(),
        "{shown:?}"
    );
    assert!(
        state(&mut app).starts_with("zig | zig | "),
        "{}",
        state(&mut app)
    );
    assert!(
        all(&d).contains(&format!("{} of {}", shown.len(), whole.len())),
        "{}",
        all(&d)
    );

    // A file: the built-in part is filtered too, and its row is the
    // best; `<Esc>` gives the keys to the rows, `k` walks what is shown.
    d.press(&mut app, "<C-u>.rs<Esc>");
    d.frame(&mut app);
    let shown = rows(&d);
    let s = state(&mut app);
    assert!(s.starts_with(".rs | rust | "), "{s}");
    let walk: Vec<String> = s
        .rsplit(" | ")
        .next()
        .unwrap()
        .split(' ')
        .map(str::to_string)
        .collect();
    assert_eq!(walk, shown, "the cursor walks what is shown");
    let at = walk.iter().position(|n| n == "rust").unwrap();
    if at > 0 {
        d.press(&mut app, "k");
        let s = state(&mut app);
        assert!(s.starts_with(&format!(".rs | {} | ", walk[at - 1])), "{s}");
        d.press(&mut app, "j");
    }
    // `⏎` on a built-in one says so, and fetches nothing.
    d.press(&mut app, "<CR>");
    assert_eq!(app.ed.message, "grammars: rust is built in");
    assert!(app.grammars.installing.is_empty());

    // Nothing matches: the pane says so.
    d.press(&mut app, "/");
    d.press(&mut app, "<C-u>qqqq<Esc>");
    d.frame(&mut app);
    assert_eq!(rows(&d), Vec::<String>::new());
    assert!(all(&d).contains("no grammar matches"), "{}", all(&d));
    assert_eq!(overflows(&d), Vec::<String>::new());

    // `<Esc>` on the rows empties the filter — every row again — and
    // then closes.
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert_eq!(rows(&d), whole);
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert_eq!(rows(&d), Vec::<String>::new(), "closed");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

/// The pane's head is its counts and its filter, under the title bar
/// that names it: no `grammars` of its own over them. The filter is the
/// list panes' line — `/`, the field, how many — drawn on the pane as
/// the fonts pane's is, not in a box of its own.
#[test]
fn the_head_is_the_counts_and_a_plain_filter_line_with_no_title_of_its_own() {
    let t = temp("pane-head");
    let mut d = Drive::new(760.0, 700.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&t.join("grammars"));
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammars");
    d.frame(&mut app);

    let body = d.texts_under("body");
    assert!(
        !body.iter().any(|s| s == "grammars"),
        "the title bar names the pane: {body:?}"
    );
    let built_in = app
        .grammars
        .shown
        .borrow()
        .iter()
        .filter(|g| g.state == "built in")
        .count();
    let counts = format!(
        "0 installed · {} to install · {built_in} built in",
        app.grammars.listed.len()
    );
    assert!(body.contains(&counts), "{body:?}");

    // From the field up to the pane's body, nothing paints a box.
    let nodes = d.core.nodes();
    let by_key: std::collections::HashMap<_, _> = nodes.iter().map(|n| (n.key, n)).collect();
    let field = nodes
        .iter()
        .find(|n| n.label.as_deref() == Some("field:lua:grammars/q"))
        .expect("the filter's field");
    let line = by_key[&field.parent.unwrap()];
    let mut at = Some(line);
    while let Some(n) = at {
        if n.label.as_deref() == Some("body") {
            break;
        }
        assert_eq!(n.bg.a, 0.0, "{:?} paints {:?}", n.label, n.bg);
        at = n.parent.and_then(|k| by_key.get(&k)).copied();
    }
    assert!(at.is_some(), "the field is in the body");
    let texts: Vec<String> = nodes
        .iter()
        .filter(|n| n.parent == Some(line.key))
        .filter_map(|n| n.text.clone())
        .collect();
    let all = app.grammars.listed.len() + built_in;
    assert_eq!(texts, ["/".to_string(), format!("{all} grammars")]);
    assert_eq!(overflows(&d), Vec::<String>::new());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}

/// `gg` and `G` take the cursor to the first row and the last, each
/// scrolled into view, and `<C-d>` `<C-u>` ten rows down and up, as in
/// the other list panes.
#[test]
fn gg_and_g_go_to_the_first_and_last_row_and_ctrl_d_ctrl_u_page() {
    let t = temp("pane-ends");
    let mut d = Drive::new(760.0, 500.0);
    let mut app = Kawoosh::new("t", "hello\n");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.load_grammars(&t.join("grammars"));
    d.frame(&mut app);
    ex(&mut d, &mut app, "grammars");
    d.frame(&mut app);
    let cursor = |app: &mut Kawoosh| lua(app, "kawoosh.echo(kawoosh.grammars.state().cursor)");
    let rows: Vec<String> = lua(
        &mut app,
        "kawoosh.echo(table.concat(kawoosh.grammars.state().rows, ' '))",
    )
    .split(' ')
    .map(str::to_string)
    .collect();
    assert!(rows.len() > 20, "{rows:?}");
    // Whether the row of `name` is inside the list's box.
    let shown = |d: &mut Drive, name: &str| {
        let r = d.rect(&format!("grammar {name}")).unwrap();
        let list = d.rect("grammars list").unwrap();
        r.y >= list.y - 0.5 && r.y + r.h <= list.y + list.h + 0.5
    };
    let (first, last) = (rows[0].clone(), rows[rows.len() - 1].clone());
    assert_eq!(cursor(&mut app), first);
    assert!(!shown(&mut d, &last), "a list longer than the pane");

    d.press(&mut app, "G");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(cursor(&mut app), last);
    assert!(shown(&mut d, &last), "scrolled to the last");
    d.press(&mut app, "gg");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(cursor(&mut app), first);
    assert!(shown(&mut d, &first), "scrolled back to the first");

    d.press(&mut app, "<C-d>");
    assert_eq!(cursor(&mut app), rows[10]);
    d.press(&mut app, "<C-d>");
    assert_eq!(cursor(&mut app), rows[20]);
    d.press(&mut app, "<C-u>");
    assert_eq!(cursor(&mut app), rows[10]);
    d.press(&mut app, "<C-u><C-u>");
    assert_eq!(cursor(&mut app), first, "stopping at the end");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(t).ok();
}
