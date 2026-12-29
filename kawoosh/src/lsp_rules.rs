//! A language server as the settings say it (docs/design/lsp-rules.md):
//! `lsp.NAME` in the settings tree over the definition of that name Lua
//! or the builtin table gave — `cmd`, `args`, `roots`, `languages`,
//! `settings`, `install` replaced, and the rules switched: `enabled`, `load_all`
//! (every file of its languages sent to the server, `load_max` of them
//! at most) and `inlay_hints`. A server is named by the language it is
//! first for and serves the languages one program reads —
//! `lsp.typescript` is typescript-language-server for `.ts`, `.tsx` and
//! `.js` alike. The tree is layered, so a rule holds for the user, a
//! project or the session; the table the pool runs is made again when
//! it moves, and what a running server cannot take as it comes — a new
//! command, arguments, roots or languages, a server switched off —
//! restarts or stops it.

use std::collections::HashSet;

use kawoosh_editor::settings::Layer;
use kawoosh_editor::{ArgKind, Args, Setting, Spec};
use kawoosh_systems::lsp::{Cmd, LanguageFiles, ServerDef};
use kawoosh_systems::servers::{Manager, Package};
use serde_json::Value;

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::notify::Level;

/// The rules that are on or off, as `:lsp toggle` flips them, and what
/// each does.
const SWITCHES: [(&str, &str); 4] = [
    (
        "enabled",
        "the server of the caret's language — or LANGUAGE's — on or off for the session (`lsp.NAME.enabled`)",
    ),
    (
        "load_all",
        "every file of the server's languages sent to it, so it speaks of the whole project — the diagnostics of files not open (`lsp.NAME.load_all`)",
    ),
    (
        "inlay_hints",
        "the server's inlay hints on or off for the session (`lsp.NAME.inlay_hints`)",
    ),
    (
        "diagnostics",
        "the server's diagnostics shown or hidden for the session, the server running on (`lsp.NAME.diagnostics`)",
    ),
];

/// The keys of `lsp` that are not servers.
const RESERVED: [&str; 8] = [
    "enabled",
    "diagnostics",
    "inlay_hints",
    "idle_stop_secs",
    "languages",
    "ensure_installed",
    "install",
    "update",
];

/// The keys of `lsp.NAME` that are rules, for `:lsp info`.
const RULES: [&str; 6] = [
    "enabled",
    "load_all",
    "load_max",
    "inlay_hints",
    "diagnostics",
    "idle_stop_secs",
];

impl Kawoosh {
    /// The pool's table made again when the settings moved, or the base
    /// table or the languages did (`rules_seen` taken back to `None`),
    /// and sent when it is not what it was — with the servers a change
    /// cannot reach as it comes restarted or stopped, and the buffers of
    /// a language switched off taken back from its server.
    pub(crate) fn sync_lsp_rules(&mut self) {
        let v = self.ed.settings.version();
        if self.lsp.rules_seen == Some(v) {
            return;
        }
        self.lsp.rules_seen = Some(v);
        self.lsp_installs.reconsider_blocked();
        let (new, said) = self.lsp_table();
        for (key, text) in said {
            if self.lsp.said_strays.insert(key) {
                self.notify(Level::Warn, text);
            }
        }
        if new == self.lsp.defs {
            self.sync_lsp_order();
            self.tell_lsp_names();
            return;
        }
        let old = std::mem::replace(&mut self.lsp.defs, new);
        // After the table: a row's `with` is part of the order.
        self.sync_lsp_order();
        self.tell_lsp_names();
        self.lsp.lsp.send(Cmd::Servers(self.lsp.defs.clone()));

        // What a server was started as: a change there is a new one.
        let started = |d: &ServerDef| {
            (
                d.command.clone(),
                d.args.clone(),
                d.roots.clone(),
                d.served().join(" "),
                // Said once, at `initialize`.
                d.init.to_string(),
            )
        };
        let mut gone = HashSet::new();
        let mut moved = HashSet::new();
        let mut restart = Vec::new();
        for o in &old {
            let served = o.served().iter().cloned();
            match self.lsp.defs.iter().find(|n| n.language == o.language) {
                None => gone.extend(served),
                Some(n) if started(n) != started(o) => {
                    moved.extend(served);
                    restart.push(o.command.clone());
                }
                Some(_) => {}
            }
        }
        // Only what runs is restarted or stopped: one not started yet
        // starts as the table says now.
        let running: HashSet<String> = self.lsp.status.iter().map(|s| s.1.clone()).collect();
        restart.retain(|c| running.contains(c));
        restart.sort();
        restart.dedup();
        let mut stop: Vec<String> = old
            .iter()
            .filter(|o| !self.lsp.defs.iter().any(|n| n.language == o.language))
            .map(|o| o.command.clone())
            .filter(|c| {
                running.contains(c)
                    && !restart.contains(c)
                    && !self.lsp.defs.iter().any(|n| &n.command == c)
            })
            .collect();
        stop.sort();
        stop.dedup();

        if !gone.is_empty() {
            self.lsp_forget_languages(&gone, true);
        }
        if !moved.is_empty() {
            // A language gone to another command is sent there whole.
            self.lsp_forget_languages(&moved, false);
        }
        if !stop.is_empty() {
            self.lsp.lsp.send(Cmd::Stop { commands: stop });
        }
        if !restart.is_empty() {
            self.ed.message = format!("lsp: restarting {}", restart.join(", "));
            self.lsp_restart_commands(restart);
        }
    }

