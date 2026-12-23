//! Secrets (docs/design/secrets.md): a file a mask rule names is
//! private and its values drawn as `•`; a yank from it is a secret in
//! the register, concealed on the clipboard, kept out of the store, put as
//! often as wanted and forgotten a while after its last use; `zv` shows one mask for a while; nothing of the
//! buffer is a history row or a moment.

mod drive;

use std::time::Duration;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_systems::store::MomentKey;
use kui_native::KeyMods;

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-secrets-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

/// Every text a frame drew.
fn drawn(d: &Drive) -> String {
    d.core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn launch(db: &std::path::Path) -> (Drive, Kawoosh) {
    let d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.open_store(Some(db));
    (d, app)
}

/// A `.env` opened is private: its values are `•` on the screen, the
/// keys as they are; a yank of a line is a secret — concealed clipboard, no
/// `text` row — put as often as wanted, in it and out of it; an edit leaves no history row and
/// the file is no moment.
#[test]
fn a_private_file_keeps_nothing_and_draws_its_values_masked() {
    let dir = tmp("env");
    let db = dir.join("state.db");
    let env = dir.join(".env");
    std::fs::write(&env, "TOKEN=hunter22\n# a comment\nexport PORT=3000\n").unwrap();
    let (mut d, mut app) = launch(&db);
    // Writes as soon as it may: a row would be there by the frame after.
    app.histories.quiet = Duration::ZERO;
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {}", env.display()));
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    assert!(app.ed.buffers[id].private, "a rule names .env");
    let shown = drawn(&d);
    assert!(
        !shown.contains("hunter22"),
        "the value is not drawn: {shown}"
    );
    assert!(shown.contains("TOKEN="), "the key is: {shown}");
    assert!(shown.contains("••••••••"), "the value's stand-in: {shown}");
    assert!(shown.contains("# a comment"));
    assert!(!shown.contains("3000"), "an exported value too");

    // A yank: a secret, kept off the plain clipboard.
    let before = app.ed.memory.len();
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    let head = app.ed.memory.head().unwrap();
    assert!(head.secret);
    assert_eq!(head.text, "TOKEN=hunter22\n");
    assert_ne!(
        app.clipboard_last(),
        Some("TOKEN=hunter22\n"),
        "not on the plain clipboard"
    );
    // Put inside the private buffer as often as wanted: it never left.
    d.keys(&mut app, "pp");
    d.frame(&mut app);
    assert!(
        app.ed
            .buffer_of(v)
            .text()
            .starts_with("TOKEN=hunter22\nTOKEN=hunter22\nTOKEN=hunter22\n")
    );
    assert!(app.ed.memory.head().is_some_and(|m| m.secret));
    // Out of it as often too (secrets.md Decision 7): it is still
    // kept in the private register until the timer expires.
    ex(&mut d, &mut app, "enew");
    let out = app.focused_view().unwrap();
    d.keys(&mut app, "p");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(out).text(), "\nTOKEN=hunter22");
    d.keys(&mut app, "p");
    d.frame(&mut app);
    assert_eq!(
        app.ed.buffer_of(out).text(),
        "\nTOKEN=hunter22\nTOKEN=hunter22"
    );
    assert_eq!(app.ed.memory.len(), before + 1, "the secret stays");
    assert!(app.ed.memory.head().is_some_and(|m| m.secret));
    assert_ne!(app.clipboard_last(), Some("TOKEN=hunter22\n"));
    // A text yanked outside and put inside is a secret from then on,
    // and still there for the next put.
    d.keys(&mut app, "ggyy");
    assert!(app.ed.memory.head().is_some_and(|m| !m.secret));
    ex(&mut d, &mut app, &format!("e {}", env.display()));
    d.keys(&mut app, "pp");
    let head = app.ed.memory.head().unwrap();
    assert!(head.secret && head.text == "\n", "made a secret, kept");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].buffer, id, "back in the .env");

    // An edit, flushed: no history row, no file moment, no text row.
    d.keys(&mut app, "x");
    d.frame(&mut app);
    d.frame(&mut app);
    app.sync_histories(true);
    app.flush_moments();
    let store = app.store.clone().unwrap();
    assert!(
        store
            .load_history(&kawoosh::history::file_key(&env))
            .is_none(),
        "no history row"
    );
    assert!(
        store
            .moment(&MomentKey::new("file", &env.display().to_string(), ""))
            .is_none(),
        "no file moment"
    );
    assert!(
        store
            .moment(&kawoosh::moments::text_key("TOKEN=hunter22\n"))
            .is_none(),
        "no text row"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `zv` shows the mask under the caret, that one alone; the caret
/// leaving it hides it again.
#[test]
fn zv_reveals_the_mask_under_the_caret_until_it_leaves() {
    let dir = tmp("reveal");
    let env = dir.join("app.env");
    std::fs::write(&env, "A=first-secret\nB=second-secret\n").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&env);
    d.frame(&mut app);
    assert!(!drawn(&d).contains("first-secret"));
    // On the value, `zv`.
    d.keys(&mut app, "3l");
    d.keys(&mut app, "zv");
    d.frame(&mut app);
    let shown = drawn(&d);
    assert!(shown.contains("first-secret"), "revealed: {shown}");
    assert!(
        !shown.contains("second-secret"),
        "only the one under the caret"
    );
    // Away from it, hidden again.
    d.keys(&mut app, "j");
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!drawn(&d).contains("first-secret"));
    // Not on a mask: said so.
    d.keys(&mut app, "0zv");
    assert_eq!(app.ed.message, "no mask under the caret");
    std::fs::remove_dir_all(&dir).ok();
}

