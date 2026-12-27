use crate::{
    VERSION, app, files,
    process::{cargo, host, read, run},
    root,
};
use anyhow::{Result, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

mod coordinator;
mod linux;
mod macos;
#[cfg(windows)]
mod windows;

#[derive(clap::Subcommand)]
pub enum Task {
    /// Dispatch one independent signed Mac build.
    Start,
    /// Wait for the signed Mac build, retrying only missed runner allocations.
    Join { run_id: std::num::NonZeroU64 },
    /// Build the native release in RUNNER_TEMP.
    Build,
    /// Sign and notarize the staged macOS bundle.
    Sign,
    /// Exercise install, running update and explicit staging on a clean Windows runner.
    SmokeWindows,
    /// Check all four downloads and write SHA256SUMS.
    Verify,
    /// Create or update a tagged GitHub draft.
    Draft,
}

const MAC: &str = "macos-arm64.dmg";
const WINDOWS: &str = "windows-x64-setup.exe";
const LINUX_X64: &str = "linux-x64.tar.gz";
const LINUX_ARM64: &str = "linux-arm64.tar.gz";
const SUFFIXES: [&str; 4] = [MAC, WINDOWS, LINUX_X64, LINUX_ARM64];

fn package(suffix: &str) -> String {
    format!("Kawoosh-{VERSION}-{suffix}")
}

fn runner() -> Result<PathBuf> {
    let dir = PathBuf::from(env::var("RUNNER_TEMP")?);
    ensure!(
        dir.is_absolute() && dir.is_dir(),
        "RUNNER_TEMP must name an existing absolute directory"
    );
    Ok(dir)
}

fn tag() -> Result<String> {
    let name = env::var("GITHUB_REF_NAME")?;
    ensure!(
        name == format!("v{VERSION}"),
        "Tag {name} must match Cargo.toml version v{VERSION}"
    );
    Ok(name)
}

impl Task {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Start => coordinator::start(),
            Self::Join { run_id } => coordinator::join(run_id.get()),
            Self::Build => build(),
            Self::Sign => {
                ensure!(cfg!(target_os = "macos"), "sign requires macOS");
                let tmp = runner()?;
                macos::sign(&tmp, &tmp.join("release").join(package(MAC)))
            }
            Self::SmokeWindows => {
                #[cfg(windows)]
                {
                    windows::smoke(&runner()?.join("release").join(package(WINDOWS)))
                }
                #[cfg(not(windows))]
                anyhow::bail!("requires Windows")
            }
            Self::Verify => verify(&root().join("dist")),
            Self::Draft => draft(&root().join("dist")),
        }
    }
}

fn build() -> Result<()> {
    if env::var("GITHUB_REF_TYPE").as_deref() == Ok("tag") {
        tag()?;
    }
    let dir = runner()?;
    let out = dir.join("release");
    fs::create_dir_all(&out)?;
    run(cargo().args(["fetch", "--locked", "--target", &host()?]))?;
    let output = dir.join(if cfg!(target_os = "linux") {
        "Kawoosh"
    } else {
        "kawoosh-app"
    });
    let bundle = app::Options {
        output: Some(output),
        locked: true,
        install: false,
        no_fonts: false,
    }
    .build()?;
    match env::consts::OS {
        "macos" => Ok(()), // Signing secrets are scoped to a separate workflow step.
        "windows" => run(Command::new("makensis")
            .arg(format!("/DVERSION={VERSION}"))
            .arg(format!("/DBUNDLE={}", bundle.display()))
            .arg(format!("/DOUT={}", out.join(package(WINDOWS)).display()))
            .arg(root().join("packaging/windows/kawoosh.nsi"))),
        "linux" => {
            let suffix = match env::consts::ARCH {
                "x86_64" => LINUX_X64,
                "aarch64" => LINUX_ARM64,
                arch => anyhow::bail!("unsupported architecture {arch}"),
            };
            linux::package(&bundle, &out.join(package(suffix)))
        }
        other => anyhow::bail!("unsupported OS {other}"),
    }
}

fn verify(dir: &Path) -> Result<()> {
    prepare_checksums(dir)?;
    run(Command::new("sha256sum")
        .current_dir(dir)
        .args(["-c", "SHA256SUMS"]))
}

fn prepare_checksums(dir: &Path) -> Result<()> {
    let names = SUFFIXES.map(package);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        ensure!(
            entry.file_type()?.is_file()
                && (name == "SHA256SUMS" || names.iter().any(|n| name == n.as_str())),
            "unexpected release file {name:?}"
        );
    }
    files::checksums(dir, &names)
}

#[test]
fn checksums_require_the_four_matching_artifacts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for name in SUFFIXES.map(package) {
        assert!(prepare_checksums(dir).is_err());
        fs::write(dir.join(name), "abc").unwrap();
    }
    prepare_checksums(dir).unwrap();
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    assert_eq!(sums.lines().count(), 4);
    for name in SUFFIXES.map(package) {
        assert!(sums.contains(&format!(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  {name}\n"
        )));
    }
    fs::write(dir.join("Kawoosh-other-linux-x64.tar.gz"), "").unwrap();
    assert!(prepare_checksums(dir).is_err());
}

fn draft(dir: &Path) -> Result<()> {
    ensure!(
        env::var("GITHUB_REF_TYPE")? == "tag",
        "a release requires a tag"
    );
    let tag = tag()?;
    let exists = read(Command::new("gh").args(["release", "view", &tag])).is_ok();
    let mut gh = Command::new("gh");
    gh.current_dir(dir)
        .args(["release", if exists { "upload" } else { "create" }, &tag])
        .args(SUFFIXES.map(package))
        .arg("SHA256SUMS");
    if exists {
        gh.arg("--clobber");
    } else {
        gh.args([
            "--draft",
            "--verify-tag",
            "--title",
            &format!("Kawoosh {VERSION}"),
            "--notes",
            "See the README for macOS, Windows and Linux installation instructions.",
        ]);
        if VERSION.split('+').next().unwrap().contains('-') {
            gh.arg("--prerelease");
        }
    }
    run(&mut gh)
}
