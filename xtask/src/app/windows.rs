use super::{Bundle, copy_fonts, languages};
use crate::{
    VERSION, build, files,
    process::{run, spawn},
    root,
};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn bundle(build: &Bundle, dir: &Path, out_dir: &Path) -> Result<PathBuf> {
    let app = dir.join("Kawoosh");
    let fresh = tempfile::Builder::new()
        .prefix("kw-build-")
        .tempdir_in(dir)?;
    for (bin, name) in [
        ("kawoosh.exe", "kawoosh.exe"),
        ("kawoosh-edit.exe", "kawoosh-edit.exe"),
        ("kawoosh-update.exe", "kawoosh-update.exe"),
        ("kawoosh-cli.exe", "kawoosh.com"),
    ] {
        fs::copy(build.release.join(bin), fresh.path().join(name))?;
    }
    console_host(fresh.path())?;
    let lib = out_dir.join("kawoosh-editor-import.lib");
    ensure!(
        lib.is_file(),
        "missing {}, see warnings from kawoosh/build.rs",
        lib.display()
    );
    fs::copy(lib, fresh.path().join("kawoosh.lib"))?;
    let include = fresh.path().join("include");
    fs::create_dir(&include)?;
    fs::copy(
        root().join("kawoosh/include/kawoosh.h"),
        include.join("kawoosh.h"),
    )?;
    fs::copy(build::kui_header()?.0, include.join("kui.h"))?;
    if let Some(fonts) = &build.fonts {
        copy_fonts(fonts, &fresh.path().join("fonts"))?;
    }
    if app.join("Uninstall.exe").is_file() {
        fs::copy(
            app.join("Uninstall.exe"),
            fresh.path().join("Uninstall.exe"),
        )?;
    }
    // Use the same staging, rollback and ready marker as the installer.
    let updater = build.release.join("kawoosh-update.exe");
    let status = spawn(
        Command::new(updater)
            .arg("--install")
            .arg(&app)
            .arg(fresh.path())
            .arg(VERSION),
    )?
    .wait()?;
    match status.code() {
        Some(0) => (),
        Some(10) => eprintln!(
            "{} is running. Use :relaunch to install {VERSION}.",
            app.display()
        ),
        _ => anyhow::bail!(
            "kawoosh-update failed ({status}), see {}/install-error.txt",
            build.release.display()
        ),
    }
    // Running programs may have kept files open during an earlier swap.
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("Kawoosh.old-")
            && entry.file_type()?.is_dir()
            && entry.path().join("kawoosh.exe").is_file()
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    if build.install {
        register(&app, &build.release)?;
    }
    Ok(app)
}

fn register(app: &Path, release: &Path) -> Result<()> {
    // Explorer uses the final extension only, so leave out e.g. d.ts.
    let extensions = languages(&release.join("kawoosh.exe"))?
        .into_iter()
        .flat_map(|lang| lang.extensions)
        .filter(|e| {
            !e.is_empty()
                && e.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
        })
        .collect::<BTreeSet<_>>();
    let shortcut = PathBuf::from(env::var("APPDATA")?)
        .join("Microsoft/Windows/Start Menu/Programs/Kawoosh.lnk");
    run(Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../../../packaging/windows/register.ps1"),
        ])
        .env("KAWOOSH_EXE", app.join("kawoosh.exe"))
        .env("KAWOOSH_LNK", shortcut)
        .env("KAWOOSH_HOME", env::var("USERPROFILE")?)
        .env("KAWOOSH_DESC", format!("Kawoosh {VERSION}"))
        .env(
            "KAWOOSH_EXTS",
            extensions.into_iter().collect::<Vec<_>>().join(" "),
        ))
}

// Microsoft.Windows.Console.ConPTY (MIT). Both packaging and terminal CI
// use exactly these bytes, including on cache hits.
pub fn console_host(dest: &Path) -> Result<()> {
    const VERSION: &str = "1.24.261001001";
    const HASH: &str = "4d6aaddc1d2385c9f5897df28f33879f699f8f2783315d5204cf3d8c3616ac5f";
    let arch = match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => anyhow::bail!("no console host for {other}"),
    };
    let dir = build::target()?.join("conpty").join(VERSION);
    fs::create_dir_all(&dir)?;
    let package = dir.join("package.zip");
    if !package.try_exists()? {
        let id = "microsoft.windows.console.conpty";
        let pending = tempfile::NamedTempFile::new_in(&dir)?;
        files::download(
            &format!("https://api.nuget.org/v3-flatcontainer/{id}/{VERSION}/{id}.{VERSION}.nupkg"),
            pending.path(),
        )?;
        pending.persist(&package)?;
    }
    if files::sha256(&package)? != HASH {
        fs::remove_file(&package)?;
        anyhow::bail!("ConPTY {VERSION} SHA-256 mismatch, removed cached download");
    }
    let extracted = tempfile::tempdir_in(dir)?;
    let tar = PathBuf::from(env::var("SystemRoot")?).join("System32/tar.exe");
    run(Command::new(tar)
        .arg("-xf")
        .arg(package)
        .arg("-C")
        .arg(extracted.path()))?;
    for (src, file) in [
        (format!("runtimes/win-{arch}/native"), "conpty.dll"),
        (format!("build/native/runtimes/{arch}"), "OpenConsole.exe"),
    ] {
        fs::copy(extracted.path().join(src).join(file), dest.join(file))?;
    }
    Ok(())
}
