use crate::{
    VERSION, app,
    process::{read, run, spawn},
};
use anyhow::{Result, ensure};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

// Check the installed commands, including quoting a path with spaces,
// and that uninstall removes only Kawoosh from shared Open With keys.
fn check_registration(app: &Path, installed: bool) -> Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let exe = app.join("kawoosh.exe");
    let open = format!(r#""{}" --reuse "%1""#, exe.display());
    let background = format!(r#""{}" --reuse "%V""#, exe.display());
    let expected = [
        (r"Classes\*\shell\Kawoosh\command", "", open.as_str()),
        (r"Classes\Directory\shell\Kawoosh\command", "", &open),
        (
            r"Classes\Directory\Background\shell\Kawoosh\command",
            "",
            &background,
        ),
        (
            r"Classes\Applications\kawoosh.exe\shell\open\command",
            "",
            &open,
        ),
        (r"Classes\Kawoosh.File\shell\open\command", "", &open),
        (r"Classes\.txt\OpenWithProgids", "Kawoosh.File", ""),
        (
            r"Kawoosh\Capabilities\FileAssociations",
            ".txt",
            "Kawoosh.File",
        ),
        (
            "RegisteredApplications",
            "Kawoosh",
            r"Software\Kawoosh\Capabilities",
        ),
    ];
    for (path, name, value) in expected {
        let actual = user
            .open_subkey(format!(r"Software\{path}"))
            .and_then(|key| key.get_value::<String, _>(name));
        if installed {
            ensure!(actual? == value, "incorrect registration at {path}");
        } else {
            ensure!(
                matches!(actual, Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "registration left behind at {path}"
            );
        }
    }
    Ok(())
}

// Reuse the binaries built for the editor tests on the disposable Windows
// runner. Exercise the real installer without building a release or fonts.
pub fn smoke_debug() -> Result<()> {
    if env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
        return Ok(());
    }
    let dir = tempfile::tempdir_in(super::runner()?)?;
    let bundle = dir.path().join("bundle");
    fs::create_dir(&bundle)?;
    let debug = crate::build::build(&["--locked", "--bins"], false)?.release_dir()?;
    for name in ["kawoosh.exe", "kawoosh-update.exe", "kawoosh-cli.exe"] {
        let dest = if name == "kawoosh-cli.exe" {
            "kawoosh.com"
        } else {
            name
        };
        fs::copy(debug.join(name), bundle.join(dest))?;
    }
    let setup = dir.path().join("Kawoosh-setup.exe");
    app::installer(&bundle, &setup, true)?;
    smoke(&setup)
}

// :relaunch rolls back if the new process cannot start. Use the helper
// itself as a stand-in editor. With no arguments it exits without a GUI.
fn activate(app: &Path) -> Result<()> {
    let staged = app.with_extension("new");
    let temp = tempfile::tempdir_in(super::runner()?)?;
    let helper = temp.path().join("helper.exe");
    fs::copy(staged.join("kawoosh-update.exe"), &helper)?;
    fs::copy(&helper, staged.join("kawoosh.exe"))?;
    run(Command::new(&helper).arg(app).arg("0").arg(temp.path()))?;
    ensure!(!staged.exists(), "relaunch did not activate the update");
    // A subsequent install must see a stopped editor.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let status = spawn(Command::new(&helper).arg("--running").arg(app))?.wait()?;
        if status.success() {
            break;
        }
        ensure!(
            status.code() == Some(10) && std::time::Instant::now() < deadline,
            "stand-in editor did not exit ({status})"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

pub fn smoke(setup: &Path) -> Result<()> {
    ensure!(
        env::var("GITHUB_ACTIONS").as_deref() == Ok("true"),
        "install smoke test writes HKCU and requires a clean CI runner"
    );
    let dir = tempfile::tempdir_in(super::runner()?)?;
    let app = dir.path().join("Kawoosh smoke");
    let staged = app.with_extension("new");
    let cli = app.join("kawoosh.com");
    let install = |stage| app::install(setup, &app, stage);
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let shared = r"Software\Classes\.txt\OpenWithProgids";
    let other = "KawooshSmoke.OtherEditor";
    user.create_subkey(shared)?.0.set_value(other, &"keep")?;
    let check_other = || -> Result<()> {
        ensure!(
            user.open_subkey(shared)?.get_value::<String, _>(other)? == "keep",
            "Setup modified another editor's registration"
        );
        Ok(())
    };
    install(false)?;
    ensure!(cli.is_file(), "first install failed");
    check_registration(&app, true)?;
    // Updating a second, portable copy cannot take the installed one's place.
    let portable = dir.path().join("Portable");
    fs::create_dir(&portable)?;
    fs::write(portable.join("kawoosh.exe"), [])?;
    app::install(setup, &portable, true)?;
    ensure!(portable.with_extension("new").join("ready").is_file());
    ensure!(
        !portable
            .with_extension("new")
            .join("Uninstall.exe")
            .exists()
    );
    activate(&portable)?;
    check_registration(&app, true)?;

    // Old development installs had App Paths but no uninstall entry.
    user.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Kawoosh")?;
    fs::remove_file(app.join("Uninstall.exe"))?;
    install(true)?;
    ensure!(
        staged.join("Uninstall.exe").is_file(),
        "lost legacy installation"
    );
    activate(&app)?;
    check_registration(&app, true)?;

    // An upgrade from a build without handlers should publish them only
    // once the matching uninstaller is active.
    run(Command::new(app.join("kawoosh-update.exe"))
        .arg("--unregister")
        .arg(&app))?;
    check_registration(&app, false)?;
    check_other()?;
    let exe = app.join("kawoosh.exe");
    fs::copy(
        PathBuf::from(env::var("SystemRoot")?).join("System32/ping.exe"),
        &exe,
    )?;
    let mut running = spawn(
        Command::new(&exe)
            .args(["-t", "127.0.0.1"])
            .stdout(Stdio::null()),
    )?;
    let result = install(false);
    let alive = running.try_wait()?.is_none();
    let _ = running.kill();
    running.wait()?;
    result?;
    ensure!(alive, "setup closed the running process");
    check_registration(&app, false)?;
    let ready = staged.join("ready");
    ensure!(
        fs::read_to_string(&ready)? == VERSION && staged.join("kawoosh-update.exe").is_file(),
        "setup failed to stage the update"
    );
    // A successful no-op must not pass on the previous install's ready file.
    fs::write(&ready, "previous")?;
    install(true)?;
    ensure!(
        fs::read_to_string(&ready)? == VERSION && staged.join("kawoosh-update.exe").is_file(),
        "setup failed to stage with the editor closed"
    );
    check_registration(&app, false)?;
    activate(&app)?;
    check_registration(&app, true)?;
    install(true)?;
    install(false)?;
    ensure!(
        !ready.exists(),
        "setup did not replace the stopped installation"
    );
    ensure!(
        read(Command::new(cli).arg("--version"))?.trim() == format!("kawoosh {VERSION}"),
        "installed CLI failed"
    );
    check_registration(&app, true)?;
    check_other()?;
    // A partial install must still be able to remove its shell commands.
    fs::remove_file(&exe)?;
    // _?= keeps NSIS in this process so we wait for registry cleanup.
    run(Command::new(app.join("Uninstall.exe"))
        .arg("/S")
        .raw_arg(format!("_?={}", app.display())))?;
    check_registration(&app, false)?;
    check_other()?;
    user.open_subkey_with_flags(shared, winreg::enums::KEY_SET_VALUE)?
        .delete_value(other)?;
    Ok(())
}
