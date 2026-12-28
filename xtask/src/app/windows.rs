use super::{Bundle, copy_fonts};
use crate::{
    VERSION, build, files,
    process::{run, spawn},
    root,
};
use anyhow::{Result, ensure};
use std::{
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
    if build.install {
        // Use Setup so every new registration has a matching uninstaller,
        // including upgrades from releases that had no Explorer verbs.
        let temp = tempfile::tempdir()?;
        let setup = temp.path().join("Kawoosh-setup.exe");
        installer(fresh.path(), &setup, true)?;
        #[cfg(windows)]
        install(&setup, &app, false)?;
        if app.with_extension("new").join("ready").is_file() {
            eprintln!(
                "{} is running. Use :relaunch to install {VERSION}.",
                app.display()
            );
        }
    } else {
        portable(&app, &build.release, fresh.path())?;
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
    Ok(app)
}

fn portable(app: &Path, release: &Path, fresh: &Path) -> Result<()> {
    if app.join("Uninstall.exe").is_file() {
        fs::copy(app.join("Uninstall.exe"), fresh.join("Uninstall.exe"))?;
    }
    // Use the same staging, rollback and ready marker as the installer.
    let updater = release.join("kawoosh-update.exe");
    let status = spawn(
        Command::new(updater)
            .arg("--install")
            .arg(app)
            .arg(fresh)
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
            release.display()
        ),
    }
    Ok(())
}

pub fn installer(bundle: &Path, output: &Path, local: bool) -> Result<()> {
    let mut cmd = Command::new("makensis");
    if local {
        cmd.arg("/DLOCAL_BUILD");
    }
    run(cmd
        .arg(format!("/DVERSION={VERSION}"))
        .arg(format!("/DBUNDLE={}", bundle.display()))
        .arg(format!("/DOUT={}", output.display()))
        .arg(root().join("packaging/windows/kawoosh.nsi")))
}

#[cfg(windows)]
pub fn install(setup: &Path, app: &Path, stage: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(setup);
    cmd.arg("/S");
    if stage {
        cmd.arg("/STAGE");
    }
    // NSIS requires /D last and unquoted, even for paths with spaces.
    run(cmd.raw_arg(format!("/D={}", app.display())))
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
