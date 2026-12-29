//! Download suggestions are preferences, separate from jobs. A dismissal
//! belongs to this machine, like the installed tools. Keep it out of the
//! user's Lua files and avoid store reads while drawing the status line.

use kawoosh_editor::{Layer, Setting};
use kawoosh_systems::store::{MomentKey, MomentQuery};

use crate::app::Kawoosh;

/// One global Memory row per hidden offer. The subject is stable across
/// changes to a button's wording, and can be used with :memory forget.
pub(crate) const KIND: &str = "dismissed";

// Preserve ordinary keys already stored in Memory. A literal '@' in
// a name must never be mistaken for the separator before a version.
fn tool_key(group: &str, name: &str, version: Option<&str>) -> String {
    let mut key = if name.contains('@') {
        let escaped = name.replace('%', "%25").replace('@', "%40");
        format!("{group}-name:{escaped}")
    } else {
        format!("{group}:{name}")
    };
    if let Some(version) = version {
        key.push('@');
        key.push_str(version);
    }
    key
}

pub(crate) fn label(subject: &str) -> String {
    match subject.split_once(':') {
        Some(("extension", offer)) => {
            let (target, version) = offer.split_once('@').unwrap_or((offer, ""));
            let mut label = match target.split_once(':') {
                Some((path, tool)) => format!("{tool} · {path}"),
                None => target.to_string(),
            };
            if !version.is_empty() {
                label.push_str(" · ");
                label.push_str(version);
            }
            label
        }
        Some(("grammar", language)) => format!("{language} grammar"),
        Some(("grammar-update", target)) => {
            let (language, revision) = target.split_once('@').unwrap_or((target, ""));
            let revision = revision.split('#').next().unwrap_or_default();
            format!("{language} grammar update {revision}")
        }
        Some((group @ ("lsp" | "format" | "lsp-name" | "format-name"), target)) => {
            let kind = if group.starts_with("lsp") {
                "language server"
            } else {
                "formatter"
            };
            let (name, version) = target
                .split_once('@')
                .map_or((target, None), |(n, v)| (n, Some(v)));
            let name = if group.ends_with("-name") {
                name.replace("%40", "@").replace("%25", "%")
            } else {
                name.to_owned()
            };
            match version {
                Some(v) => format!("{name} {kind} update {v}"),
                None => format!("{name} {kind}"),
            }
        }
        Some(("app", version)) => format!("Kawoosh update {version}"),
        Some(("relaunch", build)) => {
            let version = build.split_once('#').map_or(build, |(name, _)| name);
            format!("Relaunch Kawoosh {version}")
        }
        _ => subject.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Policy {
    Ask,
    Auto,
    Never,
}

pub(crate) enum Suggestion<'a> {
    Grammar(&'a str),
    GrammarUpdate(&'a str, &'a str, &'a str),
    Server(&'a str),
    ServerUpdate(&'a str, &'a str),
    Formatter(&'a str),
    FormatterUpdate(&'a str, &'a str),
    AppUpdate(&'a str),
    Extension(&'a str, &'a str),
}

pub(crate) struct Identity {
    pub setting: String,
    pub key: String,
}

impl Identity {
    pub fn dismissed(&self, keys: &std::collections::HashSet<String>) -> bool {
        keys.contains(&self.key)
    }

    pub fn policy(&self, app: &Kawoosh) -> Policy {
        if self.dismissed(&app.dismissed_downloads) {
            Policy::Never
        } else {
            app.transfer_policy(&self.setting)
        }
    }
}

/// A family shares a policy. The full target identifies an individual tool.
pub(crate) fn extension_policy(target: &str) -> &str {
    target.split_once(':').map_or(target, |(path, _)| path)
}

impl Suggestion<'_> {
    pub(crate) fn visible(self, app: &Kawoosh) -> Option<String> {
        let id = self.identity();
        (id.policy(app) != Policy::Never).then_some(id.key)
    }

    pub(crate) fn automatic(self, app: &Kawoosh) -> bool {
        self.identity().policy(app) == Policy::Auto
    }

    pub(crate) fn identity(self) -> Identity {
        let (setting, key) = match self {
            Self::Grammar(lang) => ("grammars.install", format!("grammar:{lang}")),
            Self::GrammarUpdate(lang, revision, id) => (
                "grammars.update",
                format!("grammar-update:{lang}@{revision}#{id}"),
            ),
            Self::Server(name) => ("lsp.install", tool_key("lsp", name, None)),
            Self::ServerUpdate(name, version) => {
                ("lsp.update", tool_key("lsp", name, Some(version)))
            }
            Self::Formatter(name) => ("format.install", tool_key("format", name, None)),
            Self::FormatterUpdate(name, version) => {
                ("format.update", tool_key("format", name, Some(version)))
            }
            Self::AppUpdate(version) => ("update.download", format!("app:{version}")),
            Self::Extension(target, version) => {
                let path = extension_policy(target);
                let key = if version.is_empty() {
                    format!("extension:{target}")
                } else {
                    format!("extension:{target}@{version}")
                };
                (path, key)
            }
        };
        Identity {
            setting: setting.into(),
            key,
        }
    }
}

pub(crate) fn dismissals() -> MomentQuery<'static> {
    MomentQuery {
        kind: Some(KIND),
        workspace: Some(""),
        ..Default::default()
    }
}

impl Kawoosh {
    /// Only personal settings and explicit session choices can authorize
    /// background network requests or running an installer.
    pub(crate) fn own_setting(&self, path: &str) -> Option<&Setting> {
        [Layer::Session, Layer::User, Layer::Default]
            .into_iter()
            .find_map(|layer| self.ed.settings.layer_value(layer, path))
    }

    pub(crate) fn transfer_policy(&self, path: &str) -> Policy {
        // The settings engine resolves inherited policies and project
        // suppression together, so the pane and the workers agree.
        match self.ed.settings.str(path) {
            Some("auto") => Policy::Auto,
            Some("ask") => Policy::Ask,
            _ => Policy::Never,
        }
    }

    pub(crate) fn dismiss_download(&mut self, key: String) {
        if !self.dismissed_downloads.contains(&key) {
            // This is an explicit choice, not a visit in the Recent view.
            self.moments
                .add(MomentKey::new(KIND, &key, ""), 0, 0, 0, 0, None);
            self.moments.changed += 1;
            self.flush_moments();
        }
        self.dismissed_downloads.insert(key);
    }

    pub(crate) fn restore_suggestion(&mut self, subject: &str) -> Result<(), String> {
        self.forget_moment(&MomentKey::new(KIND, subject, ""))
            .map(|_| ())
    }

    pub(crate) fn restore_downloads(&mut self) {
        let result = self.dismissal_rows().and_then(|rows| {
            for row in rows {
                self.forget_moment(&row.key)?;
            }
            Ok(())
        });
        if let Err(e) = result {
            self.ed.message = format!("Could not restore download suggestions: {e}");
            return;
        }
        self.dismissed_downloads.clear();
        self.lsp_installs.reconsider_updates();
        self.ed.message = "Dismissed download suggestions restored".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Suggestion::*;
    fn allow_update_offers(app: &mut Kawoosh) {
        for key in [
            "lsp.update",
            "format.update",
            "grammars.update",
            "update.download",
        ] {
            app.ed
                .settings
                .set(Layer::User, key, Setting::Str("ask".into()));
        }
    }

    #[test]
    fn literal_tool_names_have_separate_install_and_update_dismissals() {
        assert_ne!(
            Server("foo@2").identity().key,
            ServerUpdate("foo", "2").identity().key
        );
        assert_ne!(
            Formatter("foo@2").identity().key,
            FormatterUpdate("foo", "2").identity().key
        );
        assert_eq!(
            label(&Formatter("@scope/tool").identity().key),
            "@scope/tool formatter"
        );
        assert_eq!(
            label(&ServerUpdate("foo%40@2", "3").identity().key),
            "foo%40@2 language server update 3"
        );
        assert_eq!(ServerUpdate("foo", "2").identity().key, "lsp:foo@2");
    }

    #[test]
    fn installer_default_covers_all_registered_policies_without_creating_overrides() {
        use kawoosh_editor::settings::{INSTALLER_DEFAULT, INSTALLER_SETTINGS};
        let mut app = Kawoosh::new("x", "");
        let word = |s: &str| Setting::Str(s.into());
        app.ed
            .settings
            .set(Layer::Project, INSTALLER_DEFAULT, word("auto"));
        assert_eq!(app.transfer_policy("lsp.update"), Policy::Never);
        app.ed
            .settings
            .set(Layer::User, INSTALLER_DEFAULT, word("auto"));
        for policy in INSTALLER_SETTINGS {
            assert_eq!(app.transfer_policy(policy.path), Policy::Auto);
            assert!(
                app.ed
                    .settings
                    .layer_value(Layer::User, policy.path)
                    .is_none()
            );
        }
        app.ed
            .settings
            .set(Layer::User, "format.update", word("never"));
        app.ed
            .settings
            .set(Layer::Session, "format.update", word("ask"));
        assert_eq!(app.transfer_policy("format.update"), Policy::Ask);
        app.ed
            .settings
            .set(Layer::Project, "format.update", word("never"));
        assert_eq!(app.transfer_policy("format.update"), Policy::Never);
        app.ed.settings.unset(Layer::Project, "format.update");
        app.ed.settings.unset(Layer::Session, "format.update");
        assert_eq!(app.transfer_policy("format.update"), Policy::Never);
        app.ed.settings.unset(Layer::User, "format.update");
        assert_eq!(app.transfer_policy("format.update"), Policy::Auto);
        app.ed.settings.unset(Layer::User, INSTALLER_DEFAULT);
        assert_eq!(app.transfer_policy("format.update"), Policy::Never);
    }

    #[test]
    fn projects_cannot_opt_into_checks_or_automatic_installs() {
        let mut app = Kawoosh::new("x", "");
        use kawoosh_editor::settings::{INSTALLER_SETTINGS, InstallerAction};
        for policy in INSTALLER_SETTINGS {
            let key = policy.path;
            let default = match policy.action {
                InstallerAction::Install => Policy::Ask,
                InstallerAction::Update => Policy::Never,
            };
            assert_eq!(app.transfer_policy(key), default);
            for word in ["ask", "auto"] {
                app.ed
                    .settings
                    .set(Layer::Project, key, Setting::Str(word.into()));
                assert_eq!(app.transfer_policy(key), default);
            }
            app.ed
                .settings
                .set(Layer::User, key, Setting::Str("auto".into()));
            assert_eq!(app.transfer_policy(key), Policy::Auto);
            app.ed
                .settings
                .set(Layer::Project, key, Setting::Str("never".into()));
            assert_eq!(app.transfer_policy(key), Policy::Never);
        }
    }

    #[test]
    fn old_dismissals_move_to_memory_and_can_be_forgotten_individually() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        {
            let store = kawoosh_systems::store::Store::open(&db).unwrap();
            store.set("dismissed-downloads", "lsp:rust@1", "1").unwrap();
        }
        let mut app = Kawoosh::new("x", "");
        allow_update_offers(&mut app);
        app.open_store(Some(&db));
        assert!(
            app.store
                .as_ref()
                .unwrap()
                .keys("dismissed-downloads")
                .is_empty()
        );
        assert!(ServerUpdate("rust", "1").visible(&app).is_none());
        app.dismiss_download(Grammar("zig").visible(&app).unwrap());
        app.run_line("memory forget lsp:rust@1 dismissed");
        assert!(ServerUpdate("rust", "1").visible(&app).is_some());
        assert!(Grammar("zig").visible(&app).is_none());
        // The window publishes the store availability on a frame.
        let mut h = crate::harness::Harness::new(900., 500.);
        h.frame(&mut app);
        app.run_line("memory clear");
        assert!(Grammar("zig").visible(&app).is_some());
        drop(app);
        let mut next = Kawoosh::new("x", "");
        allow_update_offers(&mut next);
        next.open_store(Some(&db));
        assert!(ServerUpdate("rust", "1").visible(&next).is_some());
        assert!(Grammar("zig").visible(&next).is_some());
    }

    #[test]
    fn dismissal_changes_follow_focus_between_windows() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut first = Kawoosh::new("x", "");
        let mut second = Kawoosh::new("y", "");
        first.open_store(Some(&db));
        second.open_store(Some(&db));
        let mut h = crate::harness::Harness::new(900., 500.);
        let key = Grammar("zig").visible(&first).unwrap();
        first.dismiss_download(key.clone());
        second.moments.window_focused = false;
        h.frame(&mut second);
        assert!(Grammar("zig").visible(&second).is_none());
        second.restore_suggestion(&key).unwrap();
        first.run_line("memory dismissed");
        assert!(Grammar("zig").visible(&first).is_some());
    }

    #[test]
    fn a_partial_read_cannot_restore_a_dismissed_download() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut app = Kawoosh::new("x", "");
        app.open_store(Some(&db));
        app.dismiss_download(Grammar("zig").visible(&app).unwrap());
        app.dismiss_download(Grammar("rust").visible(&app).unwrap());
        let conn = rusqlite::Connection::open(&db).unwrap();
        assert_eq!(
            conn.execute(
                "UPDATE moments SET visits = 'bad' WHERE subject = 'grammar:zig'",
                []
            )
            .unwrap(),
            1
        );
        app.load_dismissals();
        assert_eq!(app.dismissed_downloads.len(), 2);
        app.restore_downloads();
        assert!(app.ed.message.contains("Could not restore"));
        assert_eq!(app.dismissed_downloads.len(), 2);
    }

    #[test]
    fn session_dismissals_can_be_reviewed_without_a_store() {
        let mut app = Kawoosh::new("x", "");
        let mut h = crate::harness::Harness::new(900., 500.);
        h.frame(&mut app);
        app.dismiss_download(Grammar("zig").visible(&app).unwrap());
        app.run_line("memory dismissed");
        assert_eq!(app.memory_pane.rows().len(), 1);
        app.run_line("memory forget");
        app.sync_memory_rows();
        assert!(app.memory_pane.rows().is_empty());
        assert!(Grammar("zig").visible(&app).is_some());
    }

    #[test]
    fn hiding_an_update_only_hides_that_version() {
        let mut app = Kawoosh::new("x", "");
        allow_update_offers(&mut app);
        for offer in [
            ServerUpdate("rust", "1"),
            FormatterUpdate("prettier", "1"),
            AppUpdate("1"),
            GrammarUpdate("zig", "rev", "archive1"),
        ] {
            app.dismiss_download(offer.visible(&app).unwrap());
        }
        assert!(ServerUpdate("rust", "1").visible(&app).is_none());
        assert!(AppUpdate("1").visible(&app).is_none());
        assert!(FormatterUpdate("prettier", "1").visible(&app).is_none());
        assert!(FormatterUpdate("prettier", "2").visible(&app).is_some());
        assert!(Formatter("prettier").visible(&app).is_some());
        assert!(
            GrammarUpdate("zig", "rev", "archive1")
                .visible(&app)
                .is_none()
        );
        assert!(
            GrammarUpdate("zig", "rev", "archive2")
                .visible(&app)
                .is_some()
        );
        assert!(Grammar("zig").visible(&app).is_some());
        assert_eq!(
            label("grammar-update:zig@rev#archive1"),
            "zig grammar update rev"
        );
        assert!(ServerUpdate("rust", "2").visible(&app).is_some());
        assert!(ServerUpdate("python", "1").visible(&app).is_some());
        assert!(AppUpdate("2").visible(&app).is_some());
        assert!(Server("rust").visible(&app).is_some());
        app.ed
            .settings
            .set(Layer::User, "lsp.update", Setting::Str("never".into()));
        app.restore_downloads();
        assert!(ServerUpdate("rust", "2").visible(&app).is_none());
        assert!(Server("rust").visible(&app).is_some());
        assert!(AppUpdate("1").visible(&app).is_some());
    }
}
