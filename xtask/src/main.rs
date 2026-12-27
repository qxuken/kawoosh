mod app;
mod build;
mod catalog;
mod checks;
mod files;
mod generate;
mod lua_types;
mod pack;
mod probe;
mod process;
mod release;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Parser;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

/// Build, test and package Kawoosh.
#[derive(Parser)]
#[command(bin_name = "cargo xtask")]
enum Task {
    /// Check catalogs, formatting, clippy and the full test suite.
    Verify {
        /// Format the tree instead of failing on it.
        #[arg(long)]
        fix: bool,
    },
    /// Check formatting and both pinned catalogs.
    Lint,
    /// Check all targets and run the editor CI suite for this host.
    Ci,
    /// Check the workspace lockfile with cargo-audit.
    Audit,
    /// Verify a pinned catalog or a candidate manifest.
    VerifyCatalog {
        kind: catalog::Kind,
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Replace a catalog snapshot from an explicit release.
    UpdateCatalog {
        kind: catalog::Kind,
        #[arg(long)]
        release: String,
        #[arg(long)]
        url: Option<String>,
    },
    /// Check generated Lua annotations and sample diagnostics with LuaLS.
    LuaTypes {
        /// Keep the generated workspace.
        #[arg(long)]
        keep: bool,
    },
    /// Build the native app bundle for this host.
    App(app::Options),
    /// Package the native extension SDK for one or more platforms.
    Pack {
        /// Comma-separated platform names (default all).
        #[arg(long, value_delimiter = ',')]
        platforms: Vec<pack::Platform>,
    },
    /// Generate a deterministic performance fixture.
    #[command(subcommand)]
    Gen(generate::Fixture),
    /// Time the fonts pane in a window.
    ProbeFonts {
        #[arg(default_value = "fonts-probe.csv")]
        out: PathBuf,
        #[arg(long)]
        no_build: bool,
    },
    /// Time scrolling in a window, once per font family.
    ProbeScroll(probe::Scroll),
    /// CI release tasks for native packages and GitHub Actions.
    #[command(subcommand)]
    Release(release::Task),
}

fn main() -> Result<()> {
    match Task::parse() {
        Task::Verify { fix } => checks::verify(fix),
        Task::Lint => checks::lint(false),
        Task::Ci => checks::ci(),
        Task::Audit => process::run(process::cargo().args(["audit", "--deny", "warnings"])),
        Task::VerifyCatalog { kind, path } => kind.verify(path.as_deref()),
        Task::UpdateCatalog { kind, release, url } => kind.update(&release, url),
        Task::LuaTypes { keep } => lua_types::check(keep),
        Task::App(options) => {
            println!("{}", options.build()?.display());
            Ok(())
        }
        Task::Pack { platforms } => pack::pack(&platforms),
        Task::Gen(fixture) => fixture.write(),
        Task::ProbeFonts { out, no_build } => probe::fonts(&out, no_build),
        Task::ProbeScroll(options) => options.run(),
        Task::Release(task) => task.run(),
    }
}

#[test]
fn cli_is_consistent() {
    use clap::CommandFactory;
    Task::command().debug_assert();
}