/// A secret nothing puts is forgotten after `secrets.forget_secs`, and
/// one put is kept that long again from the put; a text put into a
/// private buffer is a secret from then on — kept for the next put, and
/// forgotten on the same timer.
#[test]
fn a_secret_is_forgotten_on_a_timer_and_a_put_into_a_private_buffer_is_one() {
    let dir = tmp("forget");
    let env = dir.join(".env");
    std::fs::write(&env, "KEY=value\n").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&env);
    d.frame(&mut app);
    ex(&mut d, &mut app, "set secrets.forget_secs=1");
    d.keys(&mut app, "yy");
    assert!(app.ed.memory.head().is_some_and(|m| m.secret));
    // In use, kept: a put at 0.7 s carries it past the first second.
    std::thread::sleep(Duration::from_millis(700));
    d.keys(&mut app, "p");
    std::thread::sleep(Duration::from_millis(500));
    d.frame(&mut app);
    assert!(
        app.ed.memory.head().is_some_and(|m| m.secret),
        "a put keeps it"
    );
    std::thread::sleep(Duration::from_millis(1100));
    d.frame(&mut app);
    assert!(
        app.ed.memory.head().is_none_or(|m| !m.secret),
        "forgotten after a second"
    );

    // A yank from a plain scratch, put into the private file: gone.
    ex(&mut d, &mut app, "enew");
    d.keys(&mut app, "iplain");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "yiw");
    assert!(
        app.ed
            .memory
            .head()
            .is_some_and(|m| !m.secret && m.text == "plain")
    );
    ex(&mut d, &mut app, "b #");
    ex(&mut d, &mut app, &format!("e {}", env.display()));
    d.keys(&mut app, "p");
    assert!(
        app.ed
            .memory
            .head()
            .is_some_and(|m| m.secret && m.text == "plain"),
        "put into a private buffer, a secret"
    );
    std::thread::sleep(Duration::from_millis(1100));
    d.frame(&mut app);
    assert!(
        app.ed.memory.moments().iter().all(|m| m.text != "plain"),
        "and forgotten on the timer"
    );
    d.keys(&mut app, "p");
    assert!(
        app.ed.message.contains("secret is gone"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A rule is data: a user's `files` rule makes a file private and masks
/// it, and `false` switches a bundled one off.
#[test]
fn a_rule_is_a_setting() {
    let dir = tmp("rule");
    let conf = dir.join("app.conf");
    std::fs::write(&conf, "password = swordfish\nname = kawoosh\n").unwrap();
    let env = dir.join(".env");
    std::fs::write(&env, "K=v4lue\n").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.ed.settings.set(
        kawoosh_editor::settings::Layer::User,
        "secrets.masks.conf",
        kawoosh_editor::Setting::Table(
            [
                (
                    "files".to_string(),
                    kawoosh_editor::Setting::Str("*.conf".into()),
                ),
                (
                    "pattern".to_string(),
                    kawoosh_editor::Setting::Str(r"^password\s*=\s*(.+)$".into()),
                ),
            ]
            .into_iter()
            .collect(),
        ),
    );
    app.ed.settings.set(
        kawoosh_editor::settings::Layer::User,
        "secrets.masks.env",
        kawoosh_editor::Setting::Bool(false),
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {}", conf.display()));
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
    let shown = drawn(&d);
    assert!(
        !shown.contains("swordfish") && shown.contains("kawoosh"),
        "{shown}"
    );
    ex(&mut d, &mut app, &format!("e {}", env.display()));
    assert!(!app.ed.buffer_of(app.focused_view().unwrap()).private);
    assert!(drawn(&d).contains("v4lue"), "the env rule is off");
    std::fs::remove_dir_all(&dir).ok();
}

/// Frames until `f` holds, for a process's answer to land.
#[cfg(unix)]
fn until(d: &mut Drive, app: &mut Kawoosh, f: impl Fn(&Kawoosh) -> bool) -> bool {
    for _ in 0..400 {
        if f(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
        d.frame(app);
    }
    f(app)
}

/// A stand-in `ansible-vault` for the tests: it wants an
/// `ansible.cfg` where it runs (as the real one finds its password
/// file), says so and fails without one, counts its runs in `runs`,
/// strips the header to view and adds it to encrypt. A `sh` script, so
/// the tests on it are Unix's.
#[cfg(unix)]
fn fake_vault(dir: &std::path::Path) -> std::path::PathBuf {
    let tool = dir.join("fake-vault");
    let runs = dir.join("runs");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\necho run >> '{}'\n[ -f ansible.cfg ] || {{ echo 'ERROR! no vault secrets found' >&2; exit 1; }}\ncase \"$1\" in\n  view) tail -n +2 \"$2\" ;;\n  encrypt) sleep 0.2; {{ echo '$ANSIBLE_VAULT;1.1;FAKE'; cat; }} > \"$3\" ;;\nesac\n",
            runs.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    tool
}

#[cfg(unix)]
fn vault_app(tool: &std::path::Path) -> (Drive, Kawoosh) {
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("set secrets.vault_command={}", tool.display()),
    );
    (d, app)
}

/// An Ansible vault opens decrypted in a private scratch, its values
/// masked, the tool run where the project's `ansible.cfg` is — two
/// directories above the vault here — and `%` in the scratch the vault;
/// `:w` encrypts it back over the file through stdin.
#[test]
#[cfg(unix)]
fn a_vault_file_opens_decrypted_and_writes_back_encrypted() {
    let dir = tmp("vault");
    let tool = fake_vault(&dir);
    std::fs::write(dir.join("ansible.cfg"), "[defaults]\n").unwrap();
    std::fs::create_dir_all(dir.join("inventory/all")).unwrap();
    let vault = dir.join("inventory/all/vault.yml");
    std::fs::write(&vault, "$ANSIBLE_VAULT;1.1;FAKE\ndb_password: s3cret\n").unwrap();

    let (mut d, mut app) = vault_app(&tool);
    ex(&mut d, &mut app, &format!("e {}", vault.display()));
    let name = format!("vault: {}", vault.display());
    assert!(
        until(&mut d, &mut app, |a| a.focused_view().is_some_and(|v| a
            .ed
            .buffer_of(v)
            .text()
            .contains("db_password"))),
        "decrypted: {}",
        app.ed.message
    );
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.name, name);
    assert!(buf.private);
    assert_eq!(
        app.ed.expand_percent(v, "ansible-vault view %").unwrap(),
        format!("ansible-vault view '{}'", vault.display()),
        "% is the vault"
    );
    d.frame(&mut app);
    let shown = drawn(&d);
    assert!(
        !shown.contains("s3cret") && shown.contains("db_password:"),
        "{shown}"
    );

    // An edit, written back: encrypted over the file, the buffer clean.
    d.keys(&mut app, "A!");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    assert!(
        until(&mut d, &mut app, |_| std::fs::read_to_string(&vault)
            .unwrap()
            == "$ANSIBLE_VAULT;1.1;FAKE\ndb_password: s3cret!\n"),
        "{:?}",
        std::fs::read_to_string(&vault)
    );
    assert!(until(&mut d, &mut app, |a| !a
        .ed
        .buffer_of(a.focused_view().unwrap())
        .modified));
    // The buffer holds what it held: the write used to refill it with
    // the text it had let go of, and leave it empty.
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "db_password: s3cret!\n");

    // An edit typed while the tool encrypts is kept, and the buffer is
    // modified by it: what was written is the text before it.
    ex(&mut d, &mut app, "w");
    d.keys(&mut app, "A?");
    d.key(&mut app, "escape", KeyMods::default());
    app.ed.message.clear();
    assert!(
        until(&mut d, &mut app, |a| a.ed.message.contains("encrypted")),
        "{}",
        app.ed.message
    );
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "db_password: s3cret!?\n");
    assert!(app.ed.buffer_of(v).modified, "the edit is not written");
    assert_eq!(
        std::fs::read_to_string(&vault).unwrap(),
        "$ANSIBLE_VAULT;1.1;FAKE\ndb_password: s3cret!\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A vault the tool cannot open: the ciphertext in the pane, what the
/// tool said in a toast that stays, and the tool run once — the opener
/// used to be asked twice per open, and the fallback's second ask
/// decrypted again, for ever.
#[test]
#[cfg(unix)]
fn a_vault_that_does_not_decrypt_says_why_once() {
    let dir = tmp("vault-fail");
    let tool = fake_vault(&dir);
    let vault = dir.join("vault.yml");
    std::fs::write(&vault, "$ANSIBLE_VAULT;1.1;FAKE\nx: y\n").unwrap();
    let (mut d, mut app) = vault_app(&tool);
    ex(&mut d, &mut app, &format!("e {}", vault.display()));
    assert!(
        until(&mut d, &mut app, |a| a.focused_view().is_some_and(|v| a
            .ed
            .buffer_of(v)
            .path
            .as_deref()
            == Some(vault.as_path()))),
        "the ciphertext: {}",
        app.ed.message
    );
    for _ in 0..20 {
        d.frame(&mut app);
        std::thread::sleep(Duration::from_millis(10));
    }
    let runs = std::fs::read_to_string(dir.join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 1, "one run");
    assert!(
        app.notes
            .log
            .iter()
            .any(|n| n.text.contains("no vault secrets found")),
        "the tool's word in a toast"
    );
    assert!(
        app.ed.message.contains("could not decrypt"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A paste the pasteboard marked concealed (a password manager's copy,
/// kui F84) is put as a secret — not a `text` moment, put again by `p`
/// until its time is up; an unmarked one is an ordinary clipboard
/// moment.
#[test]
fn a_concealed_paste_is_a_secret() {
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "x\n");
    d.frame(&mut app);
    ex(&mut d, &mut app, "paste clipboard");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "hunter22".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(v).text().contains("hunter22"), "put");
    assert!(
        app.ed
            .memory
            .moments()
            .iter()
            .all(|m| m.text != "hunter22" || m.secret),
        "a secret"
    );
    d.keys(&mut app, "p");
    assert_eq!(
        app.ed.buffer_of(v).text().matches("hunter22").count(),
        2,
        "put again"
    );
    ex(&mut d, &mut app, "paste clipboard");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "plain".into(),
            marks: kui_native::ClipboardMarks::default(),
        },
    );
    d.frame(&mut app);
    assert!(
        app.ed
            .memory
            .head()
            .is_some_and(|m| m.text == "plain" && !m.secret)
    );
}

/// A `*.secret.json` is private, its values masked and its keys kept:
/// a pair's value, an array's bare one, an inline array whole; a line
/// opening a nested object, and a closing one, are not values.
#[test]
fn secret_json_values_are_masked() {
    let dir = tmp("secret-json");
    let file = dir.join("app.secret.json");
    std::fs::write(
        &file,
        concat!(
            "{\n",
            "  \"token\": \"tok-0123456789\",\n",
            "  \"port\": 5432,\n",
            "  \"nested\": {\n",
            "    \"inner\": \"hidden-inner\"\n",
            "  },\n",
            "  \"hosts\": [\"host-one\", \"host-two\"],\n",
            "  \"user\": \"u-one\", \"pass\": \"p-two\",\n",
            "  \"list\": [\n",
            "    \"bare-item\"\n",
            "  ]\n",
            "}\n"
        ),
    )
    .unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&file);
    d.frame(&mut app);
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
    let shown = drawn(&d);
    for kept in [
        "\"token\"",
        "\"port\"",
        "\"nested\": {",
        "\"inner\"",
        "\"hosts\"",
        "\"list\": [",
    ] {
        assert!(shown.contains(kept), "{kept} stays: {shown}");
    }
    for hidden in [
        "tok-0123456789",
        "5432",
        "hidden-inner",
        "host-one",
        "host-two",
        "u-one",
        "p-two",
        "bare-item",
    ] {
        assert!(!shown.contains(hidden), "{hidden} shown: {shown}");
    }
    let rows = d.line_rows();
    assert!(
        rows.iter().any(|r| r == "  \"token\": ••••••••,"),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|r| r == "  \"hosts\": ••••••••,"),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|r| r == "  \"user\": ••••••••,"),
        "{rows:?}"
    );
    assert!(rows.iter().any(|r| r == "  \"nested\": {"), "{rows:?}");
    assert!(rows.iter().any(|r| r == "    ••••••••"), "{rows:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A `*.key` file is masked but for its comments, a `.vault_pass` whole;
/// every mask is the same eight `•` whatever it hides.
#[test]
fn key_files_and_vault_passes_are_masked() {
    let dir = tmp("keys");
    let key = dir.join("master.key");
    std::fs::write(&key, "# the master key\n0123456789abcdef0123456789abcdef\n").unwrap();
    let pass = dir.join(".vault_pass");
    std::fs::write(&pass, "pw\n").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&key);
    d.frame(&mut app);
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
    let shown = drawn(&d);
    assert!(shown.contains("# the master key"), "comments stay: {shown}");
    assert!(!shown.contains("0123456789"), "{shown}");
    assert!(
        shown.contains("••••••••") && !shown.contains("•••••••••"),
        "eight: {shown}"
    );
    // On the masked line the row's text is still the stand-in (the
    // caret over it is `secrets::mask_at`'s, unit-tested).
    d.keys(&mut app, "j");
    d.frame(&mut app);
    assert!(
        d.line_rows().iter().any(|r| r == "••••••••"),
        "{:?}",
        d.line_rows()
    );
    ex(&mut d, &mut app, &format!("e {}", pass.display()));
    let shown = drawn(&d);
    assert!(
        !shown.lines().any(|l| l == "pw") && shown.contains("••••••••"),
        "{shown}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// From a vault's scratch `-` lists the vault's own directory, its
/// line under the caret — the scratch is no file, but it stands for
/// one (`about`, what `%` names); it used to list the working
/// directory. And ⌘C puts a secret on the system clipboard, marked
/// concealed and transient for kui to write, never
/// the plain clipboard (secrets.md Decision 8) — the selection's from
/// visual mode, the newest yank's from normal mode.
#[test]
#[cfg(unix)]
fn a_vault_scratch_goes_up_to_its_directory_and_copies_concealed() {
    let dir = tmp("vault-up");
    let tool = fake_vault(&dir);
    std::fs::write(dir.join("ansible.cfg"), "[defaults]\n").unwrap();
    std::fs::create_dir_all(dir.join("inventory/all")).unwrap();
    let vault = dir.join("inventory/all/vault.yml");
    std::fs::write(
        &vault,
        "$ANSIBLE_VAULT;1.1;FAKE\ndb_password: s3cret\nuser: me\n",
    )
    .unwrap();
    let (mut d, mut app) = vault_app(&tool);
    ex(&mut d, &mut app, &format!("e {}", vault.display()));
    assert!(
        until(&mut d, &mut app, |a| a.focused_view().is_some_and(|v| a
            .ed
            .buffer_of(v)
            .text()
            .contains("db_password"))),
        "decrypted: {}",
        app.ed.message
    );
    let cmd = KeyMods::NONE.with_super();
    let secrets_out = |d: &mut Drive| -> Vec<String> {
        d.core
            .take_menu_actions()
            .into_iter()
            .filter_map(|a| match a {
                kui_native::MenuAction::SetClipboardSecret { text } => Some(text),
                _ => None,
            })
            .collect()
    };

    // Visual: the selection, concealed.
    d.keys(&mut app, "V");
    d.key(&mut app, "c", cmd);
    d.frame(&mut app);
    assert_eq!(secrets_out(&mut d), ["db_password: s3cret\n"]);
    assert_ne!(app.clipboard_last(), Some("db_password: s3cret\n"));
    assert!(
        app.ed.memory.head().is_some_and(|m| m.secret),
        "a secret still"
    );
    // Normal: the newest yank.
    d.keys(&mut app, "jyy");
    d.frame(&mut app);
    assert_eq!(
        secrets_out(&mut d),
        ["user: me\n"],
        "`yy` copies the line concealed"
    );
    d.key(&mut app, "c", cmd);
    d.frame(&mut app);
    assert_eq!(secrets_out(&mut d), ["user: me\n"]);

    // Up: the vault's directory, not the working directory.
    d.keys(&mut app, "-");
    assert!(
        until(&mut d, &mut app, |a| a
            .ed
            .buffer_of(a.focused_view().unwrap())
            .name
            .starts_with("dir: ")),
        "a listing"
    );
    let v = app.focused_view().unwrap();
    let name = app.ed.buffer_of(v).name.clone();
    assert!(name.ends_with("inventory/all"), "{name}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A picker shows an open vault as its pane does: the buffers picker's
/// preview and the lines picker's rows mask the values. The scratch
/// has no path, and its rule is the one the plugin asked for
/// (`mask_with`), which the preview's own rule lookup never saw — the
/// values were drawn, and so were in kui (2026-10-16, a screenshot).
#[test]
#[cfg(unix)]
fn a_picker_masks_an_open_vault_as_its_pane_does() {
    let dir = tmp("vault-preview");
    let tool = fake_vault(&dir);
    std::fs::write(dir.join("ansible.cfg"), "[defaults]\n").unwrap();
    let vault = dir.join("vault.yml");
    std::fs::write(&vault, "$ANSIBLE_VAULT;1.1;FAKE\ndb_password: s3cret\n").unwrap();
    let plain = dir.join("site.yml");
    std::fs::write(&plain, "- hosts: all\n").unwrap();
    let (mut d, mut app) = vault_app(&tool);
    ex(&mut d, &mut app, &format!("e {}", vault.display()));
    assert!(
        until(&mut d, &mut app, |a| a.focused_view().is_some_and(|v| a
            .ed
            .buffer_of(v)
            .text()
            .contains("db_password"))),
        "decrypted: {}",
        app.ed.message
    );
    // The lines picker, on the vault.
    d.keys(&mut app, " /");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let shown = drawn(&d);
    assert!(shown.contains("db_password:"), "the rows: {shown}");
    assert!(!shown.contains("s3cret"), "the lines picker: {shown}");
    d.press(&mut app, "<C-c>");
    // The buffers picker from another file: the vault's row first, its
    // preview beside.
    ex(&mut d, &mut app, &format!("e {}", plain.display()));
    d.keys(&mut app, "  ");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let shown = drawn(&d);
    assert!(shown.contains("db_password:"), "the preview: {shown}");
    assert!(!shown.contains("s3cret"), "the buffers preview: {shown}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mask_colours_on_open_and_after_uncomment() {
    let dir = tmp("colour");
    let file = dir.join("vault.yml");
    std::fs::write(&file, "targets: [one, two]\n").unwrap();
    let mut app = Kawoosh::from_file(&file);
    let color = kui_native::Color::rgba8(121, 42, 207, 255);
    app.scripting
        .colors
        .insert(kawoosh_languages::Token::String, color);
    let mut d = Drive::new(900.0, 500.0);
    let check = |d: &Drive| {
        assert_eq!(d.line_rows()[0], "targets: ••••••••");
        assert_eq!(
            d.core
                .drawn()
                .0
                .quads
                .iter()
                .filter(|q| q.color == color)
                .count(),
            8,
            "all eight mask glyphs have the value colour"
        );
    };
    d.frame(&mut app);
    check(&d);
    d.press(&mut app, "gcc");
    app.wait_for_syntax();
    d.frame(&mut app);
    assert!(d.line_rows()[0].starts_with('#'));
    assert!(!d.core.drawn().0.quads.iter().any(|q| q.color == color));
    d.press(&mut app, "gcc");
    check(&d);
    app.wait_for_syntax();
    d.frame(&mut app);
    check(&d);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dotenv_name_is_visible_while_typing() {
    let dir = tmp("typing");
    let env = dir.join(".env");
    std::fs::write(&env, "A=one\n  export \n").unwrap();
    let mut app = Kawoosh::from_file(&env);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.press(&mut app, "jATOKEN");
    assert_eq!(d.line_rows()[1], "  export TOKEN");
    d.press(&mut app, "=v<Esc>k0o");
    for prefix in ["N", "Na", "Nam", "Name"] {
        d.keys(&mut app, &prefix[prefix.len() - 1..]);
        assert_eq!(d.line_rows()[1], prefix);
    }
    d.keys(&mut app, "=abc");
    assert_eq!(d.line_rows()[1], "Name=••••••••");
    // The same letters inside a multiline value or after a continuation stay hidden.
    d.press(&mut app, "<Esc>oLIST=\"<CR>Name");
    assert_eq!(d.line_rows()[3], "••••••••");
    d.press(&mut app, "\"<CR>OTHER=x\\<CR>Name");
    assert_eq!(d.line_rows()[5], "••••••••");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mask_toggle_is_local_to_the_open_file() {
    let dir = tmp("toggle");
    let a = dir.join("a.env");
    let b = dir.join("b.env");
    std::fs::write(&a, "A=one").unwrap();
    std::fs::write(&b, "B=two").unwrap();
    let mut app = Kawoosh::from_file(&a);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "mask toggle");
    assert_eq!(d.line_rows()[0], "A=one");
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    assert_eq!(d.line_rows()[0], "B=••••••••");
    ex(&mut d, &mut app, &format!("e {}", a.display()));
    assert_eq!(d.line_rows()[0], "A=one");
    ex(&mut d, &mut app, "mask toggle");
    assert_eq!(d.line_rows()[0], "A=••••••••");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inner_mask_yanks_the_whole_value_from_normal_and_visual_mode() {
    let dir = tmp("yank-under");
    let env = dir.join(".env");
    std::fs::write(&env, "KEY=\"one\ntwo\"\n").unwrap();
    let mut app = Kawoosh::from_file(&env);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, "yiw");
    assert_eq!(app.ed.memory.head().unwrap().text, "KEY");
    d.keys(&mut app, "jly");
    assert!(app.ed.pending_op.is_some());
    assert_eq!(app.ed.memory.head().unwrap().text, "KEY");
    d.keys(&mut app, "im");
    assert_eq!(app.ed.memory.head().unwrap().text, "\"one\ntwo\"");
    assert!(app.ed.memory.head().unwrap().secret);
    assert!(d.core.take_menu_actions().iter().any(|a| matches!(a,
        kui_native::MenuAction::SetClipboardSecret { text } if text == "\"one\ntwo\"")));
    d.keys(&mut app, "yy");
    assert_eq!(app.ed.memory.head().unwrap().text, "KEY=\"one\n");
    d.keys(&mut app, "vim");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.mode(v), kawoosh_editor::Mode::Visual);
    let selection = app.ed.views[v].sels.primary();
    assert_eq!((selection.start(), selection.end()), (4, 12));
    d.keys(&mut app, "y");
    assert_eq!(app.ed.memory.head().unwrap().text, "\"one\ntwo\"");
    d.keys(&mut app, "0yim");
    assert!(app.ed.pending_op.is_none());
    assert_eq!(app.ed.memory.head().unwrap().text, "\"one\ntwo\"");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mask_in_markdown_can_be_toggled_and_yanked() {
    let dir = tmp("markdown");
    let file = dir.join("notes.md");
    let block = "-----BEGIN PRIVATE KEY-----\nfixture\n-----END PRIVATE KEY-----";
    std::fs::write(&file, format!("# Notes\n\n{block}\n")).unwrap();
    let mut app = Kawoosh::from_file(&file);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    assert!(!app.ed.buffer_of(app.focused_view().unwrap()).private);
    assert!(!drawn(&d).contains("fixture"));
    ex(&mut d, &mut app, "mask toggle");
    assert!(drawn(&d).contains("fixture"));
    d.press(&mut app, "4Gyim");
    let head = app.ed.memory.head().unwrap();
    assert!(head.secret);
    assert_eq!(head.text, block);
    ex(&mut d, &mut app, "mask toggle");
    assert!(!drawn(&d).contains("fixture"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recovery_never_prints_a_masked_value_deleted_from_the_live_text() {
    for (draft, mask, clear) in [
        (false, "mask_with('vault')", false),
        (true, "mask_with('vault')", false),
        (false, "mask({{7,20}})", false),
        (true, "mask({{7,20}})", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, mut app) = launch(&dir.path().join("state.db"));
        let lua = app.attach_lua().unwrap();
        d.extension("lua", lua).unwrap();
        app.histories.quiet = Duration::from_secs(3600);
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "token: fixture-value\nkeep\n").unwrap();
        d.frame(&mut app);
        ex(&mut d, &mut app, &format!("e {}", path.display()));
        ex(&mut d, &mut app, &format!("lua kawoosh.buf.{mask}"));
        if draft {
            d.press(&mut app, "ggA-draft<Esc>");
            app.sync_histories(true);
        }
        d.press(&mut app, "ggdd");
        d.frame(&mut app);
        if clear {
            ex(&mut d, &mut app, "lua kawoosh.buf.mask({})");
        }
        ex(&mut d, &mut app, "recovery");
        let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
        assert!(text.contains("masked text hidden"), "{text}");
        assert!(!text.contains("fixture-value"));
        assert!(!drawn(&d).contains("fixture-value"));
    }
}

#[test]
fn delayed_private_paste_does_not_follow_focus_or_reach_an_ordinary_draft() {
    let dir = tmp("delayed-private");
    let file = dir.join("public.txt");
    std::fs::write(&file, "one\n").unwrap();
    std::fs::write(dir.join("private.txt"), "private\n").unwrap();
    let open = || {
        let mut d = Drive::new(960., 540.);
        let mut app = Kawoosh::from_file(&file);
        app.set_cwd(&dir);
        app.open_store(Some(&dir.join("state.db")));
        d.frame(&mut app);
        app.wait_for_open();
        d.frame(&mut app);
        (d, app)
    };
    {
        let (mut d, mut app) = open();
        let public = app.focused_view().unwrap();
        d.press(&mut app, "<C-w>v:e private.txt<CR>");
        app.wait_for_open();
        d.frame(&mut app);
        d.press(&mut app, ":mask private on<CR>i");
        assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
        app.menu_edit("paste");
        d.frame(&mut app);
        assert!(d.core.awaiting_paste());
        d.press(&mut app, "<Esc><C-w>hi");
        d.frame(&mut app);
        assert_eq!(app.focused_view(), Some(public));
        d.input(
            &mut app,
            kui_native::InputEvent::Paste {
                text: "demo_marker_42".into(),
                marks: kui_native::ClipboardMarks::SECRET,
            },
        );
        d.frame(&mut app);
        assert_eq!(app.ed.buffer_of(public).text(), "one\n");
        d.press(&mut app, "<Esc>:qa<CR>");
        d.frame(&mut app);
    }
    let (_d, app) = open();
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "one\n"
    );
}

#[test]
fn private_buffer_lookup_failure_omits_the_argument_from_messages() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":b ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "demo_marker_42", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert!(app.ed.message.contains("buffer"));
    assert!(!app.ed.message.contains("demo_marker_42"));
    assert!(!app.notes.render_log().contains("demo_marker_42"));
    assert!(!drawn(&d).contains("demo_marker_42"));
}

#[cfg(unix)]
#[test]
fn private_bang_never_uses_the_command_as_a_terminal_title() {
    let mut app = Kawoosh::new("t", "");
    drive::posix_shell(&mut app);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":!true ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "demo_marker_42", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    let id = app.term_of_focused().unwrap();
    assert!(!app.term_title(id).contains("demo_marker_42"));
    assert!(until(&mut d, &mut app, |app| app
        .terms
        .done
        .contains_key(&id)));
    assert!(!app.term_title(id).contains("demo_marker_42"));
    assert!(!drawn(&d).contains("demo_marker_42"));
    d.press(&mut app, "r");
    assert_eq!(app.term_of_focused(), Some(id));
    assert!(app.ed.message.contains("private command"));
}

#[cfg(unix)]
#[test]
fn private_terminal_commands_leave_no_title_or_rerun_text() {
    for prefix in [":terminal sleep 1 # ", ":terminal here sleep 1 # "] {
        let mut app = Kawoosh::new("t", "");
        drive::posix_shell(&mut app);
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, prefix);
        let field = app.ed.prompt_view().unwrap();
        app.ed.paste_text_marked(field, "demo_marker_42", true);
        d.press(&mut app, "<CR>");
        d.frame(&mut app);
        let id = app.term_of_focused().unwrap();
        assert!(!app.term_title(id).contains("demo_marker_42"));
        assert!(app.terms.spawned[&id].cmd.is_none());
        assert!(!drawn(&d).contains("demo_marker_42"));
    }
}

#[cfg(unix)]
#[test]
fn private_shell_path_is_omitted_from_session_data() {
    let dir = tmp("shell-path");
    let path = dir.join("demo_shell_path");
    std::os::unix::fs::symlink("/bin/sh", &path).unwrap();
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":terminal shell ");
    let field = app.ed.prompt_view().unwrap();
    app.ed
        .paste_text_marked(field, path.to_str().unwrap(), true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    let id = app.term_of_focused().unwrap();
    assert!(app.terms.spawned[&id].shell.is_none());
    assert!(!format!("{:?}", app.session_data()).contains("demo_shell_path"));
}

#[test]
fn restart_keeps_public_history_but_cannot_replay_past_a_private_line() {
    let dir = tmp("private-replay");
    let file = dir.join("sample.txt");
    std::fs::write(&file, "a\nb\nab").unwrap();
    let store = dir.join("state.db");
    {
        let mut d = Drive::new(960., 540.);
        let mut app = Kawoosh::from_file(&file);
        app.set_cwd(&dir);
        app.open_store(Some(&store));
        d.frame(&mut app);
        app.wait_for_open();
        d.frame(&mut app);
        d.press(&mut app, ":s/a/X/<CR>j:s/b/");
        let field = app.ed.prompt_view().unwrap();
        app.ed.paste_text_marked(field, "Y", true);
        d.press(&mut app, "/<CR>j");
        d.frame(&mut app);
        app.save_session();
    }
    let mut d = Drive::new(960., 540.);
    let mut app = Kawoosh::new("t", "");
    app.set_cwd(&dir);
    app.open_store(Some(&store));
    assert!(app.restore_session());
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.cmd_history, ["s/a/X/"]);
    d.press(&mut app, "G0@:");
    assert!(app.ed.buffer_of(v).text().ends_with("ab"));
    d.press(&mut app, ":s/a/Z/<CR>");
    assert!(!app.ed.last_command_private);
}

#[test]
fn replay_marker_is_shared_between_windows_and_retried_on_flush() {
    let dir = tmp("replay-windows");
    let path = dir.join("state.db");
    let mut app = Kawoosh::new("t", "a");
    app.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    let other = rusqlite::Connection::open(&path).unwrap();
    let private = |app: &mut Kawoosh, d: &mut Drive| {
        d.press(app, ":echo ");
        let field = app.ed.prompt_view().unwrap();
        app.ed.paste_text_marked(field, "demo_marker_42", true);
        d.press(app, "<CR>");
        d.frame(app);
    };
    let store = app.store.clone().unwrap();
    private(&mut app, &mut d);
    assert_eq!(store.get("prompt", "replay-blocked").as_deref(), Some("1"));
    store.set("prompt", "replay-blocked", "0").unwrap();
    private(&mut app, &mut d);
    assert_eq!(store.get("prompt", "replay-blocked").as_deref(), Some("1"));
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.press(&mut app, ":s/a/b/<CR>");
    d.frame(&mut app);
    other.execute_batch("ROLLBACK").unwrap();
    app.flush_moments();
    assert_eq!(store.get("prompt", "replay-blocked").as_deref(), Some("0"));
}

#[cfg(unix)]
#[test]
fn plain_shells_from_a_private_buffer_still_restore() {
    for cmd in [":terminal<CR>", ":terminal here<CR>"] {
        let mut app = Kawoosh::new("t", "");
        drive::posix_shell(&mut app);
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, ":mask private on<CR>");
        assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
        d.press(&mut app, cmd);
        d.frame(&mut app);
        let id = app.term_of_focused().unwrap();
        assert!(!app.terms.spawned[&id].private);
        assert!(format!("{:?}", app.session_data()).contains("restore: true"));
    }
}

fn submit_concealed(d: &mut Drive, app: &mut Kawoosh, prefix: &str, argument: &str) {
    d.press(app, prefix);
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, argument, true);
    d.press(app, "<CR>");
    d.frame(app);
}

fn assert_marker_hidden(d: &Drive, app: &Kawoosh) {
    assert!(!app.ed.message.contains("demo_marker_42"));
    assert!(!app.notes.render_log().contains("demo_marker_42"));
    assert!(!drawn(d).contains("demo_marker_42"));
}

#[cfg(unix)]
#[test]
fn private_recording_hides_the_command_but_still_records() {
    // Isolate the automatic recordings directory without changing the
    // environment of any other test in this binary.
    if std::env::var_os("KAWOOSH_RECORD_TEST_CHILD").is_none() {
        let dir = tempfile::tempdir().unwrap();
        let status = kawoosh_systems::spawn::status(
            std::process::Command::new(std::env::current_exe().unwrap())
                .env("XDG_DATA_HOME", dir.path())
                .env("KAWOOSH_RECORD_TEST_CHILD", "1")
                .args([
                    "--exact",
                    "private_recording_hides_the_command_but_still_records",
                ]),
        )
        .unwrap();
        assert!(status.success());
        return;
    }
    let mut app = Kawoosh::new("t", "");
    drive::posix_shell(&mut app);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    submit_concealed(
        &mut d,
        &mut app,
        ":terminal record sleep 2 # ",
        "demo_marker_42",
    );
    let id = app.term_of_focused().unwrap();
    assert_eq!(app.term_title(id), "terminal · recording");
    assert_marker_hidden(&d, &app);
    let file = app.terms.map[&id].recording().unwrap().to_path_buf();
    app.shell_command("terminal record stop", &[], None);
    assert!(file.is_file());
    assert_eq!(app.term_title(id), "terminal");
    assert_marker_hidden(&d, &app);

    // The on-disk header protects automatic discovery in another window.
    let mut other = Kawoosh::new("t", "");
    drive::posix_shell(&mut other);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut other);
    d.press(&mut other, ":terminal replay<CR>");
    d.frame(&mut other);
    assert!(other.term_of_focused().is_none());
    assert!(other.ed.message.contains("private"));
    let path = file.with_file_name("demo_marker_42.cast");
    submit_concealed(
        &mut d,
        &mut other,
        ":terminal record into ",
        path.to_str().unwrap(),
    );
    let shell = other.term_of_focused().unwrap();
    assert!(other.ed.message.contains("record stop"));
    assert_marker_hidden(&d, &other);
    other.shell_command("terminal record stop", &[], None);
    assert!(path.is_file());
    assert_marker_hidden(&d, &other);
    assert!(!other.terms.spawned[&shell].private);
    assert!(format!("{:?}", other.session_data()).contains("restore: true"));
}

#[test]
fn private_replay_opens_once_without_disclosing_or_reusing_the_path() {
    let dir = tmp("private-replay-path");
    let path = dir.join("demo_marker_42.cast");
    std::fs::write(
        &path,
        "{\"version\":2,\"width\":80,\"height\":24}\n[0.0,\"o\",\"hello\"]\n",
    )
    .unwrap();
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    submit_concealed(
        &mut d,
        &mut app,
        ":terminal replay ",
        path.to_str().unwrap(),
    );
    let id = app.term_of_focused().unwrap();
    assert!(app.term_title(id).starts_with("replay: "));
    assert!(!app.term_title(id).contains("demo_marker_42"));
    assert_marker_hidden(&d, &app);
    std::fs::remove_file(&path).unwrap();
    d.press(&mut app, "r");
    assert!(app.ed.message.contains("cannot be repeated"));
    assert_marker_hidden(&d, &app);
    d.press(&mut app, "q");
    submit_concealed(
        &mut d,
        &mut app,
        ":terminal replay ",
        path.to_str().unwrap(),
    );
    assert!(app.ed.message.contains("replay"));
    assert_marker_hidden(&d, &app);
}

#[cfg(unix)]
#[test]
fn private_shell_failure_hides_the_name_now_and_after_environment_setup() {
    for delayed in [false, true] {
        let dir = tmp("private-shell-error");
        let path = dir.join("demo_marker_42");
        let mut app = Kawoosh::new("t", "");
        app.set_cwd(&dir);
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        if delayed {
            app.io.environments.register(
                "test".into(),
                Some(kawoosh_systems::project_env::Provider {
                    command: vec!["/bin/sh".into(), "-c".into(), "echo '{}'".into()],
                    ..Default::default()
                }),
            );
        }
        submit_concealed(&mut d, &mut app, ":terminal shell ", path.to_str().unwrap());
        assert!(until(&mut d, &mut app, |a| a
            .ed
            .message
            .contains("cannot spawn")));
        assert_marker_hidden(&d, &app);
        assert!(app.term_of_focused().is_none());
    }
}

#[test]
fn a_concealed_prompt_stays_hidden_before_submission_and_during_corrections() {
    let mut app = Kawoosh::new("t", "a");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    for prefix in [":terminal replay ", ":s/a/"] {
        d.press(&mut app, prefix);
        let field = app.ed.prompt_view().unwrap();
        app.ed.paste_text_marked(field, "demo_marker_42", true);
        d.frame(&mut app);
        assert!(app.ed.prompt_text().unwrap().ends_with("demo_marker_42"));
        assert_marker_hidden(&d, &app);
        assert!(app.cmdline_ghost().is_none());
        d.press(&mut app, "x<BS>");
        d.frame(&mut app);
        assert_marker_hidden(&d, &app);
        d.press(&mut app, "<Esc>");
    }
    d.press(&mut app, ":echo visible");
    d.frame(&mut app);
    assert!(drawn(&d).contains("visible"));
}

#[cfg(unix)]
#[test]
fn private_terminal_scrollback_keeps_copied_diagnostics_private() {
    let mut app = Kawoosh::new("t", "");
    drive::posix_shell(&mut app);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    submit_concealed(&mut d, &mut app, ":!echo file.rs:1: ", "demo_marker_42");
    let id = app.term_of_focused().unwrap();
    assert!(until(&mut d, &mut app, |a| a.terms.done.contains_key(&id)));
    d.press(&mut app, "<C-S-x>");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(v).text().contains("demo_marker_42"));
    assert!(app.ed.buffer_of(v).private);
    d.press(&mut app, "ggyy");
    assert!(app.ed.memory.head().unwrap().secret);
}

