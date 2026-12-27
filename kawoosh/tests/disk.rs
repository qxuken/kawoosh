//! A file changed on disk under its buffer (roadmap step 12,
//! `disk.rs`): a clean buffer follows it undoably, a modified one is
//! asked once, `:w` asks before writing over it and `:w!` does not, a
//! `touch` is not a change, a deletion is said, and `:wa` writes what
//! it may and names what it did not.

mod drive;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use drive::Drive;
use kawoosh::Kawoosh;
use kui_native::KeyMods;

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-disk-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn launch(path: &Path) -> (Drive, Kawoosh) {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(path);
    d.frame(&mut app);
    (d, app)
}

fn text_of(app: &Kawoosh) -> String {
    app.ed.buffer_of(app.focused_view().unwrap()).text()
}

fn modified(app: &Kawoosh) -> bool {
    app.ed.buffer_of(app.focused_view().unwrap()).modified
}

fn disk(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// What another program does: new text, with a moment first so the
/// stamp's clock has moved even on a coarse filesystem.
fn outside_write(path: &Path, text: &str) {
    std::thread::sleep(Duration::from_millis(15));
    std::fs::write(path, text).unwrap();
}

/// A clean buffer takes the disk's text — the watch sees it with no key
/// pressed — as one change `u` takes back, and is clean on it.
#[test]
fn a_clean_buffer_follows_its_file() {
    let dir = tmp("clean");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    outside_write(&f, "two\n");
    let deadline = Instant::now() + Duration::from_secs(5);
    while text_of(&app) != "two\n" && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        d.frame(&mut app);
    }
    assert_eq!(text_of(&app), "two\n", "the watch reloaded it");
    assert!(!modified(&app));
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text.contains("a.txt: reloaded")),
        "and said so"
    );
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\n");
    assert!(modified(&app), "not the disk's text any more");
    std::fs::remove_dir_all(&dir).ok();
}

