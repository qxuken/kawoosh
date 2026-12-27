//! Ask Cargo for the actual target directory and build script outputs.
use crate::process::{cargo, host, read};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::PathBuf;

pub fn target() -> Result<PathBuf> {
    let metadata: Value = serde_json::from_str(&read(cargo().args([
        "metadata",
        "--format-version=1",
        "--no-deps",
    ]))?)?;
    Ok(metadata["target_directory"]
        .as_str()
        .context("missing target_directory")?
        .into())
}

pub struct Artifacts {
    pub out_dir: PathBuf,
    executable: Option<PathBuf>,
}

impl Artifacts {
    pub fn executable(self) -> Result<PathBuf> {
        self.executable
            .context("Cargo reported no kawoosh executable")
    }

    pub fn release_dir(&self) -> Result<PathBuf> {
        self.executable
            .as_deref()
            .and_then(|path| path.parent())
            .map(PathBuf::from)
            .context("missing executable directory")
    }
}

pub fn build(args: &[&str], import_lib: bool) -> Result<Artifacts> {
    let mut cmd = cargo();
    cmd.args([
        "build",
        "-p",
        "kawoosh",
        "--message-format=json-render-diagnostics",
    ])
    .args(args);
    if import_lib {
        cmd.env("KAWOOSH_PACKAGE_IMPORT_LIB", "1");
    }
    let output = read(&mut cmd)?;
    let id = read(cargo().args(["pkgid", "-p", "kawoosh"]))?;
    artifacts(&output, id.trim())
}

fn artifacts(output: &str, id: &str) -> Result<Artifacts> {
    let mut out_dir = None;
    let mut executable = None;
    for line in output.lines() {
        let message: Value = serde_json::from_str(line)?;
        if message["package_id"] != id {
            continue;
        }
        match message["reason"].as_str() {
            Some("build-script-executed") => {
                out_dir = message["out_dir"].as_str().map(PathBuf::from)
            }
            Some("compiler-artifact")
                if message["target"]["name"] == "kawoosh" && message["executable"].is_string() =>
            {
                executable = message["executable"].as_str().map(PathBuf::from);
            }
            _ => (),
        }
    }
    Ok(Artifacts {
        out_dir: out_dir.context("Cargo reported no Kawoosh build script")?,
        executable,
    })
}

pub fn kui_header() -> Result<(PathBuf, String)> {
    let metadata: Value = serde_json::from_str(&read(cargo().args([
        "metadata",
        "--format-version=1",
        "--offline",
        "--filter-platform",
        &host()?,
    ]))?)?;
    let pkg = metadata["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == "kui-ffi"))
        .context("missing kui-ffi in Cargo metadata")?;
    let mut path = PathBuf::from(
        pkg["manifest_path"]
            .as_str()
            .context("missing kui-ffi manifest")?,
    );
    path.set_file_name("include/kui.h");
    Ok((
        path,
        pkg["version"]
            .as_str()
            .context("missing kui-ffi version")?
            .to_owned(),
    ))
}

#[test]
fn use_the_binary_cargo_produced_even_for_a_custom_target() {
    let messages = r#"{"reason":"build-script-executed","package_id":"app","out_dir":"out"}
{"reason":"compiler-artifact","package_id":"app","target":{"name":"kawoosh"},"executable":"target/custom/release/kawoosh"}
{"reason":"compiler-artifact","package_id":"app","target":{"name":"kawoosh-edit"},"executable":"other"}
{"reason":"compiler-artifact","package_id":"app","target":{"name":"kawoosh"},"executable":null}"#;
    let built = artifacts(messages, "app").unwrap();
    assert_eq!(
        built.release_dir().unwrap(),
        PathBuf::from("target/custom/release")
    );
    assert_eq!(
        built.executable().unwrap(),
        PathBuf::from("target/custom/release/kawoosh")
    );
}
