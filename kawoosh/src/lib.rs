//! kawoosh: a multiplexed terminal that is also an editor, on kui.
//!
//! The library half exists so tests can drive the same `App` headless
//! through a kui `Core` (docs/design/kui.md, Decision 8). `main.rs` is the
//! window.

/// A terminal's `$EDITOR`: the small binary of that name
/// (`src/bin/edit.rs`, `app::shipped_editor`), or this one linked
/// under that name (`app::editor_link`), which then answers as
/// `kawoosh edit --wait`.
pub const EDITOR_SHIM: &str = "kawoosh-edit";

pub mod app;
pub mod breadcrumbs;
pub mod canvas;
pub mod chrome;
pub mod cli;
pub mod cmdline;
pub mod commands;
pub mod compile;
pub mod completion;
pub mod completion_view;
pub mod confirm;
pub mod cwd_watch;
pub mod deduce;
pub mod default_editor;
pub mod devtab;
pub mod diff;
pub mod disk;
pub mod dock;
pub mod domains;
pub mod du;
pub mod editorconfig;
mod extension_installs;
pub mod fields;
pub mod fonts;
pub mod format;
pub mod format_cli;
pub mod grammars;
pub mod graph;
pub mod harness;
pub mod headers;
pub mod headless;
pub mod help;
pub mod history;
pub mod icons;
pub mod indent;
pub mod inspector;
mod installers;
pub mod jumps;
pub mod languages;
pub mod launcher;
pub mod layout;
pub mod legends;
pub mod links;
pub mod listing;
pub mod lists;
pub mod logger;
pub mod look;
pub mod lsp;
pub mod lsp_cli;
pub mod lsp_installs;
pub mod lsp_logs;
pub mod lsp_rules;
pub mod markdown;
pub mod marks;
pub mod memory;
pub mod menus;
pub mod moments;
pub mod msg;
pub mod multis;
pub mod nodes;
pub mod notify;
pub mod palette;
pub mod pane_settings;
pub mod panes;
pub mod perf;
pub mod pictures;
pub mod plugins;
pub mod presses;
pub mod rows;
pub mod running;
pub mod screenshots;
pub mod scripting;
pub mod scroll_probe;
pub mod secrets;
mod sequencer;
pub mod session;
pub mod settings;
pub mod settings_edit;
pub mod settings_pane;
pub mod shell_complete;
pub mod signature;
pub mod snippet;
pub mod ssh_cmd;
pub mod statusline;
mod suggestions;
pub mod term_cast;
pub mod term_images;
pub mod terminals;
pub mod theme_check;
pub mod themes;
pub mod tool_catalog;
mod transfer_log;
pub mod trust;
pub mod types;
pub mod undo;
pub mod update;
pub mod user_snippets;
pub mod vcs;
pub mod whichkey;
pub mod wrap;

pub use app::Kawoosh;
pub use palette::Pal;