/// A file that grew under a clean buffer — a log written to — is
/// followed: the new bytes go in as an append the text before shares,
/// one undo node `u` takes back; the first time the corner says so,
/// a follow soon after is the log's alone. `:e!` on a buffer that is
/// its file says so and changes nothing.
#[test]
fn a_file_that_grew_is_followed_as_an_append() {
    let dir = tmp("grew");
    let f = dir.join("consumer.log");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    let pieces = app.ed.buffers[id].piece_count();
    let append = |text: &str| {
        use std::io::Write;
        std::thread::sleep(Duration::from_millis(15));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&f)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    };
    let follow = |d: &mut Drive, app: &mut Kawoosh, want: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while text_of(app) != want && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            d.frame(app);
        }
        assert_eq!(text_of(app), want, "the watch followed it");
        assert!(!modified(app));
    };
    append("two\n");
    follow(&mut d, &mut app, "one\ntwo\n");
    let shown = |app: &Kawoosh| {
        app.notes
            .shown
            .iter()
            .filter(|s| s.text.contains("followed"))
            .count()
    };
    assert_eq!(shown(&app), 1, "the corner says so once");
    assert_eq!(
        app.ed.buffers[id].piece_count(),
        pieces + 1,
        "the text before is the same piece, the tail one more"
    );
    append("three\n");
    follow(&mut d, &mut app, "one\ntwo\nthree\n");
    assert_eq!(shown(&app), 1, "a follow soon after is the log's alone");
    assert!(app.notes.render_log().contains("grew by 6 B"));
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\ntwo\n", "one node a follow");
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\n");
    assert!(modified(&app));
    d.press(&mut app, "<C-r>");
    d.press(&mut app, "<C-r>");
    assert_eq!(text_of(&app), "one\ntwo\nthree\n");
    assert!(!modified(&app), "the disk's text again");
    ex(&mut d, &mut app, "e!");
    assert!(
        app.ed.message.contains("is as on disk"),
        "{}",
        app.ed.message
    );
    assert_eq!(text_of(&app), "one\ntwo\nthree\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// Hold the UI between starting a large read and draining its answer. The
/// worker can finish at either point; only the UI can commit the result.
#[test]
fn large_file_check_rechecks_a_rotation_and_preserves_an_intervening_edit() {
    let dir = tmp("pending");
    let path = dir.join("consumer.log");
    std::fs::write(&path, "one\n").unwrap();
    let (mut d, mut app) = launch(&path);
    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    let grow = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(kawoosh_editor::disk::COMPARE_MAX + 1)
            .unwrap();
    };
    grow();
    app.shell_command("checktime", &[], None);
    assert_eq!(app.ed.buffers[id].len(), 4, "large read must yield the UI");
    let replacement = dir.join("next");
    std::fs::write(&replacement, "rotated\n").unwrap();
    std::fs::rename(replacement, &path).unwrap();
    app.shell_command("checktime", &[], None);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.ed.buffers[id].len() == 4 && Instant::now() < deadline {
        d.frame(&mut app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(text_of(&app), "rotated\n");
    assert!(!modified(&app));

    grow();
    app.shell_command("checktime", &[], None);
    assert_eq!(app.ed.buffers[id].len(), 8);
    app.ed.buffers[id].replace(0..0, "mine: ");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app
        .notes
        .shown
        .iter()
        .any(|n| n.text.contains("unsaved changes"))
        && Instant::now() < deadline
    {
        d.frame(&mut app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        app.notes
            .shown
            .iter()
            .any(|n| n.text.contains("unsaved changes"))
    );
    assert_eq!(text_of(&app), "mine: rotated\n");
    assert!(modified(&app));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A log rotated under its buffer — truncated and written again, the
/// new text no longer the old one's head — is reloaded whole, and the
/// corner says `reloaded`, not `followed`; a follow after that is a
/// follow again.
#[test]
fn a_rotated_log_is_reloaded_whole() {
    let dir = tmp("rotated");
    let f = dir.join("consumer.log");
    std::fs::write(&f, "one\ntwo\n").unwrap();
    let (mut d, mut app) = launch(&f);
    let settle = |d: &mut Drive, app: &mut Kawoosh, want: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while text_of(app) != want && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            d.frame(app);
        }
        assert_eq!(text_of(app), want);
        assert!(!modified(app));
    };
    outside_write(&f, "three\n");
    settle(&mut d, &mut app, "three\n");
    let said = |app: &Kawoosh, word: &str| {
        app.notes
            .shown
            .iter()
            .filter(|s| s.text.contains(word))
            .count()
    };
    assert_eq!(said(&app, "reloaded, changed on disk"), 1);
    assert_eq!(said(&app, "followed"), 0);
    outside_write(&f, "three\nfour\n");
    settle(&mut d, &mut app, "three\nfour\n");
    assert_eq!(said(&app, "followed"), 1);
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "three\n");
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\ntwo\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// A save ends the typing: `<C-s>` from insert mode writes and leaves
/// the view in normal mode, as `<Esc>` would — the caret back on the
/// last character typed — and from visual mode too; in normal mode it
/// stays there.
#[test]
fn a_save_leaves_normal_mode() {
    use kawoosh_editor::Mode;
    let dir = tmp("save-normal");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    let mode = |app: &Kawoosh| app.ed.mode(app.focused_view().unwrap());
    d.keys(&mut app, "A two");
    assert_eq!(mode(&app), Mode::Insert);
    d.press(&mut app, "<C-s>");
    d.frame(&mut app);
    assert_eq!(disk(&f), "one two\n");
    assert_eq!(mode(&app), Mode::Normal, "insert left by the save");
    // In normal mode for real: `x` deletes, it is not typed.
    d.keys(&mut app, "x");
    assert_eq!(text_of(&app), "one tw\n");
    d.keys(&mut app, "v");
    assert_ne!(mode(&app), Mode::Normal);
    d.press(&mut app, "<C-s>");
    d.frame(&mut app);
    assert_eq!(disk(&f), "one tw\n");
    assert_eq!(mode(&app), Mode::Normal, "visual left by the save");
    d.press(&mut app, "<C-s>");
    assert_eq!(mode(&app), Mode::Normal);
}

/// The report: a file edited and written, reset outside (a `git
/// checkout`), then saved again. `:w` sees the reset rather than
/// writing blind — the question is a confirm with the diff in it, whose
/// first answer writes over — and `:w!` writes without asking.
#[test]
fn a_write_over_a_changed_file_asks() {
    let dir = tmp("write");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "w");
    assert_eq!(disk(&f), "ne\n");
    d.keys(&mut app, "x");
    // Reset under it; the next save must not pass unnoticed.
    outside_write(&f, "one\n");
    d.press(&mut app, "<C-s>");
    d.frame(&mut app);
    assert_eq!(disk(&f), "one\n", "not written over without asking");
    assert!(
        app.ed.message.contains("changed on disk"),
        "{}",
        app.ed.message
    );
    let texts = d.confirm_texts();
    assert!(
        texts.iter().any(|t| t.contains("changed on disk")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "-one"),
        "the disk's line: {texts:?}"
    );
    assert!(texts.iter().any(|t| t == "+e"), "the buffer's: {texts:?}");
    d.keys(&mut app, "y");
    d.frame(&mut app);
    assert!(app.confirm.is_none());
    assert_eq!(disk(&f), "e\n", "written over, as answered");
    assert!(!modified(&app));
    // `:w!` writes over without the question.
    d.keys(&mut app, "x");
    outside_write(&f, "zzz\n");
    ex(&mut d, &mut app, "w!");
    assert!(app.confirm.is_none());
    assert_eq!(disk(&f), "\n");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn overwrite_and_disk_diff_mask_the_changed_lines_without_hiding_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prod.env");
    std::fs::write(&path, "LABEL=red\n").unwrap();
    let (mut d, mut app) = launch(&path);
    d.press(&mut app, "Achange<Esc>");
    outside_write(&path, "LABEL=blue\n");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    let prompt = d.confirm_texts().join("\n");
    assert!(
        prompt.contains("-LABEL=••••••••\n+LABEL=••••••••"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("red") && !prompt.contains("blue"),
        "{prompt}"
    );

    d.press(&mut app, "3");
    d.frame(&mut app);
    let diff = text_of(&app);
    assert!(diff.contains("-LABEL=••••••••\n+LABEL=••••••••"), "{diff}");
    assert!(
        !diff.contains("LABEL=redchange") && !diff.contains("LABEL=blue"),
        "{diff}"
    );
    assert_eq!(disk(&path), "LABEL=blue\n");
    assert_drawn_diff(&d);
}

fn assert_drawn_diff(d: &Drive) {
    // A diff title ending in .env can trigger a second pass that hides
    // the entire rendered hunk, even when the scratch text is correct.
    let drawn = d
        .core
        .nodes()
        .iter()
        .filter_map(|n| n.text.as_deref())
        .collect::<String>();
    for prefix in ["@@ -1,1 +1,1 @@", "-LABEL=", "+LABEL="] {
        assert!(drawn.contains(prefix), "missing {prefix} in {drawn}");
    }
    assert!(
        !drawn.contains("LABEL=red") && !drawn.contains("LABEL=blue"),
        "{drawn}"
    );
}

#[test]
fn file_compare_reports_a_change_even_if_both_values_are_masked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".env");
    let target = dir.path().join("other.env");
    std::fs::write(&path, "LABEL=red\n").unwrap();
    std::fs::write(&target, "LABEL=blue\n").unwrap();
    let (mut d, mut app) = launch(&path);
    ex(
        &mut d,
        &mut app,
        &format!("file compare {}", target.display()),
    );
    app.wait_for_jobs();
    d.frame(&mut app);
    let diff = text_of(&app);
    assert!(diff.contains("-LABEL=••••••••\n+LABEL=••••••••"), "{diff}");
    assert!(
        !diff.contains("LABEL=red") && !diff.contains("LABEL=blue"),
        "{diff}"
    );
    assert_drawn_diff(&d);
}

