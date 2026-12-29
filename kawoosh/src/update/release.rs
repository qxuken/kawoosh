//! Release discovery and download shared by the desktop packages.
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use kawoosh_editor::{Layer, Settings};
use kawoosh_systems::spawn;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[cfg(target_os = "linux")]
use super::linux as platform;
#[cfg(target_os = "macos")]
use super::macos as platform;
#[cfg(unix)]
use super::unix::Staged;
#[cfg(windows)]
use super::windows as platform;
use super::{ReleaseStatus, update_note};
use crate::Kawoosh;
use crate::installers::Installer;
use crate::notify::{Level, Note, Show};
use crate::perf::bytes;
use crate::suggestions::{Policy, Suggestion};

#[derive(Default)]
pub(super) struct ReleaseUpdate {
    job: Option<Job>,
    #[cfg(unix)]
    pub(super) staged: Option<Staged>,
}

/// Both automatic and manual checks can stage an update. Only a command
/// restores a dismissed relaunch or asks for an "up to date" reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Metadata,
    Automatic,
    Manual,
}

impl Check {
    // The worker learns the version after the feed request. Use the same
    // Memory key as the title bar, with the choices at check time.
    fn downloads(self, version: &Version, dismissed: &std::collections::HashSet<String>) -> bool {
        match self {
            Self::Manual => true,
            Self::Metadata => false,
            Self::Automatic => !Suggestion::AppUpdate(&version.to_string())
                .identity()
                .dismissed(dismissed),
        }
    }
}

struct Job {
    check: Check,
    events: Receiver<Event>,
    // Dropping the sender stops curl, including during application teardown.
    cancel: Sender<()>,
}

impl Job {
    fn channel(check: Check) -> (Self, Sender<Event>, Receiver<()>) {
        let (send, events) = mpsc::channel();
        let (cancel, stop) = mpsc::channel();
        (
            Self {
                check,
                events,
                cancel,
            },
            send,
            stop,
        )
    }
}

enum Event {
    Download(String, Option<u32>),
    Phase(String),
    Finished(Result<Outcome>),
}

enum Outcome {
    Current,
    NoRelease,
    Available(Version),
    #[cfg(unix)]
    Staged(Staged),
    #[cfg(windows)]
    Ready,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: Option<u64>,
    browser_download_url: String,
}

impl Kawoosh {
    /// Startup follows `update.download`. An explicit `:update` can always
    /// request a download. Applying a staged release still takes `:relaunch`.
    pub fn check_release(&mut self, manual: bool) {
        // A file-only restore can select a tab before the first frame.
        // Resolve that project's suppression before starting any network IO.
        if !manual {
            self.sync_cwd();
        }
        let check_kind = if manual {
            Check::Manual
        } else {
            match self.transfer_policy("update.download") {
                Policy::Never => return,
                Policy::Ask => Check::Metadata,
                Policy::Auto => Check::Automatic,
            }
        };
        if self.refresh_offer(manual) {
            if manual {
                self.update_reply("A Kawoosh update is ready. Run :relaunch.");
            }
            return;
        }
        if let Some(job) = &mut self.update.release.job {
            if !manual {
                return;
            }
            if job.check != Check::Metadata {
                job.check = Check::Manual;
                self.update_reply("A Kawoosh update is already in progress");
                return;
            }
            // Supersede a metadata-only startup check. A manual request
            // uses the current feed and must continue through download.
            self.update.release.job = None;
        }
        if manual {
            self.clear_update_notice();
            self.update.status = None;
        }
        let url = release_url(&self.ed.settings);
        if url.is_empty() {
            if manual {
                self.update_unavailable("Release updates are disabled in your settings");
            }
            return;
        }
        let Some((app, suffix)) = self
            .update
            .exe
            .as_deref()
            .and_then(platform::install_dir)
            .zip(asset_suffix())
        else {
            if manual {
                self.update_unavailable("Install a Kawoosh release package to use :update");
            }
            return;
        };
        let app = app.to_owned();
        let url = url.to_owned();
        let (job, send, stop) = Job::channel(check_kind);
        let download = check_kind != Check::Metadata;
        let dismissed = self.dismissed_downloads.clone();
        let wake = self.wake.named("update");
        std::thread::spawn(move || {
            let report = |event| {
                let _ = send.send(event);
                wake.wake();
            };
            let allowed = |version: &Version| check_kind.downloads(version, &dismissed);
            let result = check(&app, &url, suffix, allowed, &stop, &report);
            report(Event::Finished(result));
        });
        self.update.release.job = Some(job);
        self.update.log.push("Checking for updates…");
        if manual {
            self.update_reply("Checking for a Kawoosh update…");
        }
        if download {
            self.release_progress("Checking for updates", None);
        }
    }