fn assert_replay_blocked_after_restart(path: &std::path::Path) {
    let mut app = Kawoosh::new("t", "a");
    app.open_store(Some(path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    assert_eq!(app.ed.cmd_history.last().unwrap(), "s/a/b/");
    d.press(&mut app, "@:");
    assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), "a");
}

#[test]
fn an_older_retry_cannot_clear_another_windows_private_submission() {
    for both_busy in [false, true] {
        let path = tmp("retry-order").join("state.db");
        let mut a = Kawoosh::new("t", "a");
        let mut b = Kawoosh::new("t", "a");
        a.open_store(Some(&path));
        b.open_store(Some(&path));
        let mut d = Drive::new(960., 540.);
        let mut h = Drive::new(960., 540.);
        d.frame(&mut a);
        h.frame(&mut b);
        let lock = rusqlite::Connection::open(&path).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        d.press(&mut a, ":s/a/b/<CR>");
        d.frame(&mut a);
        if !both_busy {
            lock.execute_batch("ROLLBACK").unwrap();
        }
        submit_concealed(&mut h, &mut b, ":echo ", "demo_marker_42");
        if both_busy {
            lock.execute_batch("ROLLBACK").unwrap();
        }
        a.flush_moments();
        b.flush_moments();
        assert_replay_blocked_after_restart(&path);
    }
}