#[test]
#[cfg(unix)]
fn compare_keeps_the_open_files_masks_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prod.env");
    let alias = dir.path().join("alias.txt");
    std::fs::write(&path, "LABEL=old\n").unwrap();
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    let (mut d, mut app) = launch(&path);
    d.press(&mut app, "Anew<Esc>");
    ex(
        &mut d,
        &mut app,
        &format!("file compare {}", alias.display()),
    );
    app.wait_for_jobs();
    d.frame(&mut app);
    let diff = text_of(&app);
    assert!(diff.contains("-LABEL=••••••••\n+LABEL=••••••••"), "{diff}");
    assert!(!diff.contains("LABEL=old"), "{diff}");
}

#[test]
fn disk_diff_respects_plugin_ranges_in_the_buffer_and_protects_disk_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("record.txt");
    std::fs::write(&path, "note\npin 000\n").unwrap();
    let (mut d, mut app) = launch(&path);
    d.press(&mut app, "jA0<Esc>");
    let lua = app.attach_lua().unwrap();
    d.extension("lua", lua).unwrap();
    app.run_lua_source(
        "mask",
        "kawoosh.buf.set_private(); kawoosh.buf.mask({ { 9, 13 } })",
    );
    d.frame(&mut app);
    outside_write(&path, "note\npin 1111\n");
    ex(&mut d, &mut app, "file diff");
    d.frame(&mut app);
    let diff = text_of(&app);
    // The plugin can name exact bytes only in the current text. A
    // previous version is masked in full, including unchanged context.
    assert_eq!(
        diff.lines().skip(2).collect::<Vec<_>>(),
        ["@@ -1,2 +1,2 @@", " ••••••••", "-••••••••", "+pin ••••••••"]
    );
}

