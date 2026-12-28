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
use super::update_note;
#[cfg(windows)]
use super::windows as platform;
use crate::Kawoosh;
use crate::notify::{Level, Note, Show, Ttl};
use crate::perf::bytes;

#[derive(Default)]
pub(super) struct ReleaseUpdate {
    job: Option<Job>,
    #[cfg(unix)]
    pub(super) staged: Option<Staged>,
}

struct Job {
    download: bool,
    events: Receiver<Event>,
    // Dropping the sender stops curl, including during application teardown.
    cancel: Sender<()>,
}

impl Job {
    fn channel(download: bool) -> (Self, Sender<Event>, Receiver<()>) {
        let (send, events) = mpsc::channel();
        let (cancel, stop) = mpsc::channel();
        (
            Self {
                download,
                events,
                cancel,
            },
            send,
            stop,
        )
    }
}

enum Event {
    Progress(String, Option<u32>),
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
    /// When enabled, startup checks for release metadata. Downloading requires an explicit command.
    pub fn check_release(&mut self, download: bool) {
        if !download
            && self
                .ed
                .settings
                .layer_value(Layer::User, "update.check_on_startup")
                .and_then(|setting| setting.as_bool())
                != Some(true)
        {
            return;
        }
        if self.refresh_offer(download) {
            if download {
                self.update_reply("A Kawoosh update is ready. Run :relaunch.");
            }
            return;
        }
        if let Some(job) = &self.update.release.job {
            if !download {
                return;
            }
            if job.download {
                self.update_reply("A Kawoosh update is already in progress");
                return;
            }
            // Supersede a metadata-only startup check. A manual request
            // uses the current feed and must continue through download.
            self.update.release.job = None;
        }
        if download {
            self.clear_update_notice();
        }
        let url = release_url(&self.ed.settings);
        if url.is_empty() {
            if download {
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
            if download {
                self.update_unavailable("Install a Kawoosh release package to use :update");
            }
            return;
        };
        let app = app.to_owned();
        let url = url.to_owned();
        let (job, send, stop) = Job::channel(download);
        let wake = self.wake.named("update");
        std::thread::spawn(move || {
            let report = |event| {
                let _ = send.send(event);
                wake.wake();
            };
            let result = check(&app, &url, suffix, download, &stop, &report);
            report(Event::Finished(result));
        });
        self.update.release.job = Some(job);
        if download {
            self.update_reply("Checking for a Kawoosh update…");
            self.release_progress("Checking for updates".into(), None);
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
        self.release_notice(update_note(Level::Info, text));
    }

    pub(crate) fn stop_release(&mut self) {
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

    fn release_notice(&mut self, note: Note) {
        self.update.notice = Some(self.notify_with(note));
    }

    fn clear_release_progress(&mut self) {
        self.notes
            .progress
            .retain(|p| p.source != "update" || p.token != "release");
    }

    fn release_progress(&mut self, title: String, percentage: Option<u32>) {
        // A new phase replaces the previous one, including its percentage.
        self.clear_release_progress();
        self.notes.progress(
            "update",
            "release",
            Some(title),
            None,
            percentage,
            false,
            Instant::now(),
        );
    }

    pub(super) fn sync_release(&mut self) {
        let (manual, result) = loop {
            let Some(job) = &self.update.release.job else {
                return;
            };
            match job.events.try_recv() {
                Ok(Event::Progress(title, percentage)) => self.release_progress(title, percentage),
                Ok(Event::Finished(result)) => break (job.download, result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    break (job.download, Err(anyhow::anyhow!("update check stopped")));
                }
            }
        };
        self.clear_release_progress();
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
            Ok(Outcome::Available(version)) => {
                self.release_notice(
                    update_note(Level::Info, format!("Kawoosh {version} is available"))
                        .show(Show::Toast)
                        .action("Download", "update")
                        .ttl(Ttl::After(Duration::from_secs(30))),
                );
            }
            Ok(Outcome::NoRelease) if manual => {
                self.release_notice(update_note(
                    Level::Info,
                    "No release found at the update URL (HTTP 404)",
                ));
            }
            Ok(Outcome::Current) if manual => {
                self.release_notice(update_note(Level::Info, "Kawoosh is up to date"));
            }
            Err(error) if manual => {
                self.release_notice(update_note(
                    Level::Error,
                    format!("Kawoosh update failed. {error:#}"),
                ));
            }
            _ => {}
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
    download: bool,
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
    if !download {
        return Ok(Outcome::Available(version));
    }

    let work = tempfile::tempdir()?;
    let payload = work.path().join(&asset.name);
    download_asset(asset, &payload, &version, stop, report)?;
    ensure!(
        matches!(stop.try_recv(), Err(TryRecvError::Empty)),
        "Update cancelled"
    );
    report(Event::Progress(
        format!("Preparing Kawoosh {version}"),
        None,
    ));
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
            Event::Progress(
                format!("{title} · {} / {}", bytes(received), bytes(total)),
                Some(pct as u32),
            )
        }
        _ => Event::Progress(format!("{title} · {}", bytes(received)), None),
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
    report(Event::Progress(
        format!("Verifying Kawoosh {version}"),
        None,
    ));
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

    fn start_job(k: &mut Kawoosh, download: bool) -> Sender<Event> {
        let (job, send, _) = Job::channel(download);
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
        let send = start_job(&mut k, false);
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
        let _send = start_job(&mut k, false);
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
    fn startup_offers_a_dismissible_download_in_the_default_corner() {
        let mut k = Kawoosh::new("x", "");
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, false);
        send.send(Event::Finished(Ok(Outcome::Available(Version::new(
            1, 2, 3,
        )))))
        .unwrap();
        h.frame(&mut k);
        assert!(k.notes.progress.is_empty());
        let download = h
            .core
            .nodes()
            .into_iter()
            .find(|n| n.text.as_deref() == Some("Download"))
            .unwrap()
            .rect;
        assert!(download.x > 450. && download.y < 250., "{download:?}");
        assert_eq!(k.notes.shown[0].actions[0].command, "update");
        assert!(!k.notes.shown[0].waits());

        k.ed.settings
            .set(Layer::User, "update.url", Setting::Str(String::new()));
        k.run_line("update");
        h.frame(&mut k);
        assert_eq!(k.notes.shown.len(), 1);
        assert!(k.notes.shown[0].text.contains("disabled"));
        assert_eq!(h.warnings(), Vec::<String>::new());
    }

    #[test]
    fn download_progress_is_one_live_bar_in_the_bottom_right() {
        let mut k = Kawoosh::new("x", "");
        let mut h = Harness::new(900., 500.);
        let send = start_job(&mut k, true);
        let version = Version::new(1, 2, 3);
        let mb = 1024 * 1024;
        for n in [1, 20] {
            send.send(download_progress(&version, n * mb, Some(80 * mb)))
                .unwrap();
        }
        h.frame(&mut k);
        assert_eq!(k.notes.progress.len(), 1);
        assert!(
            h.corner_texts()
                .iter()
                .any(|t| t.contains("20.0 MB / 80.0 MB 25%"))
        );
        let bar = h.rect("bar").unwrap();
        assert!(bar.x > 450. && bar.y > 250., "{bar:?}");
        assert_eq!(h.rect("fill").unwrap().w, bar.w / 4.);

        send.send(Event::Progress("Verifying Kawoosh 1.2.3".into(), None))
            .unwrap();
        h.frame(&mut k);
        assert_eq!(k.notes.progress[0].percentage, None);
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
        assert_eq!(k.notes.log.len(), 1);
        assert_eq!(h.warnings(), Vec::<String>::new());
    }

    #[test]
    fn missing_or_inconsistent_sizes_show_bytes_without_a_percentage() {
        for size in [None, Some(0), Some(512)] {
            let Event::Progress(title, None) =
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
        let send = start_job(&mut k, true);
        send.send(Event::Finished(Ok(Outcome::NoRelease))).unwrap();
        k.sync_release();
        assert!(k.notes.shown[0].text.contains("404"));
    }

    #[test]
    fn only_manual_checks_announce_that_kawoosh_is_current() {
        for manual in [false, true] {
            let mut k = Kawoosh::new("x", "");
            let send = start_job(&mut k, manual);
            send.send(Event::Finished(Ok(Outcome::Current))).unwrap();
            k.sync_release();
            assert_eq!(k.notes.shown.len(), usize::from(manual));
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
        for layer in [Layer::Project, Layer::Session] {
            k.ed.settings
                .set(layer, "update.check_on_startup", Setting::Bool(true));
            k.check_release(false);
            assert!(k.update.release.job.is_none());
        }

        k.ed.settings
            .set(Layer::User, "update.check_on_startup", Setting::Bool(true));
        k.check_release(false);
        assert!(!k.update.release.job.as_ref().unwrap().download);
        k.run_line("update");
        assert!(k.update.release.job.as_ref().unwrap().download);
        assert_eq!(k.notes.progress[0].title, "Checking for updates");
        k.stop_release();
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