#[test]
fn an_unpersisted_command_never_authorizes_replaying_a_different_line() {
    let path = tmp("replay-missing-row").join("state.db");
    let mut a = Kawoosh::new("t", "a");
    a.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut a);
    d.press(&mut a, ":s/a/b/<CR>");
    a.flush_moments();
    submit_concealed(&mut d, &mut a, ":echo ", "demo_marker_42");
    d.press(&mut a, ":echo ");
    let field = a.ed.prompt_view().unwrap();
    a.ed.paste_text(field, &"x".repeat(4100));
    d.press(&mut a, "<CR>");
    a.flush_moments();
    assert_replay_blocked_after_restart(&path);
    d.press(&mut a, ":s/b/c/<CR>");
    assert_replay_blocked_after_restart(&path);
    a.flush_moments();
    let mut b = Kawoosh::new("t", "b");
    b.open_store(Some(&path));
    let mut h = Drive::new(960., 540.);
    h.frame(&mut b);
    h.press(&mut b, "@:");
    assert_eq!(b.ed.buffer_of(b.focused_view().unwrap()).text(), "c");
}

#[test]
fn a_concealed_builder_pattern_stays_hidden_when_reopened_for_correction() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    submit_concealed(&mut d, &mut app, "ggVG<leader>vbp", "demo_marker_42");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("demo_marker_42"));
    assert_marker_hidden(&d, &app);
}