#[test]
fn overwrite_approval_only_covers_the_disk_bytes_in_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.txt");
    std::fs::write(&path, "start\n").unwrap();
    let (mut d, mut app) = launch(&path);
    d.keys(&mut app, "x");
    outside_write(&path, "first\n");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(d.confirm_texts().iter().any(|line| line == "-first"));

    // Same file, size and modification time, but a second change after
    // the editor showed the first one.
    let modified_at = path.metadata().unwrap().modified().unwrap();
    std::fs::write(&path, "later\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified_at)
        .unwrap();
    d.keys(&mut app, "y");
    d.frame(&mut app);
    assert_eq!(disk(&path), "later\n");
    assert!(modified(&app));
    assert!(d.confirm_texts().iter().any(|line| line == "-later"));

    d.keys(&mut app, "y");
    d.frame(&mut app);
    assert_eq!(disk(&path), "tart\n");
    assert!(!modified(&app));
    assert!(app.confirm.is_none());
}

#[test]
fn overwrite_asks_again_when_save_cleanup_changes_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.txt");
    std::fs::write(&path, "start\n").unwrap();
    let (mut d, mut app) = launch(&path);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "trim_trailing_whitespace",
        kawoosh_editor::Setting::Bool(true),
    );
    d.press(&mut app, "A!  <Esc>");
    outside_write(&path, "changed elsewhere\n");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(text_of(&app).contains("!  "));
    d.press(&mut app, "y");
    d.frame(&mut app);
    assert_eq!(disk(&path), "changed elsewhere\n");
    assert!(d.confirm_texts().iter().any(|line| line == "+start!"));
    d.press(&mut app, "y");
    assert_eq!(disk(&path), "start!\n");
}

#[test]
fn overwrite_refreshes_if_the_buffer_changes_while_the_prompt_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.txt");
    std::fs::write(&path, "start\n").unwrap();
    let (mut d, mut app) = launch(&path);
    d.keys(&mut app, "x");
    outside_write(&path, "first\n");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(d.confirm_texts().iter().any(|line| line == "+tart"));

    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    assert!(app.ed.apply_edits(id, &[(0..4, "new".into())]));
    d.keys(&mut app, "y");
    d.frame(&mut app);
    assert_eq!(disk(&path), "first\n");
    assert!(modified(&app));
    assert!(d.confirm_texts().iter().any(|line| line == "+new"));
    d.keys(&mut app, "n");
    assert!(app.confirm.is_none());
    assert_eq!(disk(&path), "first\n");
}