    /// The table the pool runs: every server Lua or the builtin table
    /// defines, and every `lsp.NAME` that names a `cmd`, each with its
    /// settings over it and its languages' files the registry's; one
    /// switched off (`enabled = false`) left out, and all of them while
    /// `lsp.enabled` is off. A language with a
    /// server of its own name is that server's, not another's. Beside
    /// it, what to tell the user once, each by a key: an `lsp.NAME`
    /// that is no server's — a language another one serves (`lsp.tsx`),
    /// and which — and an `install` that does not read.
    fn lsp_table(&self) -> (Vec<ServerDef>, Vec<(String, String)>) {
        self.server_table(&self.ed.settings, false)
    }

    pub(crate) fn server_table(
        &self,
        settings: &kawoosh_editor::Settings,
        include_disabled: bool,
    ) -> (Vec<ServerDef>, Vec<(String, String)>) {
        let said = match settings.get("lsp") {
            Some(Setting::Table(t)) => Some(t),
            _ => None,
        };
        let mut names: Vec<String> = self
            .scripting
            .servers
            .iter()
            .map(|d| d.language.clone())
            .collect();
        let mut clashes: Vec<(String, String)> = Vec::new();
        for (k, v) in said.into_iter().flatten() {
            // `lsp.inlay_hints` is the global switch and `lsp.languages`
            // each language's servers, not a server.
            if !v.is_table() || names.contains(k) || RESERVED.contains(&k.as_str()) {
                continue;
            }
            // A plugin's rule said for every server is no server either —
            // but a table that defines one is a server's, whatever the
            // rules are named: the server is not dropped for the rule.
            let rule = self.lsp.plugin_rules.iter().any(|(r, ..)| r == k);
            if rule && !kawoosh_lua::defines_server(v) {
                continue;
            }
            if rule {
                clashes.push((
                    format!("{k}.rule"),
                    format!(
                        "lsp.{k}: a server named as a plugin's rule {k}; lsp.{k} is the server, not {k} for every server"
                    ),
                ));
            }
            names.push(k.clone());
        }
        let private = private_files(settings.get("secrets.masks"));
        // `lsp.enabled` off is every server off, whatever its own says
        // (Decision 13).
        let all_on = settings.bool("lsp.enabled") != Some(false);
        let mut out = Vec::new();
        let mut strays: Vec<String> = Vec::new();
        let mut mistakes: Vec<(String, String)> = Vec::new();
        for name in names {
            // Kept as a separate recipe: Vue still talks to the legacy
            // tsserver bridge, while plain TS/JS can explicitly opt in.
            if !include_disabled
                && name == "typescript-native"
                && settings.bool("lsp.typescript.native") != Some(true)
            {
                continue;
            }
            let t = said.and_then(|t| t.get(&name)).filter(|v| v.is_table());
            let field = |key: &str| t.and_then(|t| t.get(key));
            let base = self
                .scripting
                .servers
                .iter()
                .find(|d| d.language == name)
                .cloned();
            let mut def = match base {
                Some(d) => d,
                None if field("cmd").and_then(Setting::as_str).is_some() => ServerDef {
                    language: name.clone(),
                    ..Default::default()
                },
                None => {
                    strays.push(name);
                    continue;
                }
            };
            if !include_disabled
                && (!all_on || field("enabled").and_then(Setting::as_bool) == Some(false))
            {
                continue;
            }
            if let Some(t) = t {
                let resolved;
                let t = if field("cmd").is_some() && field("install").is_some() {
                    resolved = settings.server_definition(&name, &def.command);
                    &resolved
                } else {
                    t
                };
                mistakes.extend(fold(&mut def, t));
            }
            if let Some(b) = field("load_all").and_then(Setting::as_bool) {
                def.load_all = b;
            }
            if let Some(n) = field("load_max").and_then(Setting::as_int) {
                def.load_max = n.max(0) as usize;
            }
            // `lsp.NAME.idle_stop_secs`, else `lsp.idle_stop_secs`; 0
            // or less keeps it running (lsp-rules.md Decision 12).
            let idle = field("idle_stop_secs")
                .and_then(Setting::as_int)
                .or_else(|| settings.int("lsp.idle_stop_secs"))
                .unwrap_or(0);
            def.idle_stop = (idle > 0).then(|| std::time::Duration::from_secs(idle as u64));
            // `lsp.diagnostics` off hides every server's, whatever its own
            // says, as `lsp.enabled` stops them (Decision 14).
            def.diagnostics = settings.bool("lsp.diagnostics") != Some(false)
                && field("diagnostics").and_then(Setting::as_bool) != Some(false);
            def.private = private.clone();
            // The Lua API's types stay on the Lua server's library
            // however often a config redefines it (`types.rs`) — and a
            // file of them, opened by a go-to-definition, is the
            // running server's, not a workspace of its own
            // (lsp-rules.md Decision 11).
            if name == "lua"
                && let Some(dir) = &self.lua_types
            {
                crate::types::with_library(&mut def.settings, dir);
                // The config's server first: the types are its own.
                def.libraries.push(kawoosh_systems::lsp::Library {
                    folder: dir.clone(),
                    home: crate::settings::config_dir(),
                });
            }
            out.push(def);
        }
        // A language with a server of its own name is served there: a
        // `lsp.javascript = { cmd = … }` takes it from typescript's. A
        // server with `when` files runs beside — eslint beside
        // typescript's — and keeps its languages (lsp-installs.md
        // Decision 7); `lsp.languages` says outright who serves what.
        let own: HashSet<String> = out.iter().map(|d| d.language.clone()).collect();
        for d in &mut out {
            let name = d.language.clone();
            let beside = !d.when.is_empty() || d.language == "typescript-native";
            d.languages
                .retain(|l| beside || *l == name || !own.contains(l));
            d.files = d
                .served()
                .iter()
                .filter_map(|l| self.languages.get(l))
                .map(|l| LanguageFiles {
                    language: l.name.clone(),
                    extensions: l.extensions.clone(),
                    filenames: l.filenames.clone(),
                })
                .collect();
        }
        let mut said: Vec<(String, String)> = strays
            .into_iter()
            .map(|name| {
                let all = || out.iter().chain(self.scripting.servers.iter());
                let by = all()
                    .find(|d| d.when.is_empty() && d.serves(&name))
                    .or_else(|| all().find(|d| d.serves(&name)))
                    .map(|d| d.language.clone());
                let text = match by {
                    Some(by) => format!(
                        "lsp.{name}: {name} is served by lsp.{by}; its rules go there (or give lsp.{name} a cmd)"
                    ),
                    None => format!("lsp.{name}: no server of that name; give it a cmd"),
                };
                (name, text)
            })
            .collect();
        said.extend(mistakes);
        said.extend(clashes);
        (out, said)
    }

