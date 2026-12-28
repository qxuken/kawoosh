//! Per-user shell integration shared by Setup and cargo xtask app --install.
//! Only advertise handlers. The user chooses defaults in Windows Settings.

use std::{io, path::Path, ptr};

use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
};

const PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\kawoosh.exe";
const APP: &str = r"Software\Classes\Applications\kawoosh.exe";
const FILE: &str = r"Software\Classes\Kawoosh.File";
const OPEN_WITH: &str = r"Software\Classes\*\OpenWithList\kawoosh.exe";
const CAPS: &str = r"Software\Kawoosh\Capabilities";
const REGISTERED: &str = r"Software\RegisteredApplications";
const VERBS: [(&str, &str); 3] = [
    (r"Software\Classes\*\shell\Kawoosh", "%1"),
    (r"Software\Classes\Directory\shell\Kawoosh", "%1"),
    (r"Software\Classes\Directory\Background\shell\Kawoosh", "%V"),
];

fn open_with(ext: &str) -> String {
    format!(r"Software\Classes\{ext}\OpenWithProgids")
}

fn missing_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

// Use the previous build's list so updates also retire dropped extensions.
// OpenWithProgids is shared with other apps. Remove only our named value.
fn clear_types(user: &RegKey) -> io::Result<()> {
    let types = format!(r"{APP}\SupportedTypes");
    match user.open_subkey(&types) {
        Ok(key) => {
            for value in key.enum_values() {
                let (ext, _) = value?;
                if ext.starts_with('.') && !ext.contains('\\') {
                    missing_ok(
                        user.open_subkey_with_flags(open_with(&ext), KEY_SET_VALUE)
                            .and_then(|key| key.delete_value("Kawoosh.File")),
                    )?;
                }
            }
        }
        Err(e) => missing_ok(Err(e))?,
    }
    missing_ok(user.delete_subkey_all(types))?;
    missing_ok(user.delete_subkey_all(format!(r"{CAPS}\FileAssociations")))
}

fn register(user: &RegKey, app_dir: &Path) -> io::Result<()> {
    let exe = app_dir.join("kawoosh.exe");
    let icon = format!(r#""{}",0"#, exe.display());
    let command = |arg| format!(r#""{}" --reuse "{arg}""#, exe.display());
    let paths = user.create_subkey(PATHS)?.0;
    paths.set_value("", &exe.as_os_str())?;
    paths.set_value("Path", &app_dir.as_os_str())?;

    let app = user.create_subkey(APP)?.0;
    app.set_value("FriendlyAppName", &"Kawoosh")?;
    let file = user.create_subkey(FILE)?.0;
    file.set_value("", &"Kawoosh document")?;
    for key in [&app, &file] {
        key.create_subkey("DefaultIcon")?.0.set_value("", &icon)?;
        key.create_subkey(r"shell\open\command")?
            .0
            .set_value("", &command("%1"))?;
    }
    user.create_subkey(OPEN_WITH)?;
    for (path, arg) in VERBS {
        let verb = user.create_subkey(path)?.0;
        verb.set_value("", &"Open in Kawoosh")?;
        verb.set_value("Icon", &icon)?;
        verb.create_subkey("command")?
            .0
            .set_value("", &command(arg))?;
    }

    let caps = user.create_subkey(CAPS)?.0;
    caps.set_value("ApplicationName", &"Kawoosh")?;
    caps.set_value("ApplicationDescription", &"A modal editor with terminals")?;
    caps.set_value("ApplicationIcon", &icon)?;
    clear_types(user)?;
    let supported = app.create_subkey("SupportedTypes")?.0;
    let associations = caps.create_subkey("FileAssociations")?.0;
    for ext in kawoosh::default_editor::candidates() {
        if !kawoosh::default_editor::windows::supports_extension(&ext) {
            continue;
        }
        let ext = format!(".{ext}");
        supported.set_value(&ext, &"")?;
        associations.set_value(&ext, &"Kawoosh.File")?;
        user.create_subkey(open_with(&ext))?
            .0
            .set_value("Kawoosh.File", &"")?;
    }
    user.create_subkey(REGISTERED)?
        .0
        .set_value("Kawoosh", &CAPS)
}

// The running editor canonicalizes its path. Setup may have recorded a
// path through a junction, or with different case.
fn same_directory(left: &Path, right: &Path) -> bool {
    left == right || same_file::is_same_file(left, right).unwrap_or(false)
}

fn app_path(user: &RegKey, app: &Path) -> io::Result<bool> {
    match user
        .open_subkey(PATHS)
        .and_then(|k| k.get_value::<String, _>(""))
    {
        Ok(exe) => Ok(Path::new(&exe)
            .parent()
            .is_some_and(|dir| same_directory(dir, app))
            && Path::new(&exe)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("kawoosh.exe"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

// Before local builds used Setup, --install wrote App Paths only.
// Prefer the uninstall entry if another installation has superseded it.
pub fn managed(app: &Path) -> io::Result<bool> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Kawoosh";
    match user
        .open_subkey(key)
        .and_then(|k| k.get_value::<String, _>("InstallLocation"))
    {
        Ok(owner) => Ok(same_directory(Path::new(&owner), app)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => app_path(&user, app),
        Err(e) => Err(e),
    }
}

// Only Setup writes this marker alongside a matching new uninstaller.
// A portable build can carry an old uninstaller over from its destination.
pub fn after_swap(app: &Path) -> io::Result<()> {
    let marker = app.join("register-on-swap");
    if marker.try_exists()? {
        std::fs::remove_file(marker)?;
        if managed(app)? {
            configure(app, false)?;
        }
    }
    Ok(())
}

fn unregister(user: &RegKey, app: &Path) -> io::Result<()> {
    if !app_path(user, app)? {
        return Ok(());
    }
    clear_types(user)?;
    missing_ok(
        user.open_subkey_with_flags(REGISTERED, KEY_SET_VALUE)
            .and_then(|key| key.delete_value("Kawoosh")),
    )?;
    for (path, _) in VERBS {
        missing_ok(user.delete_subkey_all(path))?;
    }
    for path in [APP, FILE, OPEN_WITH, CAPS, PATHS] {
        missing_ok(user.delete_subkey_all(path))?;
    }
    Ok(())
}

pub fn configure(app: &Path, remove: bool) -> io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if remove {
        unregister(&user, app)?;
    } else {
        register(&user, app)?;
    }
    // SAFETY: SHCNE_ASSOCCHANGED takes two null item identifiers.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            ptr::null(),
            ptr::null(),
        )
    };
    Ok(())
}
