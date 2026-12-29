//! A plugin supplies the work. The shell owns when to start, presents
//! the transfer and remembers dismissals exactly as for built-in tools.

use std::collections::BTreeMap;

use kawoosh_editor::{ArgKind, Args, Spec};
use kawoosh_lua::{InstallerCallback, InstallerEvent};

use crate::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::installers::{Attempt, Installer, Offer, Transfer};
use crate::notify::{Level, Note};
use crate::suggestions::{Policy, Suggestion, extension_policy};
use crate::transfer_log::TransferLog;

#[derive(Default)]
pub(crate) struct Installers {
    entries: BTreeMap<String, Entry>,
    next: u64,
}

#[derive(Default)]
struct Entry {
    published: Option<Published>,
    // Withdrawing or replacing an offer never discards work in flight.
    running: Option<Running>,
    log: TransferLog,
}

struct Published {
    offer: Offer,
    run: InstallerCallback,
    publisher: Option<String>,
    generation: u64,
    state: State,
    reloading: bool,
}

#[derive(PartialEq)]
enum State {
    Ready,
    Failed,
    Done,
}

struct Running {
    token: u64,
    attempt: Attempt,
}

fn log_name(target: &str) -> String {
    format!("*{target} logs*")
}

impl Kawoosh {
    pub(crate) fn extension_install_event(&mut self, event: InstallerEvent) {
        let jobs = &mut self.scripting.installers;
        let token = match event {
            InstallerEvent::Offer {
                target,
                label,
                title,
                version,
                run,
                publisher,
            } => {
                if self
                    .ed
                    .settings
                    .extension_installer(extension_policy(&target))
                    .is_none()
                {
                    return;
                }
                // A Lua tail call can elide the publishing init.lua frame.
                let publisher = publisher.or_else(|| {
                    if self.config.loading == Some(kawoosh_editor::Layer::User) {
                        self.config.init.as_ref().map(|p| p.display().to_string())
                    } else {
                        None
                    }
                });
                let entry = jobs.entries.entry(target.clone()).or_default();
                // Repeated settings/focus hooks must not restart a completed or failed job.
                let mut offer = Suggestion::Extension(&target, &version).offer(label, title, "");
                if let Some(old) = &mut entry.published
                    && old.offer.identity.key == offer.identity.key
                {
                    old.reloading = false;
                    old.publisher = publisher;
                    // Keep the original callback and cwd for Retry once started.
                    if old.state == State::Ready
                        && entry
                            .running
                            .as_ref()
                            .is_none_or(|run| run.token != old.generation)
                    {
                        old.run = run;
                        old.offer.label = offer.label;
                        old.offer.title = offer.title;
                    }
                } else {
                    jobs.next += 1;
                    offer.command = format!("installer run {target} {}", jobs.next);
                    entry.published = Some(Published {
                        offer,
                        run,
                        publisher,
                        generation: jobs.next,
                        state: State::Ready,
                        reloading: false,
                    });
                }
                return;
            }
            InstallerEvent::Withdraw(target) => {
                if let Some(entry) = jobs.entries.get_mut(&target) {
                    entry.published = None;
                }
                return;
            }
            InstallerEvent::Log(token, _)
            | InstallerEvent::Progress(token, ..)
            | InstallerEvent::Finish(token, _) => token,
        };
        // Late output or a second finish from an older attempt is harmless.
        let Some((target, entry)) = jobs
            .entries
            .iter_mut()
            .find(|(_, e)| e.running.as_ref().is_some_and(|r| r.token == token))
        else {
            return;
        };
        match event {
            InstallerEvent::Log(_, text) => entry.log.push(&text),
            InstallerEvent::Progress(_, percent, step) => {
                let run = &mut entry.running.as_mut().unwrap().attempt;
                run.progress(step.as_deref(), percent);
                let text = match percent {
                    Some(n) if run.step.is_empty() => format!("{n}%"),
                    Some(n) => format!("{} {n}%", run.step),
                    None => run.step.clone(),
                };
                if !text.is_empty() {
                    entry.log.progress(&run.step, &text);
                }
            }
            InstallerEvent::Finish(_, error) => {
                let run = entry.running.take().unwrap();
                let offer = entry
                    .published
                    .as_mut()
                    .filter(|o| o.generation == run.token);
                if let Some(why) = error {
                    entry.log.push(&format!("Failed: {why}"));
                    let note =
                        Note::new(Level::Error, format!("{} failed. {why}", run.attempt.title))
                            .source(target.clone());
                    let retry = offer.map(|published| {
                        published.state = State::Failed;
                        published.offer.command.clone()
                    });
                    let note = Installer::Extension(target).failure(note, retry);
                    self.notify_with(note);
                } else {
                    entry.log.push("Finished");
                    if let Some(offer) = offer {
                        offer.state = State::Done;
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    fn start_extension_install(&mut self, target: &str, expected: Option<u64>) {
        let Some(rt) = self.scripting.rt.clone() else {
            return;
        };
        if self
            .ed
            .settings
            .extension_installer(extension_policy(target))
            .is_none()
        {
            return;
        }
        let hidden = self.transfer_policy(extension_policy(target)) == Policy::Never;
        let jobs = &mut self.scripting.installers;
        let Some(entry) = jobs.entries.get_mut(target) else {
            return;
        };
        let Some(published) = &mut entry.published else {
            return;
        };
        if entry.running.is_some()
            || published.reloading
            || published.state == State::Done
            || (expected.is_some() && hidden && published.state == State::Ready)
            || expected.is_some_and(|generation| generation != published.generation)
        {
            return;
        }
        jobs.next += 1;
        let token = jobs.next;
        published.generation = token;
        let offer = &mut published.offer;
        offer.command = format!("installer run {target} {token}");
        entry.log.push(&offer.title);
        entry.running = Some(Running {
            token,
            attempt: Installer::Extension(target).start(&offer.label, &offer.title),
        });
        let run = published.run.clone();
        rt.publish(&self.ed, self.focused_view());
        rt.start_installer(run, token);
        self.drain_lua();
    }

    pub(crate) fn sync_extension_installs(&mut self) {
        let jobs = &self.scripting.installers;
        if jobs.entries.is_empty() {
            return;
        }
        let auto: Vec<_> = jobs
            .entries
            .iter()
            .filter_map(|(target, entry)| {
                let published = entry.published.as_ref()?;
                (entry.running.is_none()
                    && published.state == State::Ready
                    && published.offer.automatic(self))
                .then(|| (target.clone(), published.generation))
            })
            .collect();
        for (target, generation) in auto {
            // Earlier callbacks can change the policy, dismiss a sibling
            // or withdraw it. Revalidate after their messages have drained.
            if let Some(published) = self
                .scripting
                .installers
                .entries
                .get(&target)
                .and_then(|entry| entry.published.as_ref())
                && published.state == State::Ready
                && published.offer.automatic(self)
            {
                self.start_extension_install(&target, Some(generation));
            }
        }
        let dirty: Vec<_> = self
            .scripting
            .installers
            .entries
            .iter_mut()
            .filter_map(|(target, entry)| entry.log.take_dirty().then(|| target.clone()))
            .collect();
        for target in dirty {
            self.refresh_live_log(&log_name(&target), |k| {
                k.scripting.installers.entries[&target].log.render()
            });
        }
    }

    // Keep the prior attempt until init.lua has had a chance to republish
    // it. An unrelated save must not run a completed or failed job again.
    pub(crate) fn begin_extension_reload(&mut self, source: &str) {
        for entry in self.scripting.installers.entries.values_mut() {
            if let Some(offer) = &mut entry.published {
                offer.reloading = offer.publisher.as_deref() == Some(source);
            }
        }
    }

    pub(crate) fn finish_extension_reload(&mut self) {
        for (target, entry) in &mut self.scripting.installers.entries {
            if entry
                .published
                .as_ref()
                .is_some_and(|offer| offer.reloading)
                || self
                    .ed
                    .settings
                    .extension_installer(extension_policy(target))
                    .is_none()
            {
                entry.published = None;
            }
        }
    }

    pub(crate) fn extension_transfers(&self) -> impl Iterator<Item = (&str, &str, Transfer)> {
        self.scripting
            .installers
            .entries
            .iter()
            .filter_map(|(target, entry)| {
                let transfer = if let Some(run) = &entry.running {
                    run.attempt.transfer()
                } else {
                    let published = entry.published.as_ref()?;
                    if published.state == State::Done {
                        return None;
                    }
                    published.offer.transfer(self)?
                };
                Some((extension_policy(target), target.as_str(), transfer))
            })
    }
}

pub fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("installer run")
                .args(Args::new(&[ArgKind::Text, ArgKind::Text]))
                .doc("start or retry an extension installer by PATH or PATH:ID"),
            |k, ctx| {
                if let Some(target) = ctx.arg(0) {
                    match ctx.arg(1) {
                        None => k.start_extension_install(target, None),
                        Some(token) => {
                            if let Ok(token) = token.parse() {
                                k.start_extension_install(target, Some(token));
                            }
                        }
                    }
                }
            },
        ),
        cmd(
            Spec::new("installer logs")
                .args(Args::new(&[ArgKind::Text]))
                .doc("open the live install log for PATH or PATH:ID"),
            |k, ctx| {
                if let Some(target) = ctx.arg(0)
                    && let Some(entry) = k.scripting.installers.entries.get(target)
                {
                    k.show_live_log(&log_name(target), &entry.log.render());
                }
            },
        ),
    ]
}