    /// `lsp.languages` sent when it moved (lsp-installs.md Decision 7):
    /// each language's servers, the first asked first — a name a
    /// server's `lsp.NAME` or its command. A language whose list moved
    /// has its buffers sent again, to the servers it has now.
    fn sync_lsp_order(&mut self) {
        let mut order: std::collections::BTreeMap<String, Vec<String>> =
            match self.ed.settings.get("lsp.languages") {
                Some(Setting::Table(t)) => t
                    .iter()
                    .filter_map(|(language, v)| {
                        let names = match v {
                            Setting::Str(s) => vec![s.clone()],
                            v => strings(v)?,
                        };
                        Some((language.clone(), names))
                    })
                    .collect(),
                _ => Default::default(),
            };
        if self.ed.settings.bool("lsp.typescript.native") == Some(true) {
            for language in ["typescript", "tsx", "javascript"] {
                order.entry(language.into()).or_insert_with(|| {
                    std::iter::once("typescript-native".to_string())
                        .chain(
                            self.lsp
                                .defs
                                .iter()
                                .filter(|d| !d.when.is_empty() && d.serves(language))
                                .map(|d| d.language.clone()),
                        )
                        .collect()
                });
            }
        }
        // A row's `with`: its languages' files have those servers beside
        // it, after it, where `lsp.languages` says nothing of them
        // (lsp-servers.md Decision 9).
        for d in &self.lsp.defs {
            if d.with.is_empty() {
                continue;
            }
            for l in d.served() {
                order.entry(l.to_string()).or_insert_with(|| {
                    std::iter::once(d.language.clone())
                        .chain(d.with.iter().cloned())
                        .collect()
                });
            }
        }
        if order == self.lsp.order {
            return;
        }
        let moved: HashSet<String> = order
            .keys()
            .chain(self.lsp.order.keys())
            .filter(|l| order.get(*l) != self.lsp.order.get(*l))
            .cloned()
            .collect();
        self.lsp.order = order.clone();
        self.lsp.lsp.send(Cmd::Order(order));
        self.lsp_forget_languages(&moved, true);
    }

    /// The name of the server for `language` — the running table's, else
    /// the one it would be when switched back on — or the language.
    pub(crate) fn lsp_name_of(&self, language: &str) -> String {
        if self
            .lsp
            .order
            .get(language)
            .and_then(|names| names.first())
            .is_some_and(|name| name == "typescript-native")
        {
            return "typescript-native".into();
        }
        // The language's own server: one of its name, else one that
        // serves it unconditionally — not a linter beside it.
        let all = || self.lsp.defs.iter().chain(self.scripting.servers.iter());
        all()
            .find(|d| d.language == language)
            .or_else(|| all().find(|d| d.when.is_empty() && d.serves(language)))
            .or_else(|| all().find(|d| d.serves(language)))
            .map(|d| d.language.clone())
            .unwrap_or_else(|| language.to_string())
    }

    /// Whether `language`'s buffers show inlay hints: its server's
    /// `lsp.NAME.inlay_hints`, else `lsp.inlay_hints`.
    pub(crate) fn lsp_hints_on(&self, language: &str) -> bool {
        let name = self.lsp_name_of(language);
        self.ed
            .settings
            .bool(&format!("lsp.{name}.inlay_hints"))
            .or_else(|| self.ed.settings.bool("lsp.inlay_hints"))
            == Some(true)
    }

    /// Server `name`'s rules that are set, and where each was said:
    /// `load_all (project: /repo/.kawoosh/settings.lua)`.
    pub(crate) fn lsp_rules_said(&self, name: &str) -> Vec<String> {
        RULES
            .iter()
            .copied()
            .chain(self.lsp.plugin_rules.iter().map(|(r, ..)| r.as_str()))
            .filter_map(|rule| {
                let path = format!("lsp.{name}.{rule}");
                let v = self.ed.settings.get(&path)?;
                let value = match v {
                    Setting::Bool(true) => rule.to_string(),
                    Setting::Bool(false) => format!("no {rule}"),
                    Setting::Int(n) => format!("{rule}={n}"),
                    other => format!("{rule}={other:?}"),
                };
                Some(match self.ed.settings.origin(&path) {
                    Some(o) => format!("{value} ({o})"),
                    None => value,
                })
            })
            .collect()
    }