#[test]
fn a_delayed_paste_never_replaces_a_later_selection() {
    for start in ["i", "V"] {
        let mut app = Kawoosh::new("t", "abc\ndef\nghi");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, start);
        app.menu_edit("paste");
        d.frame(&mut app);
        assert!(d.core.awaiting_paste());
        d.press(&mut app, if start == "i" { "<Esc>Vj" } else { "j" });
        d.input(
            &mut app,
            kui_native::InputEvent::Paste {
                text: "X".into(),
                marks: Default::default(),
            },
        );
        d.frame(&mut app);
        assert_eq!(
            app.ed.buffer_of(app.focused_view().unwrap()).text(),
            "abc\ndef\nghi"
        );
    }
}

#[test]
fn reverse_history_flush_still_replays_the_latest_public_submission() {
    let path = tmp("reverse-replay").join("state.db");
    let mut a = Kawoosh::new("t", "a");
    let mut b = Kawoosh::new("t", "a");
    a.open_store(Some(&path));
    b.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    let mut h = Drive::new(960., 540.);
    d.frame(&mut a);
    h.frame(&mut b);
    d.press(&mut a, ":s/a/b/<CR>");
    h.press(&mut b, ":s/a/c/<CR>");
    b.flush_moments();
    a.flush_moments();
    let mut c = Kawoosh::new("t", "a");
    c.open_store(Some(&path));
    let mut g = Drive::new(960., 540.);
    g.frame(&mut c);
    g.press(&mut c, "@:");
    assert_eq!(c.ed.buffer_of(c.focused_view().unwrap()).text(), "c");
}

