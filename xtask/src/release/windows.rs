use crate::{
    VERSION,
    process::{read, run, spawn},
};
use anyhow::{Result, ensure};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn smoke(setup: &Path) -> Result<()> {
    ensure!(
        env::var("GITHUB_ACTIONS").as_deref() == Ok("true"),
        "install smoke test writes HKCU and requires a clean CI runner"
    );
    let dir = tempfile::tempdir_in(super::runner()?)?;
    let app = dir.path().join("Kawoosh smoke");
    let staged = app.with_extension("new");
    let cli = app.join("kawoosh.com");
    let install = |stage: bool| {
        let mut cmd = Command::new(setup);
        cmd.arg("/S");
        if stage {
            cmd.arg("/STAGE");
        }
        // NSIS requires /D last and unquoted, even for paths with spaces.
        run(cmd.raw_arg(format!("/D={}", app.display())))
    };
    install(false)?;
    ensure!(cli.is_file(), "first install failed");
    let exe = app.join("kawoosh.exe");
    fs::copy(
        PathBuf::from(env::var("SystemRoot")?).join("System32/ping.exe"),
        &exe,
    )?;
    let mut running = spawn(
        Command::new(exe)
            .args(["-t", "127.0.0.1"])
            .stdout(Stdio::null()),
    )?;
    let result = install(false);
    let alive = running.try_wait()?.is_none();
    let _ = running.kill();
    running.wait()?;
    result?;
    ensure!(alive, "setup closed the running process");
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
    install(false)?;
    ensure!(
        !ready.exists(),
        "setup did not replace the stopped installation"
    );
    ensure!(
        read(Command::new(cli).arg("--version"))?.trim() == format!("kawoosh {VERSION}"),
        "installed CLI failed"
    );
    Ok(())
}