    /// `:lsp toggle RULE [LANGUAGE]`: the rule flipped for the server of
    /// the caret buffer's language, or `LANGUAGE`'s, in the session's
    /// layer.
    fn lsp_toggle(&mut self, rule: &str, language: Option<String>) {
        let language = language.or_else(|| {
            let v = self.focused_view()?;
            Some(
                self.ed.buffers[self.ed.views[v].buffer]
                    .language
                    .to_string(),
            )
        });
        let Some(language) = language else {
            self.ed.message = format!("lsp toggle {rule}: which language?");
            return;
        };
        let Some(name) = self.lsp_server_name(&language) else {
            return;
        };
        let path = format!("lsp.{name}.{rule}");
        let now = match self.ed.settings.bool(&path) {
            Some(b) => b,
            None => match rule {
                "enabled" => true,
                "inlay_hints" => self.lsp_hints_on(&language),
                "diagnostics" => true,
                // A plugin's: `lsp.RULE` for every server, else its own
                // default.
                _ => self
                    .ed
                    .settings
                    .bool(&format!("lsp.{rule}"))
                    .or_else(|| {
                        self.lsp
                            .plugin_rules
                            .iter()
                            .find(|(r, ..)| r == rule)
                            .and_then(|(.., d)| d.as_bool())
                    })
                    .unwrap_or(false),
            },
        };
        self.ed
            .settings
            .set(Layer::Session, &path, Setting::Bool(!now));
        self.sync_lsp_rules();
        // A restart's word, if the switch made one, is the one to read.
        if !self.ed.message.starts_with("lsp: restarting") {
            self.ed.message = format!("{path} {}", if now { "off" } else { "on" });
            // On under the switch over every server, it is still off.
            if !now
                && matches!(rule, "enabled" | "diagnostics")
                && self.ed.settings.bool(&format!("lsp.{rule}")) == Some(false)
            {
                let cmd = if rule == "enabled" {
                    "lsp enable"
                } else {
                    "lsp diagnostics"
                };
                self.ed.message += &format!("; lsp.{rule} is off (:{cmd})");
            }
        }
    }

    /// The `lsp.NAME` serving `language`, switched off or not; none
    /// said in the message.
    fn lsp_server_name(&mut self, language: &str) -> Option<String> {
        let name = self.lsp_name_of(language);
        let known = self
            .lsp
            .defs
            .iter()
            .chain(self.scripting.servers.iter())
            .any(|d| d.language == name)
            || self.ed.settings.str(&format!("lsp.{name}.cmd")).is_some();
        if !known {
            self.ed.message = format!("no language server for {language}");
            return None;
        }
        Some(name)
    }

    /// `:lsp enable [LANGUAGE]`, `:lsp disable [LANGUAGE]`: every server
    /// on or off for the session (`lsp.enabled`), or `LANGUAGE`'s
    /// (`lsp.NAME.enabled`) — a server turned on under `lsp.enabled` off
    /// still runs nothing, and the message says so (Decision 13).
    fn lsp_enable(&mut self, on: bool, language: Option<String>) {
        let path = match language {
            None => "lsp.enabled".to_string(),
            Some(language) => match self.lsp_server_name(&language) {
                Some(name) => format!("lsp.{name}.enabled"),
                None => return,
            },
        };
        self.ed
            .settings
            .set(Layer::Session, &path, Setting::Bool(on));
        self.sync_lsp_rules();
        if self.ed.message.starts_with("lsp: restarting") {
            return;
        }
        let mut said = format!("{path} {}", if on { "on" } else { "off" });
        if on && path != "lsp.enabled" && self.ed.settings.bool("lsp.enabled") == Some(false) {
            said += "; lsp.enabled is off (:lsp enable)";
        }
        self.ed.message = said;
    }

    /// `kawoosh.lsp.rule(name, { doc =, default = })`: a plugin's rule
    /// (Decision 6) — listed by `:lsp info` where it is set, and, when it
    /// is on or off, `:lsp toggle NAME [LANGUAGE]` beside the shell's.
    /// The same name again replaces it, its switch with it: one declared
    /// again as no switch has no `:lsp toggle`. The pool never reads it:
    /// the plugin does, through `kawoosh.lsp.rules`. The table is made
    /// again at once, since a rule's name is no server's (`lsp_table`).
    pub(crate) fn add_lsp_rule(&mut self, name: String, doc: String, default: Setting) {
        self.lsp.plugin_rules.retain(|(r, ..)| *r != name);
        self.lsp
            .plugin_rules
            .push((name.clone(), doc.clone(), default.clone()));
        self.lsp.rules_seen = None;
        self.sync_lsp_rules();
        if default.as_bool().is_none() {
            self.remove_command(&format!("lsp toggle {name}"));
            return;
        }
        let doc = if doc.is_empty() {
            format!("a plugin's rule on or off for the session (`lsp.NAME.{name}`)")
        } else {
            format!("{doc} (`lsp.NAME.{name}`, a plugin's rule)")
        };
        self.add_command(cmd(
            Spec::new(&format!("lsp toggle {name}"))
                .args(Args::new(&[ArgKind::Language]))
                .doc(&doc),
            move |k, ctx| k.lsp_toggle(&name, ctx.args.first().cloned()),
        ));
    }

    /// The plugins' rules forgotten, with their `:lsp toggle`s: a new
    /// Lua runtime declares its own again.
    pub(crate) fn forget_lsp_rules(&mut self) {
        let rules = std::mem::take(&mut self.lsp.plugin_rules);
        for (name, ..) in rules {
            self.remove_command(&format!("lsp toggle {name}"));
        }
        self.lsp.rules_seen = None;
    }