#[test]
fn truncated_private_cast_does_not_disclose_its_path_on_explicit_replay() {
    let dir = tmp("truncated-cast");
    let path = dir.join("demo_marker_42.cast");
    std::fs::write(
        &path,
        "{\"version\":2,\"width\":80,\"height\":24,\"kawoosh_private\":true}\n[\n",
    )
    .unwrap();
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.keys(&mut app, &format!(":terminal replay {}", path.display()));
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert!(app.ed.message.contains("line 2"), "{}", app.ed.message);
    assert_marker_hidden(&d, &app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn blocked_processes_share_submission_order_after_clock_rollback() {
    // B is a different process with its own memory and no access to
    // A's pending writes. Use a future token in place of changing time.
    const CHILD: &str = "KAWOOSH_REPLAY_ORDER_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = std::path::PathBuf::from(path);
        let mut b = Kawoosh::new("t", "a");
        b.open_store(Some(&path));
        let mut d = Drive::new(960., 540.);
        d.frame(&mut b);
        println!("ready for lock");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        submit_concealed(&mut d, &mut b, ":echo ", "demo_marker_42");
        println!("private queued");
        std::io::stdin().read_line(&mut line).unwrap();
        b.flush_moments();
        return;
    }
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    let path = tmp("replay-processes").join("state.db");
    let mut a = Kawoosh::new("t", "a");
    a.open_store(Some(&path));
    a.store
        .as_ref()
        .unwrap()
        .set("prompt", "replay-token", "04000000000000000000:")
        .unwrap();
    let mut d = Drive::new(960., 540.);
    d.frame(&mut a);
    let mut child = kawoosh_systems::spawn::spawn(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "blocked_processes_share_submission_order_after_clock_rollback",
                "--nocapture",
            ])
            .env(CHILD, &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped()),
    )
    .unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(output.any(|l| l.unwrap().contains("ready for lock")));
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.press(&mut a, ":echo one<CR>:s/a/b/<CR>");
    writeln!(child.stdin.as_mut().unwrap(), "submit").unwrap();
    assert!(output.any(|l| l.unwrap().contains("private queued")));
    lock.execute_batch("ROLLBACK").unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "flush").unwrap();
    assert!(child.wait().unwrap().success());
    a.flush_moments();
    assert_replay_blocked_after_restart(&path);
}

