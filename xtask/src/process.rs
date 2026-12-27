//! Keep stderr live and never include arguments or environment (signing secrets) in errors.
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, ensure};

pub fn cargo() -> Command {
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(crate::root());
    cmd
}

// Like build.rs, this single-threaded executable has no concurrent spawns.
#[expect(clippy::disallowed_methods, reason = "single spawn site for xtask")]
pub fn spawn(cmd: &mut Command) -> Result<Child> {
    cmd.spawn()
        .with_context(|| format!("starting {}", cmd.get_program().to_string_lossy()))
}

pub fn run(cmd: &mut Command) -> Result<()> {
    let status = spawn(cmd)?.wait()?;
    ensure!(
        status.success(),
        "{} failed ({status})",
        cmd.get_program().to_string_lossy()
    );
    Ok(())
}

pub fn read(cmd: &mut Command) -> Result<String> {
    let output = spawn(cmd.stdout(Stdio::piped()).stdin(Stdio::null()))?.wait_with_output()?;
    ensure!(
        output.status.success(),
        "{} failed ({})",
        cmd.get_program().to_string_lossy(),
        output.status
    );
    Ok(String::from_utf8(output.stdout)?)
}

pub fn host() -> Result<String> {
    Ok(read(Command::new("rustc").args(["--print", "host-tuple"]))?
        .trim()
        .to_owned())
}