    /// Keep the synchronous reply to `kawoosh ex update` separate from the GUI.
    fn update_reply(&mut self, text: &str) {
        if let Some(reply) = self.command_reply.take() {
            let _ = reply.send(text.to_owned());
        }
    }

    fn update_unavailable(&mut self, text: &str) {
        self.update_reply(text);
        self.release_notice(update_note(Level::Info, text), true);
    }

    pub(crate) fn stop_release(&mut self) {
        self.update.status = None;
        if let Some(job) = self.update.release.job.take() {
            drop(job.cancel);
            // Let the worker reap curl and drop its temporary files. Once
            // staging has begun, allow the platform to finish (e.g. detach a DMG).
            let until = Instant::now() + Duration::from_secs(10);
            while job
                .events
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .is_ok()
            {}
        }
    }

    fn release_progress(&mut self, title: &str, percent: Option<u32>) {
        if !matches!(self.update.status, Some(ReleaseStatus::Progress(_))) {
            self.update.status = Some(ReleaseStatus::Progress(Installer::App.start("Update", "")));
        }
        if let Some(ReleaseStatus::Progress(attempt)) = &mut self.update.status {
            attempt.progress(Some(title), percent);
        }
    }

    fn release_notice(&mut self, note: Note, show: bool) {
        if show {
            self.update.notice = Some(self.notify_update(note));
        } else {
            self.update.log.push(&note.text);
        }
    }

    pub(super) fn sync_release(&mut self) {
        let (check, result) = loop {
            let Some(job) = &self.update.release.job else {
                return;
            };
            match job.events.try_recv() {
                Ok(Event::Download(title, percentage)) => {
                    let line = match percentage {
                        Some(pct) => format!("{title} · {pct}%"),
                        None => title.clone(),
                    };
                    self.update.log.progress("download", &line);
                    self.release_progress(&title, percentage);
                }
                Ok(Event::Phase(title)) => {
                    self.update.log.push(&title);
                    self.release_progress(&title, None);
                }
                Ok(Event::Finished(result)) => break (job.check, result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    break (job.check, Err(anyhow::anyhow!("update check stopped")));
                }
            }
        };
        self.update.status = None;
        self.update.release.job = None;
        // An external installer can finish while the feed request is in flight.
        if self.refresh_offer(false) {
            return;
        }
        match result {
            #[cfg(unix)]
            Ok(Outcome::Staged(staged)) => {
                self.update.release.staged = Some(staged);
                self.update_seen();
            }
            #[cfg(windows)]
            Ok(Outcome::Ready) => self.update_seen(),
            // An explicit command may have joined an automatic check
            // whose worker skipped a dismissed release.
            Ok(Outcome::Available(_)) if check == Check::Manual => self.check_release(true),
            Ok(Outcome::Available(version)) => {
                let hint = format!("Download Kawoosh {version} · :update");
                self.notify_update(update_note(Level::Info, &hint).show(Show::Log));
                self.update.status = Some(ReleaseStatus::Available(
                    Suggestion::AppUpdate(&version.to_string()).offer("Update", hint, "update"),
                ));
            }
            Ok(Outcome::NoRelease) => self.release_notice(
                update_note(Level::Info, "No release found at the update URL (HTTP 404)"),
                check == Check::Manual,
            ),
            Ok(Outcome::Current) => self.release_notice(
                update_note(Level::Info, "Kawoosh is up to date"),
                check == Check::Manual,
            ),
            Err(error) => self.release_notice(
                Installer::App.failure(
                    update_note(Level::Error, format!("Kawoosh update failed. {error:#}")),
                    Some("update".into()),
                ),
                check != Check::Metadata,
            ),
        }
    }
}