#[test]
#[cfg(unix)]
fn private_vault_link_hides_plugin_success_and_failure_paths() {
    for success in [true, false] {
        let dir = tmp(if success {
            "private-link-ok"
        } else {
            "private-link-err"
        });
        let tool = fake_vault(&dir);
        if success {
            std::fs::write(dir.join("ansible.cfg"), "").unwrap();
        }
        let path = dir.join("demo_marker_42.yml");
        std::fs::write(&path, "$ANSIBLE_VAULT;1.1;FAKE\nx: y\n").unwrap();
        let (mut d, mut app) = vault_app(&tool);
        let t = app.add_headless_terminal();
        app.terms.spawned.entry(t).or_default().private = true;
        app.feed_terminal(
            t,
            format!(
                "\x1b]8;;file://{}\x1b\\docs\x1b]8;;\x1b\\\r\n",
                path.display()
            )
            .as_bytes(),
        );
        for _ in 0..3 {
            d.frame(&mut app);
        }
        assert!(app.open_location_at(t, 0, 1));
        let expected = if success {
            "opened private vault"
        } else {
            "could not decrypt private vault"
        };
        assert!(
            until(&mut d, &mut app, |a| a.ed.message == expected),
            "{}",
            app.ed.message
        );
        d.frame(&mut app);
        assert!(!app.notes.render_log().contains("demo_marker_42"));
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

fn delayed_replay_block(tag: &str, alias: bool, lock_sequence: bool) {
    for private_first in [false, true] {
        let path = tmp(tag).join("state.db");
        let mut a = Kawoosh::new("t", "a");
        let mut b = Kawoosh::new("t", "a");
        a.open_store(Some(&path));
        let second = if alias {
            let alias = path.with_file_name("alias.db");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&path, &alias).unwrap();
            alias
        } else {
            path.clone()
        };
        b.open_store(Some(&second));
        let mut d = Drive::new(960., 540.);
        let mut h = Drive::new(960., 540.);
        d.frame(&mut a);
        h.frame(&mut b);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        d.press(&mut a, ":echo one<CR>:s/a/b/<CR>");
        let guard = lock_sequence.then(|| {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path.with_added_extension("replay-seq"))
                .unwrap();
            file.lock().unwrap();
            file
        });
        submit_concealed(&mut h, &mut b, ":echo ", "demo_marker_42");
        drop(guard);
        db.execute_batch("ROLLBACK").unwrap();
        if private_first {
            b.flush_moments();
            a.flush_moments();
        } else {
            a.flush_moments();
            b.flush_moments();
        }
        assert_replay_blocked_after_restart(&path);
    }
}