/// A modified buffer is asked, once, with a toast that stays: *Keep
/// mine* acknowledges the change so `:w` writes without asking; a
/// second change asks again; *Reload* loads it with `u` still holding
/// the unsaved text; *Diff* shows the two beside.
#[test]
fn a_modified_buffer_is_asked_once() {
    let dir = tmp("modified");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    d.keys(&mut app, "x");
    outside_write(&f, "two\n");
    ex(&mut d, &mut app, "file");
    d.frame(&mut app);
    let asking = |app: &Kawoosh| {
        app.notes
            .shown
            .iter()
            .filter(|s| {
                s.text
                    .contains("changed on disk while it has unsaved changes")
            })
            .map(|s| {
                s.actions
                    .iter()
                    .map(|a| a.label.clone())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(asking(&app), [["Reload", "Keep mine", "Diff"]]);
    assert_eq!(text_of(&app), "ne\n", "the buffer untouched");
    // The watch seeing the same change again says nothing more.
    for _ in 0..3 {
        d.frame(&mut app);
    }
    assert_eq!(asking(&app).len(), 1);

    // Diff: the disk's side out, the buffer's in; the question stays.
    ex(&mut d, &mut app, &format!("file diff {}", f.display()));
    let diff = app
        .ed
        .buffers
        .values()
        .find(|b| b.name == "*diff a.txt*")
        .expect("a diff buffer");
    assert_eq!(&*diff.language, "diff");
    assert!(diff.text().contains("-two\n+ne\n"), "{}", diff.text());
    assert_eq!(asking(&app).len(), 1);
    // The diff pane has the keys; `q` gives them back.
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).name, "*diff a.txt*");
    d.keys(&mut app, "q");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).name, "a.txt");

    // Keep mine: no question, and `:w` goes through.
    ex(&mut d, &mut app, &format!("file keep {}", f.display()));
    assert!(asking(&app).is_empty());
    ex(&mut d, &mut app, "w");
    assert!(app.confirm.is_none());
    assert_eq!(disk(&f), "ne\n");

    // A second change asks again; Reload takes the disk's text.
    d.keys(&mut app, "x");
    outside_write(&f, "three\n");
    ex(&mut d, &mut app, "file");
    assert_eq!(asking(&app).len(), 1);
    ex(&mut d, &mut app, &format!("file reload {}", f.display()));
    assert!(asking(&app).is_empty());
    assert_eq!(text_of(&app), "three\n");
    assert!(!modified(&app));
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "e\n", "the unsaved text is a `u` away");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn checktime_after_undo_reloads_the_file_and_keeps_the_edit_branch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "base").unwrap();
    let (mut d, mut app) = launch(&path);
    let asking = |a: &Kawoosh| {
        a.notes.shown.iter().any(|s| {
            s.text
                .contains("changed on disk while it has unsaved changes")
        })
    };

    d.keys(&mut app, "x");
    std::fs::write(&path, "outside").unwrap();
    ex(&mut d, &mut app, "checktime");
    assert!(asking(&app));
    assert_eq!(text_of(&app), "ase");

    d.keys(&mut app, "u");
    assert!(!modified(&app));
    ex(&mut d, &mut app, "checktime");
    assert_eq!(text_of(&app), "outside");
    assert!(!asking(&app));
    assert!(!modified(&app));

    d.keys(&mut app, "g-");
    assert_eq!(text_of(&app), "ase");
    assert!(modified(&app));
    assert_eq!(disk(&path), "outside");
}

