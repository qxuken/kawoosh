//! `kawoosh --headless` (docs/design/headless.md): the binary started
//! with no window, its socket read off its first line, keys pressed and
//! lines run over it, and what the keys did read back from a file `:w`
//! wrote. Its home, config, data and runtime directories are the test's,
//! so nothing of the user's is read or written.

#![cfg(unix)]

mod drive;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use kawoosh_systems::io::{Request, running_sockets, send_request};

struct Run {
    child: Child,
    sock: PathBuf,
    dir: PathBuf,
    /// The runtime directory the socket is in.
    run: PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// A headless kawoosh in a directory of the test's own, `--no-config`, and
/// the socket it printed.
fn start(name: &str) -> Run {
    start_with(name, &["--no-config"], |_| {})
}

/// [`start`] with `flags` for `--no-config`, after `prepare` has had the
/// directory it runs in.
fn start_with(name: &str, flags: &[&str], prepare: impl FnOnce(&Path)) -> Run {
    let dir = std::env::temp_dir().join(format!("kwh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["home", "config", "data"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    // Under /tmp, not the temp directory: a unix socket's path is capped
    // at 104 bytes on macOS, and verify's temp directory is a long one.
    let run = PathBuf::from(format!("/tmp/kwh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&run);
    std::fs::create_dir_all(&run).unwrap();
    prepare(&dir);
    let mut child = kawoosh_systems::spawn::spawn(
        Command::new(env!("CARGO_BIN_EXE_kawoosh"))
            .args(["--headless", "--size", "640x400", "--scale", "1"])
            .args(flags)
            .current_dir(&dir)
            .env("HOME", dir.join("home"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_RUNTIME_DIR", &run)
            .env_remove("KAWOOSH_STATE")
            .env_remove("KAWOOSH_INIT")
            .env_remove("KAWOOSH_SETTINGS")
            .env_remove("KAWOOSH_SOCKET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let Some(sock) = line.trim().strip_prefix("KAWOOSH_SOCKET=") else {
        let mut err = String::new();
        let _ = std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err);
        panic!("first line {line:?}, stderr:\n{err}");
    };
    let sock = PathBuf::from(sock);
    Run {
        child,
        sock,
        dir,
        run,
    }
}

fn ask(run: &Run, request: Request) -> String {
    send_request(&run.sock, &request).unwrap()
}

fn ex(run: &Run, line: &str) -> String {
    ask(run, Request::Ex { line: line.into() })
}

fn keys(run: &Run, notation: &str) -> String {
    ask(
        run,
        Request::Keys {
            notation: notation.into(),
        },
    )
}

/// The process gone within `secs`.
fn exits(child: &mut Child, secs: u64) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Keys pressed over the socket reach the editor before their answer:
/// typed into the scratch, written by `:w`, the file says so. The socket
/// is under the headless name, and no window's search finds it.
#[test]
fn keys_over_the_socket_are_typed_before_their_answer() {
    let mut run = start("keys");
    let name = run.sock.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("kawoosh-headless-"), "{name}");
    assert_eq!(ask(&run, Request::Wait), "idle");
    ex(&run, "enew");
    assert_eq!(keys(&run, "ihello headless<Esc>"), "");
    assert_eq!(keys(&run, "0wdw"), "");
    let out = run.dir.join("out.txt");
    ex(&run, &format!("w {}", out.display()));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "hello ");
    // What a terminal's `$EDITOR` would look for: not this run.
    let pid = run.child.id();
    assert!(
        !running_sockets().iter().any(|(p, _)| *p == pid),
        "a headless run is listed as a window"
    );
    // `:qa` ends it, its socket gone with it.
    ex(&run, "qa");
    assert!(exits(&mut run.child, 10), "still running after :qa");
    assert!(!run.sock.exists());
}

/// The pipe on stdin closing — the driver gone — ends the run.
#[test]
fn a_closed_stdin_ends_the_run() {
    let mut run = start("stdin");
    assert_eq!(ask(&run, Request::Wait), "idle");
    drop(run.child.stdin.take());
    assert!(exits(&mut run.child, 10), "still running with stdin closed");
    assert!(!Path::new(&run.sock).exists());
}

/// `--no-config` reads none of kawoosh's config: a project's
/// `.kawoosh/settings.lua` that a plain run takes is not read.
#[test]
fn no_config_reads_not_even_the_project_s_settings() {
    let project = |dir: &Path| {
        std::fs::create_dir_all(dir.join(".kawoosh")).unwrap();
        std::fs::write(
            dir.join(".kawoosh/settings.lua"),
            "return { editor = { bell = true } }\n",
        )
        .unwrap();
    };
    let read = start_with("proj-read", &[], project);
    let said = ex(&read, "set editor.bell?");
    assert!(said.starts_with("editor.bell = true"), "{said}");
    drop(read);
    let skipped = start_with("proj-skip", &["--no-config"], project);
    let said = ex(&skipped, "set editor.bell?");
    assert!(said.starts_with("editor.bell = false"), "{said}");
}

fn format_server(name: &str, text: &str) -> Run {
    let run = start_with(name, &["a.rs"], |dir| {
        let mut server = drive::fake_lsp("rust");
        server.args.extend([
            "--save-test".into(),
            dir.display().to_string(),
            "--save".into(),
        ]);
        let args = server
            .args
            .iter()
            .map(|a| format!("{a:?}"))
            .collect::<Vec<_>>()
            .join(",");
        let config = format!(
            r#"
            return {{
                lsp={{rust={{cmd={:?},args={{{args}}}}}}},
                language={{rust={{format_on_save=true,formatter="lsp"}}}}
            }}
        "#,
            server.command
        );
        std::fs::create_dir_all(dir.join(".kawoosh")).unwrap();
        std::fs::write(dir.join(".kawoosh/settings.lua"), config).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname='test'\n").unwrap();
        for file in ["a.rs", "b.rs"] {
            std::fs::write(dir.join(file), text).unwrap();
        }
    });
    wait_for(|| run.dir.join("a.rs.open").exists());
    run
}

#[track_caller]
fn wait_for(mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(12);
    while !ready() {
        assert!(
            Instant::now() < until,
            "timed out waiting for the headless editor"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_silent_formatter_wakes_the_idle_editor_to_save() {
    let run = format_server("silent", "// @silent\n");
    keys(&run, "A1<Esc>");
    ex(&run, "w");
    wait_for(|| run.dir.join("a.rs.format").exists());
    // No socket requests or frames from the test while waiting.
    wait_for(|| std::fs::read_to_string(run.dir.join("a.rs")).unwrap() == "// @silent1\n");
}

#[test]
fn a_failed_format_only_resumes_its_own_save() {
    let run = format_server("batch", "foo();\n");
    keys(&run, "A1<Esc>");
    ex(&run, "split b.rs");
    wait_for(|| run.dir.join("b.rs.open").exists());
    keys(&run, "A2<Esc>");
    ex(&run, "wa");
    let second = run.dir.join("second");
    wait_for(|| {
        std::fs::read_to_string(&second).is_ok_and(|s| matches!(s.as_str(), "a.rs" | "b.rs"))
    });
    let name = std::fs::read_to_string(&second).unwrap();
    let first = if name == "a.rs" { "b.rs" } else { "a.rs" };
    let read = |name: &str| std::fs::read_to_string(run.dir.join(name)).unwrap();
    wait_for(|| read(first) != "foo();\n");
    assert_eq!(read(&name), "foo();\n");
    std::fs::write(run.dir.join("release"), "").unwrap();
    wait_for(|| read(&name).starts_with("// formatted\n"));
}

#[test]
fn reversed_format_replies_write_their_own_files() {
    let run = format_server("reverse", "// @reverse\n");
    keys(&run, "A1<Esc>");
    ex(&run, "split b.rs");
    wait_for(|| run.dir.join("b.rs.open").exists());
    keys(&run, "A2<Esc>");
    ex(&run, "wa");
    for (file, digit) in [("a.rs", 1), ("b.rs", 2)] {
        let read = || std::fs::read_to_string(run.dir.join(file)).unwrap();
        wait_for(|| read() != "// @reverse\n");
        assert_eq!(read(), format!("{file}: // @reverse{digit}\n"));
    }
}

#[test]
fn a_late_manual_format_cannot_change_the_next_save() {
    let run = format_server("late", "// @late\n");
    keys(&run, "A1<Esc>");
    ex(&run, "lsp format");
    wait_for(|| run.dir.join("a.rs.format").exists());
    // The idle loop must cancel this exact request. The server then
    // answers it anyway, before replying to the following save.
    wait_for(|| run.dir.join("cancelled").exists());
    ex(&run, "w");
    let read = || std::fs::read_to_string(run.dir.join("a.rs")).unwrap();
    wait_for(|| read() != "// @late\n");
    assert_eq!(read(), "// @late1\n");
}

#[test]
fn save_as_without_typing_rebinds_the_server_document() {
    let run = format_server("save-as", "// @silent\n");
    ex(&run, "w! new.rs");
    wait_for(|| {
        ["a.rs.saved", "new.rs.saved"]
            .iter()
            .any(|name| run.dir.join(name).exists())
    });
    assert!(
        !run.dir.join("a.rs.saved").exists(),
        "didSave was sent to the previous URI"
    );
    assert!(run.dir.join("new.rs.open").exists());
    ex(&run, "lsp format");
    wait_for(|| run.dir.join("new.rs.format").exists());
    assert!(!run.dir.join("a.rs.format").exists());
}

#[test]
fn a_pending_prompt_cannot_write_a_replacement_buffer() {
    let run = start_with("prompt-switch", &["--no-config", "a"], |dir| {
        for (name, text) in [
            ("a", "alpha one\n"),
            ("b", "bravo two\n"),
            ("backup", "previous\n"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
    });
    ask(&run, Request::Wait);
    keys(&run, ":w!<Space>backup");
    ex(&run, "e b");
    ask(&run, Request::Wait);
    keys(&run, "<CR>");
    ask(&run, Request::Wait);
    assert_eq!(
        std::fs::read_to_string(run.dir.join("backup")).unwrap(),
        "previous\n"
    );
}

#[test]
fn a_closed_pane_cannot_leave_a_replace_or_count_for_the_survivor() {
    for (tag, pending, next, want) in [
        ("r", "r", "j", "alpha one\n"),
        ("n", "4", "x", "lpha one\n"),
    ] {
        let run = start_with(&format!("close-{tag}"), &["--no-config", "a"], |dir| {
            std::fs::write(dir.join("a"), "alpha one\n").unwrap();
            std::fs::write(dir.join("b"), "bravo two\n").unwrap();
        });
        ask(&run, Request::Wait);
        ex(&run, "vsplit b");
        ask(&run, Request::Wait);
        keys(&run, pending);
        ex(&run, "close");
        keys(&run, next);
        ex(&run, "w out");
        ask(&run, Request::Wait);
        assert_eq!(std::fs::read_to_string(run.dir.join("out")).unwrap(), want);
    }
}

#[test]
fn switching_stage_and_replacing_in_one_batch_checks_the_new_pattern() {
    let run = start_with("search-stage", &["--no-config", "a.txt"], |dir| {
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.join(name), "alpha sample\n").unwrap();
        }
    });
    ask(&run, Request::Wait);
    ex(&run, "search project alpha");
    ask(&run, Request::Wait);
    keys(&run, "<A-a>");
    keys(&run, "<A-k>sample<CR>");
    ask(&run, Request::Wait);
    keys(&run, "<Tab>beta<S-Tab>");
    // A socket request delivers all four actions before the next frame.
    keys(&run, "<A-h><C-u>xyz<A-CR>");
    ask(&run, Request::Wait);
    keys(&run, "<C-j>");
    ex(&run, "w");
    ask(&run, Request::Wait);
    for name in ["a.txt", "b.txt"] {
        assert_eq!(
            std::fs::read_to_string(run.dir.join(name)).unwrap(),
            "alpha sample\n"
        );
    }
}
