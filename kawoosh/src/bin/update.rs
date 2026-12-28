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

use kawoosh::update::{FAILED, QUIT, gone_within, staged_of, swap};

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
    let outcome = if gone_within(pid, QUIT) {
        swap(&app, PATIENCE)
    } else {
        Err(format!("Kawoosh (process {pid}) did not quit"))
    };
    // Publish the new handlers only once the matching uninstaller is
    // active. A registry error must not prevent the editor restarting.
    #[cfg(windows)]
    if outcome.is_ok()
        && let Err(error) = registry::after_swap(&app)
    {
        let _ = std::fs::write(app.join("install-error.txt"), error.to_string());
    }
    if let Err(why) = outcome {
        let _ = std::fs::write(staged_of(&app).join(FAILED), why);
    }
    let exe = app.join(format!("kawoosh{}", std::env::consts::EXE_SUFFIX));
    let _ = kawoosh_systems::spawn::spawn(std::process::Command::new(exe).current_dir(cwd));
}