/// A stamp that moved over the same text — a `touch`, a checkout of
/// what was there — is no change: nothing said, nothing asked, `:w`
/// writes.
#[test]
fn a_touch_is_not_a_change() {
    let dir = tmp("touch");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    d.keys(&mut app, "x");
    outside_write(&f, "one\n");
    ex(&mut d, &mut app, "file");
    assert_eq!(app.ed.message, "every file is as its buffer read it");
    ex(&mut d, &mut app, "w");
    assert!(app.confirm.is_none());
    assert_eq!(disk(&f), "ne\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// A file deleted under its buffer is said; the buffer keeps its text
/// and `:w` writes it again.
#[test]
fn a_deleted_file_is_said() {
    let dir = tmp("gone");
    let f = dir.join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let (mut d, mut app) = launch(&f);
    std::fs::remove_file(&f).unwrap();
    ex(&mut d, &mut app, "file");
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text.contains("a.txt: deleted on disk")),
        "{:?}",
        app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
    );
    assert_eq!(text_of(&app), "one\n");
    ex(&mut d, &mut app, "w");
    assert_eq!(disk(&f), "one\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// `:wa` writes every modified file but one changed on disk, which it
/// names; `:wqa` does the same and stays open rather than quit on it.
#[test]
fn write_all_names_what_it_did_not_write() {
    let dir = tmp("wa");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let (mut d, mut app) = launch(&a);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.keys(&mut app, "x");
    outside_write(&a, "other\n");
    // Before the watch can reload it: the buffer is modified, so it
    // would only ask.
    ex(&mut d, &mut app, "wa");
    assert_eq!(disk(&b), "bb\n");
    assert_eq!(disk(&a), "other\n");
    assert!(
        app.ed
            .message
            .starts_with("1 file written; changed on disk, not written: a.txt"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "wqa");
    assert!(!app.quit, "a file was not written, so it stays open");
    assert!(app.ed.message.contains("a.txt"), "{}", app.ed.message);
    std::fs::remove_dir_all(&dir).ok();
}

/// A file neither writable nor replaceable — `0400` in a directory that
/// takes no new name — is refused as permission, and `:w` offers to
/// write it as an administrator (docs/design/disk.md Decision 5): asked,
/// never done unasked. Answered, `save.as_admin` runs — a stand-in here
/// that gives the file back its write bit, as root needs none — with the
/// text in a file of its own, gone after; the buffer is saved.
#[test]
#[cfg(unix)]
fn a_save_refused_for_permission_is_offered_as_an_administrator() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("admin");
    let share = dir.join("share");
    std::fs::create_dir_all(&share).unwrap();
    let f = share.join("prometheus.yml");
    std::fs::write(&f, "token: old\n").unwrap();
    let tool = dir.join("fake-admin");
    let log = dir.join("held");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\necho \"$1\" > '{}'\nchmod u+w \"$2\" && cat \"$1\" > \"$2\"\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
    std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o555)).unwrap();
    let put_back = || {
        std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // A root writes anyway: the case cannot be made.
    if std::fs::File::create(share.join(".probe")).is_ok() {
        put_back();
        std::fs::remove_dir_all(&dir).ok();
        return;
    }
    let (mut d, mut app) = launch(&f);
    let word = |w: &str| kawoosh_editor::Setting::Str(w.into());
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "save.as_admin",
        kawoosh_editor::Setting::List(vec![
            word(&tool.to_string_lossy()),
            word("{text}"),
            word("{file}"),
        ]),
    );
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(app.ed.message.contains("denied"), "{}", app.ed.message);
    assert_eq!(disk(&f), "token: old\n", "not written unasked");
    let texts = d.confirm_texts();
    assert!(
        texts.iter().any(|t| t == "Write as administrator"),
        "{texts:?}"
    );
    d.keys(&mut app, "y");
    let until = Instant::now() + Duration::from_secs(10);
    while modified(&app) && Instant::now() < until {
        d.frame(&mut app);
        std::thread::sleep(Duration::from_millis(10));
    }
    put_back();
    assert_eq!(disk(&f), "oken: old\n");
    assert!(!modified(&app), "{}", app.ed.message);
    assert!(
        app.ed.message.contains("administrator"),
        "{}",
        app.ed.message
    );
    let held = std::fs::read_to_string(&log).unwrap();
    assert!(!Path::new(held.trim()).exists(), "the text's file is gone");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn background_save_keeps_edits_made_after_the_snapshot() {
    let dir = tmp("save-snapshot");
    let path = dir.join("large.log");
    // The large-save path, independent of whether initial loading uses a mapping.
    let block = "x\n".repeat((kawoosh_editor::disk::TIDY_MAX / 2) + 1);
    std::fs::write(&path, &block).unwrap();
    let (mut d, mut app) = launch(&path);
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    app.ed.buffers[id].replace(0..1, "A");
    ex(&mut d, &mut app, "wq");
    assert!(app.ed.writing.contains_key(&id));
    app.ed.buffers[id].replace(0..1, "B");
    ex(&mut d, &mut app, "w");
    assert!(app.ed.message.contains("in progress"));
    app.wait_for_jobs();
    d.frame(&mut app);
    assert!(app.ed.buffers[id].modified);
    assert!(!app.quit);
    assert_eq!(app.ed.buffers[id].slice(0..1), "B");
    assert_eq!(std::fs::read(&path).unwrap()[0], b'A');
    ex(&mut d, &mut app, "w");
    // The native window can close without passing through the :q guard.
    kui_native::App::teardown(&mut app);
    assert!(!app.ed.buffers[id].modified);
    assert_eq!(std::fs::read(&path).unwrap()[0], b'B');
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn checktime_and_save_catch_a_replacement_with_preserved_mtime() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "one\n").unwrap();
    let (mut d, mut app) = launch(&path);
    let mtime = path.metadata().unwrap().modified().unwrap();
    let replace = |text: &str| {
        let tmp = dir.path().join("tmp");
        std::fs::write(&tmp, text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&tmp)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        std::fs::rename(tmp, &path).unwrap();
        assert_eq!(path.metadata().unwrap().modified().unwrap(), mtime);
    };
    replace("two\n");
    ex(&mut d, &mut app, "checktime");
    assert_eq!(text_of(&app), "two\n");
    d.keys(&mut app, "x");
    replace("tri\n");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(app.confirm.is_some());
    assert!(modified(&app));
    assert_eq!(disk(&path), "tri\n");
}