fn release_url(settings: &Settings) -> &str {
    [Layer::User, Layer::Default]
        .into_iter()
        .find_map(|layer| settings.layer_value(layer, "update.url"))
        .and_then(|setting| setting.as_str())
        .unwrap_or_default()
        .trim()
}

fn asset_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("macos-arm64.dmg"),
        ("windows", "x86_64") => Some("windows-x64-setup.exe"),
        ("linux", "x86_64") => Some("linux-x64.tar.gz"),
        ("linux", "aarch64") => Some("linux-arm64.tar.gz"),
        _ => None,
    }
}

fn check(
    app: &Path,
    url: &str,
    suffix: &str,
    download: impl FnOnce(&Version) -> bool,
    stop: &Receiver<()>,
    report: &impl Fn(Event),
) -> Result<Outcome> {
    require_https(url)?;
    #[cfg(target_os = "macos")]
    let team = platform::installed_team(app)?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let mut command = curl(30)?;
    command.args([
        "-H",
        "Accept: application/vnd.github+json",
        "--write-out",
        "\n%{http_code}",
        "--url",
        url,
    ]);
    let response = transfer(command, None, stop, |_| {})?;
    if !response.status.success() && response.stdout == b"\n404" {
        return Ok(Outcome::NoRelease);
    }
    let response = checked(response)?;
    let body = response
        .strip_suffix(b"\n200")
        .context("Unexpected release metadata response")?;
    let release: Release = serde_json::from_slice(body)?;
    let Some((version, asset)) = newer_release(&release, &current, suffix)? else {
        return Ok(Outcome::Current);
    };
    if !download(&version) {
        return Ok(Outcome::Available(version));
    }

    let work = tempfile::tempdir()?;
    let payload = work.path().join(&asset.name);
    download_asset(asset, &payload, &version, stop, report)?;
    ensure!(
        matches!(stop.try_recv(), Err(TryRecvError::Empty)),
        "Update cancelled"
    );
    report(Event::Phase(format!("Preparing Kawoosh {version}")));
    #[cfg(target_os = "macos")]
    return platform::stage(app, &team, version, &payload).map(Outcome::Staged);
    #[cfg(target_os = "linux")]
    return platform::stage(app, version, &payload).map(Outcome::Staged);
    #[cfg(windows)]
    {
        platform::stage(app, &payload)?;
        Ok(Outcome::Ready)
    }
}

fn newer_release<'a>(
    release: &'a Release,
    current: &Version,
    suffix: &str,
) -> Result<Option<(Version, &'a Asset)>> {
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .context("Release tag must start with v")?,
    )?;
    if !version.pre.is_empty() || !version.cmp_precedence(current).is_gt() {
        return Ok(None);
    }
    let name = format!("Kawoosh-{version}-{suffix}");
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .with_context(|| format!("The latest release has no {suffix} asset"))?;
    Ok(Some((version, asset)))
}

fn require_https(url: &str) -> Result<()> {
    let authority = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    ensure!(
        authority.is_some_and(|host| !host.is_empty() && !host.contains('@'))
            && !url
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\'),
        "Release URLs must use HTTPS without embedded credentials"
    );
    Ok(())
}

fn curl(timeout: u32) -> Result<Command> {
    #[cfg(unix)]
    let mut cmd = Command::new("/usr/bin/curl");
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let system_root =
            std::env::var_os("SystemRoot").context("Windows system directory is missing")?;
        let mut cmd = Command::new(std::path::PathBuf::from(system_root).join("System32/curl.exe"));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    };
    #[cfg(target_os = "macos")]
    cmd.env("CURL_SSL_BACKEND", "securetransport");
    cmd.args([
        "-q",
        "-fsSL",
        "--globoff",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "20",
        "--max-time",
        &timeout.to_string(),
    ]);
    Ok(cmd)
}

pub(super) fn checked(output: Output) -> Result<Vec<u8>> {
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        ensure!(!message.is_empty(), "Command failed with {}", output.status);
        anyhow::bail!("{message}");
    }
    Ok(output.stdout)
}

