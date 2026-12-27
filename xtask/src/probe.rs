use crate::{build, process::run, root};
use anyhow::{Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn binary(no_build: bool) -> Result<PathBuf> {
    if !no_build {
        return build::build(&["--release", "--bin", "kawoosh"], false)?.executable();
    }
    let mut target = build::target()?;
    if let Some(triple) = std::env::var_os("CARGO_BUILD_TARGET") {
        target.push(triple);
    }
    Ok(target
        .join("release")
        .join(format!("kawoosh{}", std::env::consts::EXE_SUFFIX)))
}

fn probe(binary: &Path, key: &str, out: &Path, file: Option<&Path>, settings: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let init = tmp.path().join("init.lua");
    let config = tmp.path().join("settings.lua");
    fs::write(&init, "")?;
    fs::write(&config, settings)?;
    run(Command::new(binary)
        .current_dir(root())
        .env("KAWOOSH_INIT", init)
        .env("KAWOOSH_SETTINGS", config)
        .env("KAWOOSH_STATE", tmp.path().join("state.db"))
        .env(key, std::path::absolute(out)?)
        .arg(file.unwrap_or(tmp.path())))
}

pub fn fonts(out: &Path, no_build: bool) -> Result<()> {
    probe(
        &binary(no_build)?,
        "KAWOOSH_PROBE_FONTS",
        out,
        None,
        "return {}",
    )
}

#[derive(clap::Args)]
pub struct Scroll {
    /// Defaults to all workspace Rust sources joined together.
    file: Option<PathBuf>,
    /// Comma-separated families. An empty name selects the bundled font.
    #[arg(
        long,
        value_delimiter = ',',
        default_value = ",Victor Mono,JetBrains Mono"
    )]
    families: Vec<String>,
    #[arg(long, default_value_t = 13)]
    size: u32,
    #[arg(long, default_value = "scroll-probe")]
    out_dir: PathBuf,
    #[arg(long)]
    no_build: bool,
}

impl Scroll {
    pub fn run(self) -> Result<()> {
        let exe = binary(self.no_build)?;
        fs::create_dir_all(&self.out_dir)?;
        let tmp = tempfile::tempdir()?;
        let file = if let Some(file) = self.file {
            std::path::absolute(file)?
        } else {
            let path = tmp.path().join("big.rs");
            let mut output = fs::File::create(&path)?;
            for entry in walkdir::WalkDir::new(root())
                .sort_by_file_name()
                .into_iter()
                .filter_entry(|f| f.file_name() != "target" && f.file_name() != ".git")
            {
                let entry = entry?;
                if entry.path().extension().is_some_and(|ext| ext == "rs")
                    && entry
                        .path()
                        .strip_prefix(root())?
                        .iter()
                        .any(|s| s == "src")
                {
                    output.write_all(&fs::read(entry.path())?)?;
                    writeln!(output)?;
                }
            }
            path
        };
        for family in self.families {
            ensure!(
                !family.contains(['/', '\\', ':']) && !family.chars().any(char::is_control),
                "invalid font family"
            );
            let name = if family.is_empty() {
                "bundled".into()
            } else {
                family.to_lowercase().replace(' ', "-")
            };
            let settings = format!(
                "return {{ font = {{ family = {}, size = {} }} }}",
                serde_json::to_string(&family)?,
                self.size
            );
            probe(
                &exe,
                "KAWOOSH_PROBE_SCROLL",
                &self.out_dir.join(format!("{name}.csv")),
                Some(&file),
                &settings,
            )?;
        }
        Ok(())
    }
}