    /// Each language a server serves, and the `lsp.NAME` its rules are
    /// set under (`lsp_name_of`), told to Lua when it moved: what
    /// `kawoosh.lsp.rules` reads a buffer's by.
    pub(crate) fn tell_lsp_names(&mut self) {
        let languages: HashSet<String> = self
            .lsp
            .defs
            .iter()
            .chain(self.scripting.servers.iter())
            .flat_map(|d| d.served())
            .cloned()
            .collect();
        let names: std::collections::HashMap<String, String> = languages
            .into_iter()
            .map(|l| {
                let name = self.lsp_name_of(&l);
                (l, name)
            })
            .collect();
        // Every server's name, switched off or not: no rule may take one.
        let servers: std::collections::BTreeSet<String> = self
            .lsp
            .defs
            .iter()
            .chain(self.scripting.servers.iter())
            .map(|d| d.language.clone())
            .collect();
        if names == self.lsp.names_told && servers == self.lsp.servers_told {
            return;
        }
        let Some(rt) = &self.scripting.rt else {
            return;
        };
        rt.set_lsp_names(names.clone(), servers.clone());
        self.lsp.names_told = names;
        self.lsp.servers_told = servers;
    }
}

/// The released tool catalog's servers, each an `lsp.NAME`
/// table with its `name`, in the order a language's servers are asked
/// (docs/design/lsp-servers.md Decision 1). Read once.
pub(crate) fn builtin() -> Vec<ServerDef> {
    static DEFS: std::sync::OnceLock<Vec<ServerDef>> = std::sync::OnceLock::new();
    DEFS.get_or_init(|| {
        let rows = &crate::tool_catalog::effective().servers;
        rows.iter()
            .map(|row| {
                let name = row.get("name").and_then(Setting::as_str);
                let mut def = ServerDef {
                    language: name.expect("a catalog server has a name").to_string(),
                    ..Default::default()
                };
                let mistakes = fold(&mut def, row);
                assert!(mistakes.is_empty(), "tool catalog: {mistakes:?}");
                def
            })
            .collect()
    })
    .clone()
}

/// `t`, what a server is as `lsp.NAME` says it — a row of
/// The tool catalog, a `kawoosh.lsp.server`'s table, the settings' —
/// over `def`: `cmd`, `args`, `roots`, `languages`, `when`, `install`,
/// `settings` and `answers`, each one said replacing what was. The rules
/// (`enabled`, `load_all`…) are the settings' alone (lsp-rules.md). What
/// does not read is left as it was and said, by a key, for the user.
pub(crate) fn fold(def: &mut ServerDef, t: &Setting) -> Vec<(String, String)> {
    let name = def.language.clone();
    let field = |key: &str| t.get(key);
    let mut mistakes = Vec::new();
    if let Some(c) = field("cmd").and_then(Setting::as_str)
        && c != def.command
    {
        // Another program: the line that installed the old one is not
        // its.
        def.command = c.to_string();
        def.install.clear();
        def.install_interactive = false;
        def.package = None;
    }
    if let Some(value) = field("install") {
        match Install::parse(value) {
            Ok(Install::Shell { line, interactive }) => {
                def.install = line;
                def.install_interactive = interactive;
                def.package = None;
            }
            Ok(Install::Package(p)) => {
                def.package = Some(p);
                def.install.clear();
                def.install_interactive = false;
            }
            Err(e) => mistakes.push((
                format!("{name}.install"),
                format!("lsp.{name}.install: {e}"),
            )),
        }
    }
    if let Some(a) = field("args").and_then(strings) {
        def.args = a;
    }
    if let Some(r) = field("roots").and_then(strings) {
        def.roots = r;
    }
    if let Some(l) = field("languages").and_then(strings) {
        def.languages = l;
    }
    if let Some(w) = field("when").and_then(strings) {
        def.when = w;
    }
    if let Some(s) = field("settings") {
        def.settings = setting_json(s);
    }
    if let Some(s) = field("init") {
        def.init = setting_json(s);
    }
    if let Some(w) = field("with").and_then(strings) {
        def.with = w;
    }
    match field("relay") {
        Some(Setting::List(list)) => {
            let relays: Option<Vec<_>> = list
                .iter()
                .map(|r| {
                    let text = |k: &str| r.get(k).and_then(Setting::as_str).map(str::to_string);
                    Some(kawoosh_systems::lsp::Relay {
                        method: text("method")?,
                        to: text("to")?,
                        command: text("command")?,
                        reply: text("reply")?,
                    })
                })
                .collect();
            match relays {
                Some(r) => def.relay = r,
                None => mistakes.push((
                    format!("{name}.relay"),
                    format!("lsp.{name}.relay: a list of {{ method, to, command, reply }}"),
                )),
            }
        }
        Some(_) => mistakes.push((
            format!("{name}.relay"),
            format!("lsp.{name}.relay: a list of {{ method, to, command, reply }}"),
        )),
        None => {}
    }
    match field("answers") {
        Some(Setting::Table(t)) => {
            def.answers = t
                .iter()
                .map(|(method, v)| (method.clone(), setting_json(v)))
                .collect();
        }
        Some(_) => mistakes.push((
            format!("{name}.answers"),
            format!("lsp.{name}.answers: a table of a request's method and its result"),
        )),
        None => {}
    }
    mistakes
}

/// The same recipe syntax for language servers and formatters. Shell
/// commands always require a manual action, regardless of where they run.
#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    Package(Package),
    Shell { line: String, interactive: bool },
}