/// Curl writes directly to a file. Use the open handle for live sizes
/// (directory entries can lag behind writes on Windows). Only metadata
/// comes back in memory. File-backed stderr never blocks the child.
fn transfer(
    mut command: Command,
    destination: Option<&Path>,
    stop: &Receiver<()>,
    mut progress: impl FnMut(u64),
) -> Result<Output> {
    let mut out = match destination {
        Some(path) => File::create(path)?,
        None => tempfile::tempfile()?,
    };
    let mut err = tempfile::tempfile()?;
    let mut child = spawn::spawn(
        command
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(err.try_clone()?),
    )?;
    let mut received = 0;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if !matches!(
            stop.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ) {
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("Update cancelled");
        }
        if destination.is_some()
            && let Ok(meta) = out.metadata()
            && meta.len() != received
        {
            received = meta.len();
            progress(received);
        }
    };
    let mut stdout = Vec::new();
    if destination.is_none() {
        out.rewind()?;
        out.read_to_end(&mut stdout)?;
    }
    let mut stderr = Vec::new();
    err.rewind()?;
    err.read_to_end(&mut stderr)?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn download_progress(version: &Version, received: u64, size: Option<u64>) -> Event {
    let title = format!("Downloading Kawoosh {version}");
    match size {
        Some(total) if total > 0 && received <= total => {
            let pct = received.saturating_mul(100) / total;
            Event::Download(
                format!("{title} · {} / {}", bytes(received), bytes(total)),
                Some(pct as u32),
            )
        }
        _ => Event::Download(format!("{title} · {}", bytes(received)), None),
    }
}