#[test]
fn a_mapped_save_refuses_to_break_hard_links() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("linked");
    let other = dir.path().join("alias");
    std::fs::write(&path, vec![b'a'; 1 << 20]).unwrap();
    std::fs::hard_link(&path, &other).unwrap();
    let mut app = Kawoosh::new("t", "");
    let id = app.open_on_io_thread(&path, 1 << 20);
    app.wait_for_open();
    assert!(app.ed.buffers[id].mapped);
    assert!(app.ed.apply_edits(id, &[(0..1, "x".into())]));
    let err = app.ed.save(id).unwrap_err();
    assert!(err.to_string().contains(":w PATH"));
    assert!(app.ed.buffers[id].modified);
    assert_eq!(std::fs::read(&path).unwrap()[0], b'a');
    assert_eq!(std::fs::read(&other).unwrap()[0], b'a');
}

#[test]
fn a_mapped_open_freezes_the_raw_digest_and_refreshes_it_on_follow() {
    use kawoosh_editor::disk::Disk;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mapped.txt");
    let bytes = vec![b'a'; 1 << 20];
    std::fs::write(&path, &bytes).unwrap();
    let mut app = Kawoosh::new("*scratch*", "");
    let id = app.open_on_io_thread(&path, bytes.len());
    app.wait_for_open();
    assert!(app.ed.buffers[id].mapped);
    assert_eq!(app.ed.buffers[id].disk_hash(), Some(blake3::hash(&bytes)));
    let mut grown = bytes;
    grown.extend_from_slice(b"tail");
    let next = dir.path().join("next");
    std::fs::write(&next, &grown).unwrap();
    std::fs::rename(&next, &path).unwrap();
    assert_eq!(app.ed.reload_from_disk(id).unwrap().appended, Some(4));
    assert_eq!(app.ed.buffers[id].disk_hash(), Some(blake3::hash(&grown)));
    assert_eq!(app.ed.disk_state(id), Disk::Same);
    let before = path.metadata().unwrap().modified().unwrap();
    grown[500_000] = b'x';
    std::fs::write(&path, &grown).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(before)
        .unwrap();
    assert!(app.ed.save(id).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), grown);
}

#[test]
fn compare_uses_the_live_buffer_and_another_unopened_file() {
    let dir = tmp("compare");
    let a = dir.join("first.txt");
    let b = dir.join("second copy.txt");
    std::fs::write(&a, "first\n").unwrap();
    std::fs::write(&b, "second\n").unwrap();
    let (mut d, mut app) = launch(&a);
    app.set_cwd(&dir);
    d.press(&mut app, "iunsaved <Esc>");
    ex(&mut d, &mut app, "file compare second copy.txt");
    app.wait_for_jobs();
    d.frame(&mut app);
    let diff = text_of(&app);
    assert!(
        diff.contains("first.txt (buffer)"),
        "{diff} {}",
        app.ed.message
    );
    assert!(diff.contains("second copy.txt (disk)"), "{diff}");
    assert!(diff.contains("-unsaved first\n+second\n"), "{diff}");
    assert_eq!(disk(&a), "first\n");
    assert_eq!(disk(&b), "second\n");
    d.press(&mut app, "q");
    assert_eq!(text_of(&app), "unsaved first\n");
    std::fs::remove_dir_all(dir).unwrap();
}
