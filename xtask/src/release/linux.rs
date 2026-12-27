use crate::{
    VERSION,
    process::{cargo, read, run},
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

pub fn package(app: &Path, archive: &Path) -> Result<()> {
    let bin = app.join("bin/kawoosh");
    let needed = read(Command::new("patchelf").arg("--print-needed").arg(&bin))?;
    let hunspell = needed
        .lines()
        .find(|line| line.starts_with("libhunspell-"))
        .context("missing Hunspell dependency")?;
    let dir = read(Command::new("pkg-config").args(["--variable=libdir", "hunspell"]))?;
    let lib = app.join("share/kawoosh/lib");
    fs::create_dir_all(&lib)?;
    run(Command::new("install")
        .arg("-m644")
        .arg(Path::new(dir.trim()).join(hunspell))
        .arg(lib.join(hunspell)))?;
    run(Command::new("patchelf")
        .args(["--add-rpath", "$ORIGIN/../share/kawoosh/lib"])
        .arg(&bin))?;
    fs::copy(
        "/usr/share/doc/libhunspell-1.7-0/copyright",
        lib.join("hunspell-copyright"),
    )?;
    let version =
        read(Command::new("dpkg-query").args(["-W", "-f=${source:Version}", "libhunspell-1.7-0"]))?;
    fs::write(
        lib.join("hunspell-source.txt"),
        format!(
            "Hunspell is distributed under the Mozilla Public License 1.1.\nCorresponding Ubuntu source: https://launchpad.net/ubuntu/+source/hunspell/{}\n",
            version.trim()
        ),
    )?;
    fs::write(app.join(".kawoosh-release"), format!("{VERSION}\n"))?;
    // The desktop entry contains absolute build paths.
    let parent = app.parent().context("missing app parent")?;
    run(Command::new("tar")
        .current_dir(parent)
        .args(["--exclude=Kawoosh/share/applications", "-czf"])
        .arg(archive)
        .arg("Kawoosh"))?;
    let smoke = tempfile::tempdir_in(parent)?;
    run(Command::new("tar")
        .current_dir(smoke.path())
        .arg("-xzf")
        .arg(archive))?;
    let installed = smoke.path().join("Kawoosh");
    let exe = installed.join("bin/kawoosh");
    let linked = read(Command::new("ldd").arg(&exe))?;
    let path = linked
        .lines()
        .find_map(|line| {
            let (name, path) = line.trim().split_once(" => ")?;
            (name == hunspell)
                .then(|| path.rsplit_once(" (").map(|p| p.0))
                .flatten()
        })
        .context("Hunspell not linked")?;
    ensure!(
        fs::canonicalize(path)?
            == installed
                .join("share/kawoosh/lib")
                .join(hunspell)
                .canonicalize()?,
        "not using bundled Hunspell"
    );
    ensure!(
        read(Command::new(exe).arg("--version"))?.trim() == format!("kawoosh {VERSION}"),
        "wrong installed version"
    );
    run(cargo().args(["test", "--locked", "-p", "kawoosh", "--lib", "update::"]))
}