#[test]
fn a_busy_counter_does_not_give_the_private_block_an_older_number() {
    delayed_replay_block("counter-timeout", false, true);
}

#[test]
#[cfg(unix)]
fn symlinked_stores_share_replay_order() {
    delayed_replay_block("counter-alias", true, false);
}

#[test]
fn restart_before_private_flush_rejects_the_stale_public_token() {
    restart_before_flush("restart-before-retry", false);
}

#[test]
fn an_empty_counter_blocks_stale_replay_before_a_private_flush() {
    restart_before_flush("empty-counter", true);
}

fn restart_before_flush(tag: &str, truncate: bool) {
    let path = tmp(tag).join("state.db");
    let mut a = Kawoosh::new("t", "a");
    a.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut a);
    d.press(&mut a, ":s/a/b/<CR>");
    a.flush_moments();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    submit_concealed(&mut d, &mut a, ":echo ", "demo_marker_42");
    db.execute_batch("ROLLBACK").unwrap();
    if truncate {
        std::fs::write(path.with_added_extension("replay-seq"), []).unwrap();
    }
    assert_replay_blocked_after_restart(&path);
}

#[test]
fn a_failed_reservation_blocks_now_and_never_overrides_a_later_command() {
    let path = tmp("counter-before-retry").join("state.db");
    let mut a = Kawoosh::new("t", "a");
    a.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut a);
    d.press(&mut a, ":s/a/b/<CR>");
    a.flush_moments();
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.with_added_extension("replay-seq"))
        .unwrap();
    guard.lock().unwrap();
    submit_concealed(&mut d, &mut a, ":echo ", "demo_marker_42");
    drop(guard);
    assert_replay_blocked_after_restart(&path);
    let mut b = Kawoosh::new("t", "a");
    b.open_store(Some(&path));
    let mut h = Drive::new(960., 540.);
    h.frame(&mut b);
    h.press(&mut b, ":s/a/c/<CR>");
    b.flush_moments();
    a.flush_moments();
    let mut c = Kawoosh::new("t", "a");
    c.open_store(Some(&path));
    let mut g = Drive::new(960., 540.);
    g.frame(&mut c);
    g.press(&mut c, "@:");
    assert_eq!(c.ed.buffer_of(c.focused_view().unwrap()).text(), "c");
}

#[test]
fn an_invalid_replay_token_never_authorizes_its_public_digest() {
    let path = tmp("invalid-token").join("state.db");
    let mut app = Kawoosh::new("t", "a");
    app.open_store(Some(&path));
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":s/a/b/<CR>");
    app.flush_moments();
    let store = app.store.as_ref().unwrap();
    let token = store.get("prompt", "replay-token").unwrap();
    let (_, digest) = token.split_once(':').unwrap();
    // Older stores have no sidecar to catch a corrupt order.
    std::fs::remove_file(path.with_added_extension("replay-seq")).unwrap();
    for order in ["", "1", "not-an-order", "99999999999999999999"] {
        store
            .set("prompt", "replay-token", &format!("{order}:{digest}"))
            .unwrap();
        assert_replay_blocked_after_restart(&path);
    }
}

#[test]
fn a_counted_macro_retries_the_latest_replay_marker_after_a_busy_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut app = Kawoosh::new("t", "a");
    app.open_store(Some(&path));
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.press(&mut app, "qa:echo hi<CR>q");
    app.flush_moments();
    let store = app.store.clone().unwrap();
    let before = store.replay_token().unwrap();
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    d.press(&mut app, "10@a");
    let elapsed = started.elapsed();
    lock.execute_batch("ROLLBACK").unwrap();
    app.flush_moments();
    let after = store.replay_token().unwrap();
    assert_eq!(after.order, before.order + 10);
    assert_eq!(after.digest, before.digest);
    // Ten writer waits would cost at least 2.5 seconds.
    assert!(
        elapsed < std::time::Duration::from_millis(1500),
        "{elapsed:?}"
    );
}

#[test]
fn a_counted_macro_does_not_wait_for_the_replay_counter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut app = Kawoosh::new("t", "a");
    app.open_store(Some(&path));
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.press(&mut app, "qa:s/a/ax/<CR>q");
    app.flush_moments();

    // Another window owns the counter, while SQLite is fully writable.
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.with_added_extension("replay-seq"))
        .unwrap();
    guard.lock().unwrap();
    let started = std::time::Instant::now();
    d.press(&mut app, "10@a");
    let elapsed = started.elapsed();
    drop(guard);
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        format!("a{}", "x".repeat(11))
    );
    app.flush_moments();

    // No ordering was possible. The digest of the last committed
    // command even matches the new history, but must not authorize it.
    let mut other = Kawoosh::new("t", "a");
    other.open_store(Some(&path));
    let mut h = Drive::new(900., 500.);
    h.frame(&mut other);
    assert_eq!(other.ed.cmd_history.last().unwrap(), "s/a/ax/");
    h.press(&mut other, "@:");
    assert_eq!(
        other.ed.buffer_of(other.focused_view().unwrap()).text(),
        "a"
    );
    // Ten 250 ms lock waits used to block input for at least 2.5 s.
    assert!(elapsed < Duration::from_millis(1000), "{elapsed:?}");
}