impl Install {
    pub(crate) fn parse(value: &Setting) -> Result<Self, String> {
        let line = match value {
            Setting::Str(line) => line.clone(),
            Setting::Table(t) if t.contains_key("shell") => {
                if t.keys()
                    .any(|k| !matches!(k.as_str(), "shell" | "interactive"))
                {
                    return Err("a shell recipe accepts only shell and interactive".into());
                }
                t["shell"]
                    .as_str()
                    .ok_or("shell must be a command string")?
                    .to_owned()
            }
            _ if let Some(line) = platform_line(value) => line,
            _ => return package_setting(value).map(Self::Package),
        };
        let interactive = match value.get("interactive") {
            Some(v) => v.as_bool().ok_or("interactive must be true or false")?,
            None => false,
        };
        Ok(Self::Shell { line, interactive })
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Package(p) => p.describe(),
            Self::Shell {
                line,
                interactive: true,
            } => format!("{line} (interactive terminal)"),
            Self::Shell { line, .. } => line.clone(),
        }
    }
}

/// The platforms an install line may be said for.
const PLATFORMS: [&str; 3] = ["mac", "linux", "windows"];

/// `{ mac = "brew install x", windows = "winget install x" }`: this
/// machine's line, `""` where it has none; `None` for a table that is
/// not lines by platform.
fn platform_line(v: &Setting) -> Option<String> {
    let Setting::Table(t) = v else { return None };
    let lines = t.keys().any(|k| PLATFORMS.contains(&k.as_str()))
        && t.iter().all(|(k, v)| {
            k == "interactive" || (PLATFORMS.contains(&k.as_str()) && v.as_str().is_some())
        });
    if !lines {
        return None;
    }
    Some(
        t.get(kawoosh_systems::PLATFORM)
            .and_then(Setting::as_str)
            .unwrap_or("")
            .to_string(),
    )
}

/// `{ npm = "yaml-language-server" }`, `{ pip = { "x", "dep<2" } }`,
/// `{ cargo = "taplo-cli", args = { "--features", "lsp" } }`: one
/// manager's key, its package or packages, and `args` besides.
fn package_setting(v: &Setting) -> Result<Package, String> {
    let Setting::Table(t) = v else {
        return Err("a line, or a table like { npm = \"name\" }".into());
    };
    let mut found = None;
    for (k, v) in t {
        if k == "args" {
            continue;
        }
        let Some(manager) = Manager::parse(k) else {
            let all: Vec<&str> = Manager::ALL.iter().map(|m| m.name()).collect();
            return Err(format!(
                "no manager {k} (one of {}, and args)",
                all.join(", ")
            ));
        };
        if found.is_some() {
            return Err("one manager a server".into());
        }
        let packages = match v {
            Setting::Str(s) => vec![s.clone()],
            v => strings(v).ok_or("a package, or a list of them")?,
        };
        if packages.is_empty() {
            return Err("no package".into());
        }
        found = Some((manager, packages));
    }
    let (manager, packages) = found.ok_or("which manager? { npm = … }")?;
    let args = match t.get("args") {
        Some(a) => strings(a).ok_or("args is a list of strings")?,
        None => Vec::new(),
    };
    Ok(Package {
        manager,
        packages,
        args,
    })
}

fn strings(v: &Setting) -> Option<Vec<String>> {
    v.as_list()?
        .iter()
        .map(|s| s.as_str().map(str::to_string))
        .collect()
}

/// The `files` globs of the secrets rules (`secrets.masks`, a rule
/// switched off with `false` left out): what `load_all` never sends.
fn private_files(masks: Option<&Setting>) -> Vec<String> {
    let Some(Setting::Table(t)) = masks else {
        return Vec::new();
    };
    t.values()
        .filter_map(|rule| rule.get("files"))
        .flat_map(|f| match f {
            Setting::Str(s) => vec![s.clone()],
            other => strings(other).unwrap_or_default(),
        })
        .collect()
}

/// A setting as the JSON a server reads its configuration as.
fn setting_json(v: &Setting) -> Value {
    match v {
        Setting::Bool(b) => Value::Bool(*b),
        Setting::Int(n) => Value::from(*n),
        Setting::Float(f) => Value::from(*f),
        Setting::Str(s) => Value::String(s.clone()),
        Setting::List(l) => Value::Array(l.iter().map(setting_json).collect()),
        Setting::Table(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.clone(), setting_json(v)))
                .collect(),
        ),
    }
}

