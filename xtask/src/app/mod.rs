mod linux;
mod macos;
mod windows;

#[cfg(windows)]
pub use windows::install;
pub use windows::{console_host, installer};

use crate::{build, process::read, root};
use anyhow::{Result, ensure};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
pub struct Options {
    /// Bundle parent on Windows/macOS, installation prefix on Linux.
    pub output: Option<PathBuf>,
    /// Omit the bundled fonts.
    #[arg(long)]
    pub no_fonts: bool,
    /// Require the existing Cargo.lock for the application build.
    #[arg(long)]
    pub locked: bool,
    /// Install in the usual location and refresh desktop integration.
    #[arg(long)]
    pub install: bool,
}

impl Options {
    pub fn build(&self) -> Result<PathBuf> {
        let fonts = (!self.no_fonts).then(|| root().join("assets/fonts"));
        if let Some(dir) = &fonts {
            check_fonts(dir)?;
        }
        let mut args = vec!["--release", "--bin", "kawoosh", "--bin", "kawoosh-edit"];
        if self.locked {
            args.push("--locked");
        }
        if cfg!(windows) {
            args.extend(["--bin", "kawoosh-cli", "--bin", "kawoosh-update"]);
        }
        let built = build::build(&args, cfg!(windows))?;
        let release = built.release_dir()?;
        let output = if let Some(dir) = &self.output {
            std::path::absolute(dir)?
        } else if self.install {
            match env::consts::OS {
                "windows" => PathBuf::from(env::var("LOCALAPPDATA")?).join("Programs"),
                "macos" => "/Applications".into(),
                _ => PathBuf::from(env::var("HOME")?).join(".local"),
            }
        } else if cfg!(target_os = "linux") {
            release.join("Kawoosh")
        } else {
            release.clone()
        };

        fs::create_dir_all(&output)?;
        let bundle = Bundle {
            release,
            fonts,
            install: self.install,
        };
        match env::consts::OS {
            "windows" => windows::bundle(&bundle, &output, &built.out_dir),
            "macos" => macos::bundle(&bundle, &output),
            "linux" => linux::bundle(&bundle, &output),
            os => anyhow::bail!("no app bundle for {os}"),
        }
    }
}

struct Bundle {
    release: PathBuf,
    fonts: Option<PathBuf>,
    install: bool,
}

#[derive(serde::Deserialize)]
struct Language {
    name: String,
    extensions: Vec<String>,
}

fn languages(binary: &Path) -> Result<Vec<Language>> {
    Ok(serde_json::from_str(&read(
        Command::new(binary).arg("--languages"),
    )?)?)
}

fn check_fonts(dir: &Path) -> Result<()> {
    let mut count = 0;
    for file in walkdir::WalkDir::new(dir) {
        let file = file?;
        if matches!(
            file.path().extension().and_then(|e| e.to_str()),
            Some("ttf" | "otf")
        ) {
            let mut head = [0; 23];
            fs::File::open(file.path())?.read_exact(&mut head)?;
            ensure!(
                !head.starts_with(b"version https://git-lfs"),
                "fonts are Git LFS pointers, run git lfs pull or pass --no-fonts"
            );
            count += 1;
        }
    }
    ensure!(count > 0, "no fonts found under {}", dir.display());
    Ok(())
}

fn copy_fonts(src: &Path, dest: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(src) {
        let entry = entry?;
        let path = dest.join(entry.path().strip_prefix(src)?);
        if entry.file_type().is_dir() {
            fs::create_dir_all(path)?;
        } else {
            fs::copy(entry.path(), path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_lfs_pointers_before_packaging() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("font.ttf"),
            "version https://git-lfs.github.com/spec/v1",
        )
        .unwrap();
        assert!(check_fonts(tmp.path()).is_err());
    }
}
