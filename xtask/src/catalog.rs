//! Validate release data without executing any of the recipes.
#[path = "../../systems/src/grammars/manifest.rs"]
mod grammars;
#[path = "../../editor/src/tool_catalog/manifest.rs"]
mod tools;

use crate::{files, root};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    Tools,
    Grammars,
}

#[derive(Serialize, Deserialize)]
struct Source {
    repository: String,
    release: String,
    url: String,
    sha256: String,
}

impl Kind {
    fn dir(self) -> PathBuf {
        root()
            .join("kawoosh")
            .join(self.to_possible_value().unwrap().get_name())
    }

    pub fn verify(self, candidate: Option<&Path>) -> Result<()> {
        let dir = self.dir();
        let file = dir.join("manifest.json");
        let path = candidate.unwrap_or(&file);
        let bytes = fs::read(path).with_context(|| path.display().to_string())?;
        let source = if candidate.is_none() {
            let pin: Source = serde_json::from_slice(&fs::read(dir.join("source.json"))?)?;
            ensure!(
                files::sha256(path)? == pin.sha256,
                "{} differs from the recorded digest",
                path.display()
            );
            Some(pin)
        } else {
            None
        };
        self.validate(&bytes, source.as_ref().map(|pin| pin.release.as_str()))
            .with_context(|| path.display().to_string())?;
        println!("verified {}", path.display());
        Ok(())
    }

    pub fn update(self, release: &str, url: Option<String>) -> Result<()> {
        ensure!(
            !release.trim().is_empty(),
            "name the release with --release rN"
        );
        let dir = self.dir();
        let repository = format!(
            "qxuken/kawoosh-{}",
            self.to_possible_value().unwrap().get_name()
        );
        let url = url.unwrap_or_else(|| {
            format!("https://github.com/{repository}/releases/download/{release}/manifest.json")
        });
        let pending = tempfile::NamedTempFile::new_in(&dir)?;
        files::download(&url, pending.path())?;
        let bytes = fs::read(pending.path())?;
        self.validate(&bytes, Some(release))?;
        let source = Source {
            repository,
            release: release.to_owned(),
            url,
            sha256: files::sha256(pending.path())?,
        };
        let mut json = serde_json::to_vec_pretty(&source)?;
        json.push(b'\n');
        let manifest = dir.join("manifest.json");
        let old = fs::read(&manifest)?;
        files::write(&manifest, &bytes)?;
        if let Err(error) = files::write(&dir.join("source.json"), &json) {
            files::write(&manifest, &old)?;
            return Err(error);
        }
        println!(
            "updated {} to {release}, review the diff and run cargo xtask verify",
            dir.display()
        );
        Ok(())
    }

    fn validate(self, bytes: &[u8], release: Option<&str>) -> Result<()> {
        match self {
            Self::Tools => {
                let tools =
                    tools::parse(std::str::from_utf8(bytes)?).map_err(anyhow::Error::msg)?;
                ensure!(!tools.release.trim().is_empty(), "missing tools release");
                ensure!(
                    release.is_none_or(|r| r == tools.release),
                    "manifest and requested release disagree"
                );
                for row in tools.servers.iter().chain(&tools.formatters) {
                    ensure!(
                        row["cmd"]
                            .as_str()
                            .is_some_and(|cmd| !cmd.trim().is_empty()),
                        "blank recipe command"
                    );
                }
            }
            Self::Grammars => {
                let data = grammars::Manifest::parse(std::str::from_utf8(bytes)?)
                    .map_err(anyhow::Error::msg)?;
                ensure!(
                    data.format == grammars::FORMAT,
                    "unsupported grammar format"
                );
                ensure!(
                    !data.targets.is_empty() && !data.grammars.is_empty(),
                    "empty grammar catalog"
                );
                for (name, row) in data.grammars {
                    ensure!(
                        !row.symbol.trim().is_empty()
                            && !row.archive.is_empty()
                            && row.size > 0
                            && row.blake3.len() == 64
                            && row.blake3.bytes().all(|b| b.is_ascii_hexdigit()),
                        "invalid grammar archive: {name}"
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_snapshots_are_pinned() {
        Kind::Tools.verify(None).unwrap();
        Kind::Grammars.verify(None).unwrap();
    }
    #[test]
    fn reject_bad_candidates_before_replacement() {
        let mut tools: serde_json::Value =
            serde_json::from_slice(&fs::read(Kind::Tools.dir().join("manifest.json")).unwrap())
                .unwrap();
        let valid = |data: &serde_json::Value| {
            Kind::Tools
                .validate(data.to_string().as_bytes(), None)
                .is_ok()
        };
        assert!(valid(&tools));
        let mut padded = tools.to_string();
        padded.push_str(&" ".repeat(2 * 1024 * 1024));
        assert!(Kind::Tools.validate(padded.as_bytes(), None).is_err());
        let mut nullable = tools.clone();
        nullable["formatters"][0]["config"] = serde_json::json!({"nested":[null]});
        assert!(!valid(&nullable));
        assert!(
            Kind::Tools
                .validate(tools.to_string().as_bytes(), Some("different"))
                .is_err()
        );
        tools["servers"][0]["args"] = serde_json::json!([1]);
        assert!(!valid(&tools));
        tools["servers"][0]["args"] = serde_json::json!([]);
        tools["servers"][0] = tools["servers"][1].clone();
        assert!(!valid(&tools));
    }

    #[test]
    fn require_a_loadable_grammar_and_archive() {
        let mut data = serde_json::json!({"format":1,"targets":["x"],"grammars":{"a":{
            "symbol":"tree_sitter_a","archive":"a.sqlar","size":1,"blake3":"0".repeat(64)
        }}});
        let valid = |value: &serde_json::Value| {
            Kind::Grammars
                .validate(value.to_string().as_bytes(), None)
                .is_ok()
        };
        assert!(valid(&data));
        data["grammars"]["a"]["extensions"] = serde_json::json!([5]);
        assert!(!valid(&data));
        data["grammars"]["a"]["extensions"] = serde_json::json!(["a"]);
        data["grammars"]["a"]
            .as_object_mut()
            .unwrap()
            .remove("symbol");
        assert!(!valid(&data));
        data["grammars"]["a"]["symbol"] = "tree_sitter_a".into();
        data["grammars"]["a"]["blake3"] = "bad".into();
        assert!(!valid(&data));
    }
}