/// `:lsp toggle RULE [LANGUAGE]`, a command per rule so each completes,
/// and `:lsp enable`/`:lsp disable`.
pub(crate) fn commands() -> Vec<ShellCommand> {
    let mut out: Vec<ShellCommand> = SWITCHES
        .iter()
        .map(|&(rule, doc)| {
            cmd(
                Spec::new(&format!("lsp toggle {rule}"))
                    .args(Args::new(&[ArgKind::Language]))
                    .doc(doc),
                move |k, ctx| k.lsp_toggle(rule, ctx.args.first().cloned()),
            )
        })
        .collect();
    out.push(cmd(
        Spec::new("lsp enable")
            .args(Args::new(&[ArgKind::Language]))
            .doc("language servers on for the session — bare, all of them (`lsp.enabled`); LANGUAGE, its server (`lsp.NAME.enabled`)"),
        |k, ctx| k.lsp_enable(true, ctx.args.first().cloned()),
    ));
    out.push(cmd(
        Spec::new("lsp disable")
            .args(Args::new(&[ArgKind::Language]))
            .doc("language servers off for the session, stopped and sent nothing — bare, all of them (`lsp.enabled`); LANGUAGE, its server (`lsp.NAME.enabled`); highlighting stays"),
        |k, ctx| k.lsp_enable(false, ctx.args.first().cloned()),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_a_catalog_command_keeps_the_users_install_recipe() {
        let mut app = Kawoosh::new("x", "");
        app.ed.settings.set(
            Layer::User,
            "lsp.yaml.install",
            Setting::Str("my-installer".into()),
        );
        for (cmd, recipe) in [
            ("yaml-language-server", "my-installer"),
            ("custom-server", ""),
        ] {
            app.ed
                .settings
                .set(Layer::Project, "lsp.yaml.cmd", Setting::Str(cmd.into()));
            let (defs, _) = app.lsp_table();
            let yaml = defs.iter().find(|d| d.language == "yaml").unwrap();
            assert_eq!(yaml.command, cmd);
            assert_eq!(yaml.install, recipe);
            assert!(yaml.package.is_none());
        }
    }

    #[test]
    fn native_typescript_is_opt_in_and_keeps_vues_legacy_bridge() {
        let mut app = Kawoosh::new("typescript-native", "");
        let (defs, _) = app.lsp_table();
        assert!(defs.iter().all(|d| d.language != "typescript-native"));
        app.ed
            .settings
            .set(Layer::Session, "lsp.typescript.native", Setting::Bool(true));
        app.sync_lsp_rules();
        let native = app
            .lsp
            .defs
            .iter()
            .find(|d| d.language == "typescript-native")
            .unwrap();
        assert_eq!(native.command, "tsc");
        assert_eq!(native.args, ["--lsp", "--stdio"]);
        assert!(native.serves("typescript") && native.serves("tsx") && native.serves("javascript"));
        for language in ["typescript", "tsx", "javascript"] {
            let order = &app.lsp.order[language];
            assert_eq!(order[0], "typescript-native");
            assert!(!order.iter().any(|n| n == "typescript"));
            assert!(order.iter().any(|n| n == "eslint"));
        }
        assert_eq!(app.lsp.order["vue"], ["vue", "typescript"]);
        let legacy = app
            .lsp
            .defs
            .iter()
            .find(|d| d.language == "typescript")
            .unwrap();
        assert_eq!(legacy.command, "typescript-language-server");
        assert_eq!(legacy.init["plugins"][0]["location"], "{package:vue}");
        app.ed.settings.set(
            Layer::Session,
            "lsp.typescript-native.enabled",
            Setting::Bool(false),
        );
        app.sync_lsp_rules();
        assert!(
            app.lsp
                .defs
                .iter()
                .all(|d| d.language != "typescript-native")
        );
        assert_eq!(app.lsp_name_of("typescript"), "typescript-native");
        assert_eq!(
            app.lsp.order["typescript"][0], "typescript-native",
            "disabling the selected provider must not silently start legacy TypeScript"
        );
        app.ed.settings.set(
            Layer::Session,
            "lsp.languages.typescript",
            Setting::List(vec![Setting::Str("typescript".into())]),
        );
        app.sync_lsp_rules();
        assert_eq!(app.lsp.order["typescript"], ["typescript"]);
        app.ed.settings.set(
            Layer::Session,
            "lsp.typescript.native",
            Setting::Bool(false),
        );
        app.sync_lsp_rules();
        assert!(
            app.lsp
                .defs
                .iter()
                .all(|d| d.language != "typescript-native")
        );
    }

    /// The catalog reads whole, in its asking order: a language's own
    /// server before the ones that run beside it.
    #[test]
    fn the_builtin_servers_are_read_from_catalog() {
        let defs = builtin();
        let at = |n: &str| defs.iter().position(|d| d.language == n).unwrap();
        assert_eq!(defs[0].command, "rust-analyzer");
        assert!(at("typescript") < at("eslint") && at("typescript") < at("biome"));
        assert!(at("python") < at("ruff"));
        let names: HashSet<&str> = defs.iter().map(|d| d.language.as_str()).collect();
        assert_eq!(names.len(), defs.len(), "a name once");
        let ts = &defs[at("typescript")];
        assert_eq!(ts.served(), ["typescript", "tsx", "javascript"]);
        let pkg = ts.package.as_ref().unwrap();
        assert_eq!(pkg.manager, Manager::Npm);
        assert_eq!(pkg.packages, ["typescript-language-server", "typescript@5"]);
        let eslint = &defs[at("eslint")];
        assert!(eslint.when.contains(&"eslint.config.js".to_string()));
        assert_eq!(eslint.settings["workspaceFolder"], "root");
        assert_eq!(eslint.answers["eslint/confirmESLintExecution"], 4);
        // Vue's beside TypeScript's, its requests carried there, and
        // TypeScript's carrying Vue's plugin (lsp-servers.md Decision 9).
        let vue = &defs[at("vue")];
        assert_eq!(vue.with, ["typescript"]);
        assert_eq!(vue.args, ["--stdio", "--tsdk={typescript}"]);
        assert_eq!(vue.relay[0].method, "tsserver/request");
        assert_eq!(vue.relay[0].to, "typescript");
        assert_eq!(ts.init["plugins"][0]["location"], "{package:vue}");
        assert_eq!(defs[at("templ")].args, ["lsp"]);
        assert_eq!(defs[at("teal")].roots, ["tlconfig.lua"]);
        let taplo = defs[at("toml")].package.as_ref().unwrap();
        assert_eq!(taplo.args, ["--locked", "--features", "lsp"]);
        let lua = &defs[at("lua")];
        assert!(lua.package.is_none());
        if cfg!(windows) {
            assert_eq!(lua.install, "");
        } else {
            assert_eq!(lua.install, "brew install lua-language-server");
        }
    }

    /// Every row's install line, on every platform, runs a manager one
    /// of the rows runs — a misspelt one would fail only when someone
    /// ran it — and a line Windows runs quotes nothing with `'` outside
    /// `"`: there it goes to `cmd /C`, where a single quote is a
    /// character like any other (R's `-e '…'` was cut into words,
    /// 2026-10-03).
    #[test]
    fn every_install_line_runs_a_known_manager_and_reads_under_cmd() {
        const MANAGERS: [&str; 13] = [
            "brew",
            "rustup",
            "winget",
            "xcode-select",
            "cargo",
            "gem",
            "cs",
            "ghcup",
            "opam",
            "raco",
            "nix",
            "R",
            "luarocks",
        ];
        for row in &kawoosh_editor::tool_catalog::Catalog::bundled().servers {
            let name = row.get("name").and_then(Setting::as_str).unwrap_or("?");
            let lines: Vec<(&str, &str)> = match row.get("install") {
                Some(Setting::Str(line)) => vec![("every", line.as_str())],
                Some(t) if platform_line(t).is_some() => PLATFORMS
                    .iter()
                    .filter_map(|p| Some((*p, t.get(p)?.as_str()?)))
                    .collect(),
                _ => Vec::new(),
            };
            for (platform, line) in lines {
                let program = line.split_whitespace().next().unwrap_or_default();
                assert!(
                    MANAGERS.contains(&program),
                    "lsp.{name} ({platform}): `{line}` runs `{program}`"
                );
                // A `'` outside double quotes, where sh would quote with it.
                let mut quoted = false;
                let single = line.chars().any(|c| {
                    quoted ^= c == '"';
                    c == '\'' && !quoted
                });
                if !matches!(platform, "mac" | "linux") {
                    assert!(
                        !single,
                        "lsp.{name} ({platform}): `{line}` quotes with ' under cmd"
                    );
                }
            }
        }
    }

    /// An install by platform is this machine's line; a table with
    /// another key is a package, or a mistake.
    #[test]
    fn an_install_line_by_platform() {
        let mut t = Setting::table();
        t.set("mac", Setting::Str("brew install x".into()));
        t.set("windows", Setting::Str("winget install x".into()));
        let here = platform_line(&t).unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(here, "brew install x");
        } else if cfg!(windows) {
            assert_eq!(here, "winget install x");
        } else {
            assert_eq!(here, "", "none known on Linux");
        }
        let mut npm = Setting::table();
        npm.set("npm", Setting::Str("x".into()));
        assert!(platform_line(&npm).is_none());
        assert!(platform_line(&Setting::table()).is_none());

        let mut def = ServerDef {
            language: "x".into(),
            ..Default::default()
        };
        let mut row = Setting::table();
        row.set("cmd", Setting::Str("x-ls".into()));
        row.set("install", t);
        assert!(fold(&mut def, &row).is_empty());
        assert_eq!(def.install, here);
        let mut bad = Setting::table();
        bad.set("install.brew", Setting::Str("x".into()));
        let said = fold(&mut def, &bad);
        assert_eq!(said.len(), 1);
        assert!(
            said[0].1.starts_with("lsp.x.install: no manager brew"),
            "{said:?}"
        );
    }

    #[test]
    fn interactivity_belongs_to_the_current_shell_recipe() {
        let mut def = ServerDef::default();
        let mut recipe = Setting::table();
        recipe.set(
            kawoosh_systems::PLATFORM,
            Setting::Str("install-tool".into()),
        );
        recipe.set("interactive", Setting::Bool(true));
        let mut row = Setting::table();
        row.set("install", recipe.clone());
        assert!(fold(&mut def, &row).is_empty());
        assert_eq!(def.install, "install-tool");
        assert!(def.install_interactive);
        row.set("install", Setting::Str("other-tool".into()));
        assert!(fold(&mut def, &row).is_empty());
        assert!(!def.install_interactive);
        recipe.set("interactive", Setting::Str("yes".into()));
        assert!(Install::parse(&recipe).is_err());
        let mut package = Setting::table();
        package.set("npm", Setting::Str("tool".into()));
        package.set("interactive", Setting::Bool(true));
        assert!(Install::parse(&package).is_err());
    }

    #[test]
    fn the_secrets_files_are_never_loaded() {
        let mut m = Setting::table();
        m.set("env.files", Setting::Str(".env".into()));
        m.set(
            "vault.files",
            Setting::List(vec![
                Setting::Str("vault.yml".into()),
                Setting::Str("vault.yaml".into()),
            ]),
        );
        m.set("pem.from", Setting::Str("x".into()));
        m.set("off", Setting::Bool(false));
        let mut got = private_files(Some(&m));
        got.sort();
        assert_eq!(got, [".env", "vault.yaml", "vault.yml"]);
        assert!(private_files(None).is_empty());
    }

    #[test]
    fn a_settings_table_is_the_json_a_server_reads() {
        let mut t = Setting::table();
        t.set("Lua.hint.enable", Setting::Bool(true));
        t.set(
            "Lua.workspace.library",
            Setting::List(vec![Setting::Str("/x".into())]),
        );
        t.set("n", Setting::Int(3));
        assert_eq!(
            setting_json(&t),
            serde_json::json!({
                "Lua": { "hint": { "enable": true }, "workspace": { "library": ["/x"] } },
                "n": 3
            })
        );
    }
}
