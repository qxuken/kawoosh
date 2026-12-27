//! Developer ID signing is separate from the build so only this step needs
//! Apple credentials. Keep the temporary keychain alive through stapling.
use crate::{
    process::{read, run, spawn},
    root,
};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const SECRETS: [&str; 6] = [
    "MACOS_CERTIFICATE_P12",
    "MACOS_CERTIFICATE_PASSWORD",
    "MACOS_SIGN_IDENTITY",
    "APPLE_ID",
    "APPLE_TEAM_ID",
    "APPLE_APP_PASSWORD",
];

fn command(name: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(name);
    for key in SECRETS {
        cmd.env_remove(key);
    }
    cmd
}

struct Keychain {
    path: PathBuf,
    original: Vec<String>,
}

impl Drop for Keychain {
    fn drop(&mut self) {
        let _ = run(command("security")
            .args(["list-keychains", "-d", "user", "-s"])
            .args(&self.original));
        let _ = run(command("security").arg("delete-keychain").arg(&self.path));
    }
}

pub fn sign(tmp: &Path, output: &Path) -> Result<()> {
    let secret = |key: &str| {
        env::var(key)
            .ok()
            .filter(|v| !v.is_empty())
            .with_context(|| format!("missing signing secret {key}"))
    };
    let identity = secret("MACOS_SIGN_IDENTITY")?;
    ensure!(
        identity.starts_with("Developer ID Application: "),
        "expected a Developer ID Application certificate"
    );
    let interrupted = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "macos")]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&interrupted))?;
    }
    let check = || {
        ensure!(!interrupted.load(Ordering::SeqCst), "signing interrupted");
        Ok::<_, anyhow::Error>(())
    };
    let execute = |cmd: &mut Command| {
        check()?;
        run(cmd)
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix("kawoosh-signing.");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let work = builder.tempdir_in(tmp)?;
    let dir = work.path();
    let list = read(command("security").args(["list-keychains", "-d", "user"]))?;
    let chain = Keychain {
        path: dir.join("signing.keychain-db"),
        original: list
            .lines()
            .map(|s| s.trim().trim_matches('"').to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
    };
    let key = &chain.path;
    let password = read(command("openssl").args(["rand", "-hex", "32"]))?;
    let password = password.trim();
    execute(
        command("security")
            .args(["create-keychain", "-p", password])
            .arg(key),
    )?;
    execute(
        command("security")
            .args(["set-keychain-settings", "-lut", "7200"])
            .arg(key),
    )?;
    execute(
        command("security")
            .args(["unlock-keychain", "-p", password])
            .arg(key),
    )?;

    let encoded = dir.join("certificate.base64");
    let certificate = dir.join("certificate.p12");
    fs::write(&encoded, secret("MACOS_CERTIFICATE_P12")?)?;
    execute(
        command("base64")
            .args(["--decode", "-i"])
            .arg(&encoded)
            .arg("-o")
            .arg(&certificate),
    )?;
    fs::remove_file(encoded)?;
    execute(
        command("security")
            .arg("import")
            .arg(&certificate)
            .arg("-k")
            .arg(key)
            .args([
                "-P",
                &secret("MACOS_CERTIFICATE_PASSWORD")?,
                "-T",
                "/usr/bin/codesign",
            ])
            .stdout(Stdio::null()),
    )?;
    execute(
        command("security")
            .args([
                "set-key-partition-list",
                "-S",
                "apple-tool:,apple:,codesign:",
                "-s",
                "-k",
                password,
            ])
            .arg(key)
            .stdout(Stdio::null()),
    )?;
    fs::remove_file(certificate)?;
    execute(
        command("security")
            .args(["list-keychains", "-d", "user", "-s"])
            .arg(key)
            .args(&chain.original),
    )?;
    execute(
        command("xcrun")
            .args([
                "notarytool",
                "store-credentials",
                "kawoosh-release",
                "--keychain",
            ])
            .arg(key)
            .args([
                "--apple-id",
                &secret("APPLE_ID")?,
                "--team-id",
                &secret("APPLE_TEAM_ID")?,
                "--password",
                &secret("APPLE_APP_PASSWORD")?,
            ]),
    )?;

    let stage = dir.join("dmg");
    let bundle = stage.join("Kawoosh.app");
    fs::create_dir(&stage)?;
    execute(
        command("ditto")
            .arg(tmp.join("kawoosh-app/Kawoosh.app"))
            .arg(&bundle),
    )?;
    execute(
        command("ln")
            .args(["-s", "/Applications"])
            .arg(stage.join("Applications")),
    )?;
    let codesign = || {
        let mut cmd = command("codesign");
        cmd.args(["--force", "--timestamp", "--sign", &identity, "--keychain"])
            .arg(key);
        cmd
    };
    let editor = bundle.join("Contents/MacOS/kawoosh-edit");
    execute(
        codesign()
            .args([
                "--options",
                "runtime",
                "--identifier",
                "dev.qxuken.kawoosh.edit",
            ])
            .arg(&editor),
    )?;
    execute(
        codesign()
            .args(["--options", "runtime", "--entitlements"])
            .arg(root().join("packaging/macos/entitlements.plist"))
            .arg(&bundle),
    )?;
    execute(
        command("codesign")
            .args(["--verify", "--deep", "--strict", "--verbose=2"])
            .arg(&bundle),
    )?;
    execute(command(bundle.join("Contents/MacOS/kawoosh")).arg("--version"))?;
    execute(command(editor).arg("--help"))?;
    let dmg = dir.join("Kawoosh.dmg");
    execute(
        command("hdiutil")
            .args(["create", "-quiet", "-volname", "Kawoosh", "-srcfolder"])
            .arg(stage)
            .args(["-fs", "HFS+", "-format", "UDZO"])
            .arg(&dmg),
    )?;
    execute(
        codesign()
            .args(["--identifier", "dev.qxuken.kawoosh.dmg"])
            .arg(&dmg),
    )?;

    check()?;
    notarize(&dmg, key, &tmp.join("kawoosh-notarization"))?;
    for action in ["staple", "validate"] {
        execute(command("xcrun").args(["stapler", action]).arg(&dmg))?;
    }
    execute(
        command("codesign")
            .args(["--verify", "--strict", "--verbose=2"])
            .arg(&dmg),
    )?;
    execute(
        command("spctl")
            .args([
                "--assess",
                "--type",
                "open",
                "--context",
                "context:primary-signature",
                "--verbose=2",
            ])
            .arg(&dmg),
    )?;
    check()?;
    fs::rename(dmg, output)?;
    Ok(())
}

fn notarize(dmg: &Path, key: &Path, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let submission = dir.join("submission.json");
    let notary = |action: &str, arg: &Path| {
        let mut cmd = command("xcrun");
        cmd.args(["notarytool", action])
            .arg(arg)
            .arg("--keychain")
            .arg(key)
            .args(["--keychain-profile", "kawoosh-release"]);
        cmd
    };
    let status = spawn(
        notary("submit", dmg)
            .args(["--wait", "--timeout", "60m", "--output-format", "json"])
            .stdout(fs::File::create(&submission)?),
    )?
    .wait()?;
    let response = fs::read_to_string(submission)?;
    println!("{response}");
    let data: serde_json::Value = serde_json::from_str(&response)?;
    if let Some(id) = data["id"].as_str() {
        let _ = run(notary("log", Path::new(id)).arg(dir.join("log.json")));
    }
    ensure!(
        status.success() && data["status"] == "Accepted",
        "notarization failed ({status}): {}",
        data["status"]
    );
    Ok(())
}
