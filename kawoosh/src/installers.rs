//! The installer API used by native workers and the Lua bridge.
//! An offer is optional (explicit commands and ensure lists can start
//! directly). An attempt belongs to the worker until it exits, even if
//! discovery withdraws the offer or the user changes settings.

use crate::Kawoosh;
use crate::icons::TransferIcon;
use crate::notify::Note;
use crate::suggestions::{Identity, Policy, Suggestion};

/// Work whose target cannot be recovered from the displayed command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    Tool(crate::lsp_installs::Retry),
    Grammar {
        name: String,
        job: crate::grammars::GrammarJob,
    },
}

impl Retry {
    pub fn run(self, app: &mut Kawoosh, command: String) {
        match self {
            Self::Tool(target) => app.retry_install(target, command),
            Self::Grammar { name, job } => app.start_grammar_job(name, job),
        }
    }
}

pub(crate) struct Offer {
    pub identity: Identity,
    pub label: String,
    pub title: String,
    pub command: String,
    pub icon: Option<TransferIcon>,
}

impl Suggestion<'_> {
    pub(crate) fn offer(
        self,
        label: impl Into<String>,
        title: impl Into<String>,
        command: impl Into<String>,
    ) -> Offer {
        Offer {
            identity: self.identity(),
            label: label.into(),
            title: title.into(),
            command: command.into(),
            icon: Some(TransferIcon::Download),
        }
    }
}

impl Offer {
    pub fn automatic(&self, app: &Kawoosh) -> bool {
        self.identity.policy(app) == Policy::Auto
    }

    pub fn transfer(&self, app: &Kawoosh) -> Option<Transfer> {
        if self.identity.policy(app) == Policy::Never {
            return None;
        }
        Some(Transfer {
            label: self.label.clone(),
            help: self.title.clone(),
            icon: self.icon,
            command: self.command.clone(),
            dismiss: Some(self.identity.key.clone()),
        })
    }
}

/// A single routing table for spinner clicks and failure actions.
#[derive(Clone, Copy)]
pub(crate) enum Installer<'a> {
    Grammar,
    Server,
    Formatter,
    App,
    Extension(&'a str),
}

impl Installer<'_> {
    fn logs(self) -> String {
        match self {
            Self::Grammar => "grammar logs".into(),
            Self::Server => "lsp logs install".into(),
            Self::Formatter => "format logs".into(),
            Self::App => "update logs".into(),
            Self::Extension(target) => format!("installer logs {target}"),
        }
    }

    pub fn start(self, label: impl Into<String>, title: impl Into<String>) -> Attempt {
        Attempt {
            label: label.into(),
            title: title.into(),
            log: self.logs(),
            step: String::new(),
            percent: None,
        }
    }

    pub fn failure(self, note: Note, retry: Option<String>) -> Note {
        note.with_transfer_actions(&self.logs(), retry)
    }
}

pub(crate) struct Attempt {
    label: String,
    pub title: String,
    log: String,
    pub step: String,
    pub percent: Option<u32>,
}

impl Attempt {
    pub fn progress(&mut self, step: Option<&str>, percent: Option<u32>) {
        if let Some(step) = step {
            step.clone_into(&mut self.step);
        }
        self.percent = percent;
    }

    pub fn transfer(&self) -> Transfer {
        let help = match (self.title.is_empty(), self.step.is_empty()) {
            (true, _) => self.step.clone(),
            (_, true) => self.title.clone(),
            _ => format!("{} · {}", self.title, self.step),
        };
        Transfer {
            label: self.label.clone(),
            help,
            icon: Some(TransferIcon::Progress(self.percent)),
            command: self.log.clone(),
            dismiss: None,
        }
    }
}

pub(crate) struct Transfer {
    pub label: String,
    pub icon: Option<TransferIcon>,
    pub help: String,
    pub command: String,
    pub dismiss: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::Level;

    #[test]
    fn running_and_failed_installs_route_to_the_same_log() {
        for (installer, logs) in [
            (Installer::Grammar, "grammar logs"),
            (Installer::Server, "lsp logs install"),
            (Installer::Formatter, "format logs"),
            (Installer::App, "update logs"),
            (
                Installer::Extension("tools.install:zig"),
                "installer logs tools.install:zig",
            ),
        ] {
            let mut attempt = installer.start("Tool", "Installing");
            attempt.progress(Some("Downloading"), Some(40));
            attempt.progress(None, Some(60));
            let running = attempt.transfer();
            assert_eq!(running.help, "Installing · Downloading");
            assert_eq!(running.command, logs);
            assert!(matches!(
                running.icon,
                Some(TransferIcon::Progress(Some(60)))
            ));
            assert!(running.dismiss.is_none());
            let failure =
                installer.failure(Note::new(Level::Error, "offline"), Some("again".into()));
            assert_eq!(failure.actions[0].command, logs);
            assert_eq!(failure.actions[1].command, "again");
        }
    }
}
