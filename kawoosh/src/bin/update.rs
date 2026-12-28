//! `kawoosh-update APP PID CWD`: the new Kawoosh waiting beside `APP`
//! (`APP.new`) put in its place once the Kawoosh `PID` has quit, and the
//! one then in `APP` started in `CWD` (update.rs). `:relaunch` runs it
//! from a copy in the temp folder, so that it holds neither folder —
//! on Windows, where a folder in use cannot be replaced; elsewhere a
//! new Kawoosh is written over the old and `:relaunch` starts it. A
//! swap that fails leaves both folders as they were and says why in the
//! new one, where the old Kawoosh, started again, reads it.
//!
//! A GUI program on Windows, as `kawoosh` is: no console comes up.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "update/registry.rs"]
mod registry;

use std::path::PathBuf;
use std::time::Duration;

use kawoosh::update::{FAILED, QUIT, gone_within, staged_of, swap_and_start};

/// How long the folder may stay in use after it has — a terminal's
/// `kawoosh-edit` going with its terminal.
const PATIENCE: Duration = Duration::from_secs(15);

fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    #[cfg(windows)]
    if let Some(mode) = first.as_deref().and_then(std::ffi::OsStr::to_str) {
        use kawoosh::update::windows;
        let result = match mode {
            "--install" | "--stage" => {
                let (Some(app), Some(fresh), Some(version)) =
                    (args.next(), args.next(), args.next())
                else {
                    std::process::exit(2);
                };
                Some(windows::install(
                    &PathBuf::from(app),
                    &PathBuf::from(fresh),
                    &version.to_string_lossy(),
                    mode == "--stage",
                ))
            }
            "--register" | "--unregister" => {
                let Some(app) = args.next() else {
                    std::process::exit(2)
                };
                Some(
                    registry::configure(&PathBuf::from(app), mode == "--unregister")
                        .map(|()| false),
                )
            }
            "--running" | "--managed" => {
                let Some(app) = args.next() else {
                    std::process::exit(2)
                };
                let app = PathBuf::from(app);
                Some(if mode == "--managed" {
                    registry::managed(&app)
                } else {
                    windows::is_running(&app)
                })
            }
            _ => None,
        };
        match result {
            Some(Ok(false)) => std::process::exit(0),
            Some(Ok(true)) => std::process::exit(10),
            Some(Err(error)) => {
                eprintln!("{error}");
                if let Ok(exe) = std::env::current_exe() {
                    let _ =
                        std::fs::write(exe.with_file_name("install-error.txt"), error.to_string());
                }
                std::process::exit(1);
            }
            None => {}
        }
    }
    let (Some(app), Some(pid), Some(cwd)) = (first, args.next(), args.next()) else {
        eprintln!("kawoosh-update APP PID CWD  (run by kawoosh's :relaunch)");
        std::process::exit(2);
    };
    let app = PathBuf::from(app);
    let pid: u32 = pid.to_string_lossy().parse().unwrap_or(0);
    let exe = app.join(format!("kawoosh{}", std::env::consts::EXE_SUFFIX));
    let cwd = PathBuf::from(cwd);
    let start = || {
        let mut command = std::process::Command::new(&exe);
        if cwd.is_dir() {
            command.current_dir(&cwd);
        }
        kawoosh_systems::spawn::spawn(&mut command).map(|_| ())
    };
    if !gone_within(pid, QUIT) {
        // Never open a second editor while the original may still be saving.
        record_failure(&app, &format!("Kawoosh (process {pid}) did not quit"));
        std::process::exit(1);
    }
    let outcome = swap_and_start(&app, PATIENCE, start);
    // Publish the new handlers only once the replacement has started.
    // A failed launch rolls back to the previous editor and uninstaller.
    #[cfg(windows)]
    if outcome.is_ok()
        && let Err(error) = registry::after_swap(&app)
    {
        let _ = std::fs::write(app.join("install-error.txt"), error.to_string());
    }
    if let Err(why) = outcome {
        record_failure(&app, &why);
        // A failed rollback can leave the replacement at the live path.
        // Don't retry that same broken executable.
        if app.join(kawoosh::update::READY).is_file() {
            std::process::exit(1);
        }
        if let Err(error) = start() {
            record_failure(&app, &format!("{why} Could not reopen Kawoosh ({error})."));
            std::process::exit(1);
        }
    }
}

/// The previous editor reads FAILED on startup. If rollback itself
/// failed, that directory may be gone and there may be no editor to open.
fn record_failure(app: &std::path::Path, why: &str) {
    let marker = staged_of(app).join(FAILED);
    if std::fs::write(marker, why).is_err()
        || !app.is_dir()
        || app.join(kawoosh::update::READY).is_file()
    {
        let _ = std::fs::write(app.with_extension("update-error.txt"), why);
    }
    eprintln!("{why}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_instructions_survive_a_failed_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Kawoosh");
        let staged = staged_of(&app);
        std::fs::create_dir(&app).unwrap();
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join(kawoosh::update::READY), "0.0.2").unwrap();
        let error = swap_and_start(&app, Duration::ZERO, || {
            // Occupy the path the rollback needs.
            std::fs::write(&staged, "busy")?;
            Err(std::io::Error::other("launch refused"))
        })
        .unwrap_err();
        record_failure(&app, &error);
        let message = std::fs::read_to_string(app.with_extension("update-error.txt")).unwrap();
        assert!(message.contains("Kawoosh.old-"), "{message}");
    }
}
