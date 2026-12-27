//! The release schema shared by the grammar installer and xtask.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The manifest's shape this build reads.
pub const FORMAT: u32 = 1;

/// A grammar as a manifest lists it, and as an install keeps it
/// (`grammar.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// The manifest's key; in `grammar.json`, said.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub filenames: Vec<String>,
    #[serde(default)]
    pub shebangs: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// The line comment token and the block pair, as the repository's
    /// `grammar.toml` says them (docs/design/comments.md Decision 3);
    /// absent for a language that has none, or a manifest before `r7`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_block: Option<Vec<String>>,
    /// How its files indent, in `.editorconfig`'s words: `"tab"` or
    /// `"space"`, and the width; absent where the editor's own way
    /// does, or a manifest before `r9`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indent_style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indent_size: Option<u32>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub rev: String,
    /// The directory of the repository `src/parser.c` is in.
    #[serde(default = "dot")]
    pub path: String,
    /// A directory on this machine the source is read from as it lies,
    /// in the repository's place: no git, and what is not committed
    /// too. Absolute.
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub license: String,
    pub symbol: String,
    #[serde(default)]
    pub abi: u32,
    /// The release's archive, its bytes and their hash; a grammar built
    /// here has none.
    #[serde(default)]
    pub archive: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub blake3: String,
    /// Built on this machine (`build`) rather than fetched built.
    #[serde(default)]
    pub built: bool,
    /// The base that lists it — in an install's `grammar.json`, the one
    /// it was fetched from. Empty in the build's own copy of the list
    /// and for a grammar built here.
    #[serde(default)]
    pub base: String,
}

fn dot() -> String {
    ".".into()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub grammars: BTreeMap<String, Row>,
}

impl Manifest {
    /// A manifest of a shape this build reads, each row named by its
    /// key. A later shape is the error: an older kawoosh says so
    /// rather than misread it.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut m: Manifest = serde_json::from_str(text).map_err(|e| format!("manifest: {e}"))?;
        if m.format > FORMAT {
            return Err(format!(
                "manifest format {}, this kawoosh reads {FORMAT}: a newer kawoosh is needed",
                m.format
            ));
        }
        for (name, row) in &mut m.grammars {
            row.name = name.clone();
        }
        Ok(m)
    }
}
