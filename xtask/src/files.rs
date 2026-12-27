use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

use crate::process::run;

pub fn download(url: &str, destination: &Path) -> Result<()> {
    run(Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            "30",
            "--output",
        ])
        .arg(destination)
        .arg("--")
        .arg(url))
}

pub fn sha256(file: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    let mut src = fs::File::open(file).with_context(|| file.display().to_string())?;
    let mut buffer = [0; 65536];
    loop {
        let n = src.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(hex::encode(digest.finalize()))
}

pub fn checksums(dir: &Path, names: &[String]) -> Result<()> {
    let mut sums = String::new();
    for name in names {
        sums.push_str(&format!("{}  {name}\n", sha256(&dir.join(name))?));
    }
    write(&dir.join("SHA256SUMS"), sums.as_bytes())
}

/// Publish by rename, so readers cannot see a partial file.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent directory")?;
    fs::create_dir_all(parent)?;
    // These files include system-wide desktop entries and icons. Match
    // File::create permissions, including the caller's umask on Unix.
    let mut options = tempfile::Builder::new();
    options.prefix(".kawoosh-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        options.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut file = options.tempfile_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

/// Both moves stay on the destination filesystem. Never discard the old
/// bundle if putting its replacement in place fails.
pub(crate) fn replace_dir(fresh: &Path, app: &Path) -> Result<()> {
    if !app.try_exists()? {
        return Ok(fs::rename(fresh, app)?);
    }
    let old = tempfile::tempdir_in(app.parent().context("missing parent")?)?;
    let backup = old.path().join("previous");
    fs::rename(app, &backup)?;
    if let Err(error) = fs::rename(fresh, app) {
        if let Err(restore) = fs::rename(&backup, app) {
            let _ = old.keep();
            anyhow::bail!(
                "replacement failed ({error}), restore failed ({restore}), backup in {}",
                backup.display()
            );
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_replacement_preserves_previous_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        fs::create_dir(&app).unwrap();
        fs::write(app.join("version"), "old").unwrap();
        assert!(replace_dir(&tmp.path().join("missing"), &app).is_err());
        assert_eq!(fs::read_to_string(app.join("version")).unwrap(), "old");
    }

    #[cfg(unix)]
    #[test]
    fn published_files_follow_the_normal_umask() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let expected = tmp.path().join("normal");
        let published = tmp.path().join("published");
        fs::write(&expected, "example").unwrap();
        write(&published, b"example").unwrap();
        assert_eq!(
            expected.metadata().unwrap().permissions().mode(),
            published.metadata().unwrap().permissions().mode()
        );
    }
}
