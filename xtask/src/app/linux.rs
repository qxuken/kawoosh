use super::{Bundle, copy_fonts};
use crate::{
    files,
    process::{read, run},
    root,
};
use anyhow::Result;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn bundle(build: &Bundle, prefix: &Path) -> Result<PathBuf> {
    let bin = prefix.join("bin");
    let share = prefix.join("share");
    let apps = share.join("applications");
    let icons = share.join("icons/hicolor");
    fs::create_dir_all(&bin)?;
    for name in ["kawoosh", "kawoosh-edit"] {
        // A running Linux executable can only be replaced by rename.
        let staged = tempfile::NamedTempFile::new_in(&bin)?;
        fs::copy(build.release.join(name), staged.path())?;
        staged.persist(bin.join(name))?;
    }
    for (src, dest) in [
        ("kawoosh-icon.svg", "scalable/apps/kawoosh.svg"),
        ("kawoosh-128.png", "128x128/apps/kawoosh.png"),
    ] {
        files::write(
            &icons.join(dest),
            &fs::read(root().join("assets/icons").join(src))?,
        )?;
    }
    let data = share.join("kawoosh");
    fs::create_dir_all(&data)?;
    let shipped = data.join("fonts");
    if let Some(fonts) = &build.fonts {
        let stage = tempfile::tempdir_in(&data)?;
        let fresh = stage.path().join("fonts");
        copy_fonts(fonts, &fresh)?;
        files::replace_dir(&fresh, &shipped)?;
    } else if shipped.try_exists()? {
        fs::remove_dir_all(shipped)?;
    }
    let entry = apps.join("kawoosh.desktop");
    let desktop = read(Command::new(bin.join("kawoosh")).arg("--desktop-entry"))?;
    files::write(&entry, desktop.as_bytes())?;
    if let Ok(validate) = which::which("desktop-file-validate") {
        run(Command::new(validate).arg(entry))?;
    }
    if build.install {
        if let Ok(update) = which::which("update-desktop-database") {
            run(Command::new(update).arg(apps))?;
        }
        if let Ok(update) = which::which("gtk-update-icon-cache") {
            run(Command::new(update).args(["-f", "-t", "-q"]).arg(icons))?;
        }
        if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|dir| dir == bin) {
            eprintln!("Add {} to PATH to run kawoosh from a shell", bin.display());
        }
    }
    Ok(prefix.into())
}