fn download_asset(
    asset: &Asset,
    destination: &Path,
    version: &Version,
    stop: &Receiver<()>,
    report: &impl Fn(Event),
) -> Result<()> {
    require_https(&asset.browser_download_url)?;
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("The release metadata did not supply a valid SHA-256 digest")?;
    let mut command = curl(600)?;
    command.args([
        "--max-filesize",
        "1073741824",
        "--url",
        &asset.browser_download_url,
    ]);
    report(download_progress(version, 0, asset.size));
    checked(transfer(command, Some(destination), stop, |received| {
        report(download_progress(version, received, asset.size));
    })?)?;
    report(Event::Phase(format!("Verifying Kawoosh {version}")));
    let mut hash = Sha256::new();
    let mut file = BufReader::new(File::open(destination)?);
    loop {
        let bytes = file.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        hash.update(bytes);
        let len = bytes.len();
        file.consume(len);
    }
    let actual: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        actual.eq_ignore_ascii_case(digest),
        "Download checksum does not match the release"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use kawoosh_editor::Setting;

    fn start_job(k: &mut Kawoosh, check: Check) -> Sender<Event> {
        let (job, send, _) = Job::channel(check);
        k.update.release.job = Some(job);
        send
    }

    #[cfg(unix)]
    #[test]
    fn a_transfer_reports_written_bytes_and_cancels_an_unfinished_child() {
        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("asset");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'abc'; exec sleep 5"]);
        let (cancel, stop) = mpsc::channel();
        let mut sizes = Vec::new();
        let error = transfer(command, Some(&payload), &stop, |n| {
            sizes.push(n);
            cancel.send(()).unwrap();
        })
        .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        assert_eq!(sizes, [3]);
        assert_eq!(std::fs::read(payload).unwrap(), b"abc");
    }

    #[cfg(unix)]
    #[test]
    fn metadata_and_command_errors_are_read_from_the_beginning() {
        let (_cancel, stop) = mpsc::channel();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'feed'; printf 'failed' >&2; exit 1"]);
        let output = transfer(command, None, &stop, |_| {}).unwrap();
        assert_eq!(output.stdout, b"feed");
        assert_eq!(checked(output).unwrap_err().to_string(), "failed");
    }

    #[test]
    fn a_late_startup_result_does_not_offer_download_over_relaunch() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Kawoosh");
        let staged = super::super::staged_of(&app);
        let mut k = Kawoosh::new("x", "");
        k.update.exe = Some(app.join("kawoosh"));
        let send = start_job(&mut k, Check::Metadata);
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join(super::super::READY), "1.0.0").unwrap();
        k.update_seen();
        send.send(Event::Finished(Ok(Outcome::Available(Version::new(
            1, 0, 0,
        )))))
        .unwrap();
        k.sync_release();
        assert!(k.update.relaunch.is_some());
        assert!(k.notes.shown.is_empty(), "{:?}", k.notes.shown);
    }

    #[test]
    fn a_manual_command_during_startup_respects_current_settings_and_replies() {
        let mut k = Kawoosh::new("x", "");
        let _send = start_job(&mut k, Check::Metadata);
        k.ed.settings
            .set(Layer::User, "update.url", Setting::Str(String::new()));
        let (reply, result) = crossbeam_channel::bounded(1);
        k.command_reply = Some(reply);
        k.run_line("update");
        assert!(result.try_recv().unwrap().contains("disabled"));
        assert!(k.update.release.job.is_none());
        assert!(k.notes.progress.is_empty());
    }

    #[test]
    fn automatic_download_skips_only_the_dismissed_release() {
        let dismissed = std::collections::HashSet::from(["app:1.2.3".to_owned()]);
        let hidden = Version::new(1, 2, 3);
        let next = Version::new(1, 2, 4);
        assert!(!Check::Automatic.downloads(&hidden, &dismissed));
        assert!(Check::Manual.downloads(&hidden, &dismissed));
        assert!(Check::Automatic.downloads(&next, &dismissed));
        assert!(!Check::Metadata.downloads(&next, &dismissed));
    }

    #[test]
    fn a_manual_command_joins_an_automatic_download_in_progress() {
        let mut k = Kawoosh::new("x", "");
        let send = start_job(&mut k, Check::Automatic);
        let (reply, result) = crossbeam_channel::bounded(1);
        k.command_reply = Some(reply);
        k.run_line("update");
        assert!(result.try_recv().unwrap().contains("already in progress"));
        send.send(Event::Finished(Ok(Outcome::Current))).unwrap();
        k.sync_release();
        assert!(k.notes.shown[0].text.contains("up to date"));
    }

    #[test]
    fn startup_offers_a_dismissible_download_in_the_title_bar() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("state.db");
        let mut k = Kawoosh::new("x", "");
        k.open_store(Some(&db));
        k.ed.settings
            .set(Layer::User, "update.download", Setting::Str("ask".into()));
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, Check::Metadata);
        send.send(Event::Finished(Ok(Outcome::Available(Version::new(
            1, 2, 3,
        )))))
        .unwrap();
        h.frame(&mut k);
        assert!(k.notes.progress.is_empty());
        let download = h.rect("download update").unwrap();
        assert!(download.x > 450. && download.y < k.title_h, "{download:?}");
        assert!(k.notes.shown.is_empty());
        let close = h.rect("dismiss").unwrap();
        h.click(&mut k, close.x + close.w / 2., close.y + close.h / 2.);
        assert!(h.rect("download update").is_none());
        assert!(k.update.release.job.is_none());
        let key = kawoosh_systems::store::MomentKey::new(crate::suggestions::KIND, "app:1.2.3", "");
        assert!(k.store.as_ref().unwrap().moment(&key).is_some());
        drop(k);
        let mut k = Kawoosh::new("x", "");
        k.open_store(Some(&db));
        k.ed.settings
            .set(Layer::User, "update.download", Setting::Str("ask".into()));
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, Check::Metadata);
        send.send(Event::Finished(Ok(Outcome::Available(Version::new(
            1, 2, 3,
        )))))
        .unwrap();
        h.frame(&mut k);
        assert!(
            h.rect("download update").is_none(),
            "same release stays dismissed"
        );
        k.run_line("memory dismissed");
        h.frame(&mut k);
        assert!(
            k.memory_pane
                .rows()
                .iter()
                .any(|row| row.key() == Some(&key))
        );
        k.run_line("memory filter kind:dismissed app:1.2.3");
        h.frame(&mut k);
        assert_eq!(k.memory_pane.rows().len(), 1);
        h.press(&mut k, "<CR>x");
        h.frame(&mut k);
        assert!(k.store.as_ref().unwrap().moment(&key).is_none());
        assert!(h.rect("download update").is_some());
        k.ed.settings
            .set(Layer::User, "update.url", Setting::Str(String::new()));
        h.click(
            &mut k,
            download.x + download.w / 2.,
            download.y + download.h / 2.,
        );
        h.frame(&mut k);
        assert!(h.rect("download update").is_none());
        assert_eq!(k.notes.shown.len(), 1);
        assert!(k.notes.shown[0].text.contains("disabled"));
        assert_eq!(h.warnings(), Vec::<String>::new());
    }

    #[test]
    fn download_progress_is_one_live_ring_in_the_title_bar() {
        let mut k = Kawoosh::new("x", "");
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, Check::Manual);
        let version = Version::new(1, 2, 3);
        let mb = 1024 * 1024;
        for n in [1, 20] {
            send.send(download_progress(&version, n * mb, Some(80 * mb)))
                .unwrap();
        }
        h.frame(&mut k);
        assert!(k.notes.progress.is_empty());
        let ring = h.rect("update progress").unwrap();
        assert!(ring.x > 450. && ring.y < k.title_h);
        let tree = h.core.access_tree();
        let progress = tree
            .nodes
            .iter()
            .find(|n| n.role == kui_native::Role::Progress)
            .unwrap();
        assert_eq!(progress.number, Some(25.));
        assert!(
            progress
                .name
                .as_deref()
                .unwrap()
                .contains("20.0 MB / 80.0 MB")
        );

        h.click(&mut k, ring.x + ring.w - 11., ring.y + ring.h / 2.);
        let view = k.focused_view().unwrap();
        let log = k.ed.buffer_of(view);
        assert!(log.read_only);
        assert_eq!(log.name, "*update logs*");
        let text = log.text();
        assert!(text.contains("25%"), "{text}");
        assert_eq!(text.matches("Downloading").count(), 1);
        send.send(Event::Phase("Verifying Kawoosh 1.2.3".into()))
            .unwrap();
        h.frame(&mut k);
        assert_eq!(h.rect("update progress").unwrap().w, ring.w);
        assert!(
            h.key_named("Verifying Kawoosh 1.2.3 · Open live log")
                .is_some()
        );
        assert!(
            k.ed.buffer_of(view)
                .text()
                .contains("Verifying Kawoosh 1.2.3")
        );
        assert!(h.rect("bar").is_none());
        send.send(Event::Finished(Err(anyhow::anyhow!("checksum mismatch"))))
            .unwrap();
        h.frame(&mut k);
        assert!(k.notes.progress.is_empty());
        assert!(
            h.corner_texts()
                .iter()
                .any(|t| t.contains("checksum mismatch"))
        );
        assert!(h.rect("update progress").is_none());
        assert!(k.ed.buffer_of(view).text().contains("checksum mismatch"));
        assert_eq!(k.notes.log.len(), 1);
        assert_eq!(h.warnings(), Vec::<String>::new());
    }

    #[test]
    fn failed_downloads_offer_the_log_and_failed_metadata_checks_stay_quiet() {
        for check in [Check::Metadata, Check::Automatic, Check::Manual] {
            let mut k = Kawoosh::new("x", "");
            let mut h = Harness::new(900., 500.);
            let send = start_job(&mut k, check);
            send.send(Event::Finished(Err(anyhow::anyhow!("feed unavailable"))))
                .unwrap();
            h.frame(&mut k);
            assert!(k.update.log.render().contains("feed unavailable"));
            if check == Check::Metadata {
                assert!(k.notes.shown.is_empty());
                continue;
            }
            assert!(!k.notes.shown[0].waits());
            let r = h
                .core
                .nodes()
                .into_iter()
                .find(|n| n.text.as_deref() == Some("Open log"))
                .unwrap()
                .rect;
            h.click(&mut k, r.x + r.w / 2., r.y + r.h / 2.);
            let log = k.ed.buffer_of(k.focused_view().unwrap());
            assert_eq!(log.name, "*update logs*");
            assert!(log.read_only && log.text().contains("feed unavailable"));
            assert!(k.notes.shown.is_empty());
        }
    }

    #[test]
    fn retry_uses_the_current_update_settings() {
        let mut k = Kawoosh::new("x", "");
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, Check::Manual);
        send.send(Event::Finished(Err(anyhow::anyhow!("offline"))))
            .unwrap();
        h.frame(&mut k);
        k.ed.settings
            .set(Layer::User, "update.url", Setting::Str(String::new()));
        let r = h
            .core
            .nodes()
            .into_iter()
            .find(|n| n.text.as_deref() == Some("Retry"))
            .expect("retry action")
            .rect;
        h.click(&mut k, r.x + r.w / 2., r.y + r.h / 2.);
        h.frame(&mut k);
        assert_eq!(k.notes.shown.len(), 1);
        assert!(k.notes.shown[0].text.contains("disabled"));
    }

    #[test]
    fn missing_or_inconsistent_sizes_show_bytes_without_a_percentage() {
        for size in [None, Some(0), Some(512)] {
            let Event::Download(title, None) =
                download_progress(&Version::new(1, 2, 3), 1024, size)
            else {
                panic!("no reliable total");
            };
            assert!(title.contains("1 KB"));
        }
    }

    #[test]
    fn a_missing_release_does_not_claim_the_install_is_current() {
        let mut k = Kawoosh::new("x", "");
        let send = start_job(&mut k, Check::Manual);
        send.send(Event::Finished(Ok(Outcome::NoRelease))).unwrap();
        k.sync_release();
        assert!(k.notes.shown[0].text.contains("404"));
    }

    #[test]
    fn only_manual_checks_announce_that_kawoosh_is_current() {
        for check in [Check::Metadata, Check::Automatic, Check::Manual] {
            let mut k = Kawoosh::new("x", "");
            let send = start_job(&mut k, check);
            send.send(Event::Finished(Ok(Outcome::Current))).unwrap();
            k.sync_release();
            assert_eq!(k.notes.shown.len(), usize::from(check == Check::Manual));
            assert!(k.update.release.job.is_none());
        }
    }

    #[test]
    fn startup_checks_require_personal_opt_in_and_manual_updates_still_work() {
        if asset_suffix().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let exe = {
            for name in ["kawoosh.com", "kawoosh-update.exe"] {
                std::fs::write(dir.path().join(name), "").unwrap();
            }
            dir.path().join("kawoosh.exe")
        };
        #[cfg(target_os = "macos")]
        let exe = dir.path().join("Kawoosh.app/Contents/MacOS/kawoosh");
        #[cfg(target_os = "linux")]
        let exe = {
            let prefix = dir.path().join("Kawoosh");
            std::fs::create_dir(&prefix).unwrap();
            std::fs::write(prefix.join(".kawoosh-release"), env!("CARGO_PKG_VERSION")).unwrap();
            prefix.join("bin/kawoosh")
        };
        let mut k = Kawoosh::new("x", "");
        k.update.exe = Some(exe);
        // The worker rejects this URL before making a request.
        k.ed.settings.set(
            Layer::User,
            "update.url",
            Setting::Str("http://example.invalid/latest".into()),
        );

        k.check_release(false);
        assert!(k.update.release.job.is_none());
        for policy in ["ask", "auto"] {
            k.ed.settings.set(
                Layer::Project,
                "update.download",
                Setting::Str(policy.into()),
            );
            k.check_release(false);
            assert!(k.update.release.job.is_none());
        }
        k.ed.settings
            .set(Layer::User, "update.download", Setting::Str("ask".into()));
        k.check_release(false);
        assert_eq!(
            k.update.release.job.as_ref().unwrap().check,
            Check::Metadata
        );
        assert!(k.update.status.is_none());
        k.stop_release();

        k.ed.settings.set(
            Layer::Session,
            "update.download",
            Setting::Str("auto".into()),
        );
        let (reply, result) = crossbeam_channel::bounded(1);
        k.command_reply = Some(reply);
        k.check_release(false);
        assert_eq!(
            k.update.release.job.as_ref().unwrap().check,
            Check::Automatic
        );
        assert!(matches!(k.update.status, Some(ReleaseStatus::Progress(..))));
        assert!(result.try_recv().is_err() && k.command_reply.is_some());
        k.stop_release();

        k.ed.settings.set(
            Layer::Project,
            "update.download",
            Setting::Str("never".into()),
        );
        k.check_release(false);
        assert!(k.update.release.job.is_none());
        k.run_line("update");
        assert_eq!(k.update.release.job.as_ref().unwrap().check, Check::Manual);
        assert!(result.try_recv().unwrap().contains("Checking"));
        assert!(
            matches!(&k.update.status, Some(ReleaseStatus::Progress(attempt)) if attempt.step == "Checking for updates" && attempt.percent.is_none())
        );
        k.stop_release();
    }

    #[test]
    fn an_automatic_download_waits_for_relaunch_and_respects_dismissal() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Kawoosh");
        std::fs::create_dir(&app).unwrap();
        let exe = app.join("kawoosh");
        std::fs::write(&exe, "old").unwrap();
        let mut k = Kawoosh::new("x", "");
        k.update.started = super::super::stamp(&exe);
        k.update.exe = Some(exe.clone());
        k.ed.settings
            .set(Layer::User, "update.download", Setting::Str("auto".into()));
        let send = start_job(&mut k, Check::Automatic);
        #[cfg(unix)]
        let outcome = Outcome::Staged(Staged::new(&app, Version::new(1, 2, 3)).unwrap());
        #[cfg(windows)]
        let outcome = {
            let staged = super::super::staged_of(&app);
            std::fs::create_dir(&staged).unwrap();
            std::fs::write(staged.join(super::super::READY), "1.2.3").unwrap();
            Outcome::Ready
        };
        send.send(Event::Finished(Ok(outcome))).unwrap();
        k.sync_release();
        assert!(k.update.relaunch.as_deref().unwrap().contains("1.2.3"));
        assert_eq!(std::fs::read_to_string(exe).unwrap(), "old");
        assert!(!k.quit);

        let key = k.update.relaunch_key.clone();
        k.dismiss_download(key.clone());
        k.check_release(false);
        assert!(k.dismissed_downloads.contains(&key));
        assert!(k.update.release.job.is_none());
        k.run_line("update");
        assert!(!k.dismissed_downloads.contains(&key));
        assert!(!k.quit);
    }

    #[test]
    fn only_personal_settings_can_change_the_feed() {
        let mut settings = Settings::default();
        let default = release_url(&settings).to_owned();
        assert!(default.starts_with("https://api.github.com/"));
        for layer in [Layer::Project, Layer::Session] {
            settings.set(
                layer,
                "update.url",
                Setting::Str("https://other.example".into()),
            );
            assert_eq!(release_url(&settings), default);
        }
        settings.set(
            Layer::User,
            "update.url",
            Setting::Str(" https://mirror.example/latest ".into()),
        );
        assert_eq!(release_url(&settings), "https://mirror.example/latest");
        settings.set(Layer::User, "update.url", Setting::Str(String::new()));
        assert!(release_url(&settings).is_empty());
    }

    #[test]
    fn selects_each_platform_asset_from_the_configured_feed() {
        let current = Version::parse("0.0.9").unwrap();
        let mut release = Release {
            tag_name: "v0.0.10".into(),
            draft: false,
            prerelease: false,
            assets: vec![],
        };
        for suffix in [
            "macos-arm64.dmg",
            "windows-x64-setup.exe",
            "linux-x64.tar.gz",
            "linux-arm64.tar.gz",
        ] {
            let name = format!("Kawoosh-0.0.10-{suffix}");
            let url = format!("https://mirror.example/assets/{name}");
            release.assets.push(Asset {
                name,
                digest: None,
                size: None,
                browser_download_url: url.clone(),
            });
            let (version, asset) = newer_release(&release, &current, suffix).unwrap().unwrap();
            assert_eq!(version.to_string(), "0.0.10");
            assert_eq!(asset.browser_download_url, url);
        }
        release.prerelease = true;
        assert!(
            newer_release(&release, &current, "linux-x64.tar.gz")
                .unwrap()
                .is_none()
        );
        release.prerelease = false;
        release.tag_name = "v0.0.9+another-build".into();
        assert!(
            newer_release(&release, &current, "linux-x64.tar.gz")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn release_urls_require_https() {
        assert!(require_https("https://mirror.example/latest.json").is_ok());
        for url in [
            "http://mirror.example",
            "file:///tmp/latest.json",
            "https://user@mirror.example",
            "https:///latest",
            "https://a.example\\b",
        ] {
            assert!(require_https(url).is_err(), "{url}");
        }
    }
}
