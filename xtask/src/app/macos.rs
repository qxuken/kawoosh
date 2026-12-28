use super::{Bundle, Language, languages};
use crate::{VERSION, files, process::run, root};
use anyhow::Result;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn bundle(build: &Bundle, dir: &Path) -> Result<PathBuf> {
    let stage = tempfile::tempdir_in(dir)?;
    let fresh = stage.path().join("Kawoosh.app");
    let contents = fresh.join("Contents");
    let bin = contents.join("MacOS");
    let resources = contents.join("Resources");
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(&resources)?;
    for name in ["kawoosh", "kawoosh-edit"] {
        fs::copy(build.release.join(name), bin.join(name))?;
    }
    fs::copy(
        root().join("assets/icons/kawoosh.icns"),
        resources.join("kawoosh.icns"),
    )?;
    if let Some(fonts) = &build.fonts {
        // Ask APFS for a clone first.
        if run(Command::new("/bin/cp")
            .arg("-Rc")
            .arg(fonts)
            .arg(&resources))
        .is_err()
        {
            run(Command::new("/bin/cp").arg("-R").arg(fonts).arg(&resources))?;
        }
    }
    let info = contents.join("Info.plist");
    fs::write(&info, plist(languages(&bin.join("kawoosh"))?))?;
    run(Command::new("plutil").args(["-lint", "-s"]).arg(info))?;
    for path in [bin.join("kawoosh-edit"), fresh.clone()] {
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(path))?;
    }
    let app = dir.join("Kawoosh.app");
    files::replace_dir(&fresh, &app)?;
    Ok(app)
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn plist(languages: Vec<Language>) -> String {
    let mut types = String::new();
    for lang in languages {
        let name = xml(&lang.name);
        let extensions = lang
            .extensions
            .iter()
            .map(|e| format!("<string>{}</string>", xml(e)))
            .collect::<String>();
        types.push_str(&format!(
            r#"    <dict>
      <key>CFBundleTypeName</key><string>{name}</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>CFBundleTypeExtensions</key><array>{extensions}</array>
    </dict>
"#
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>                    <string>Kawoosh</string>
  <key>CFBundleDisplayName</key>             <string>Kawoosh</string>
  <key>CFBundleIdentifier</key>              <string>dev.qxuken.kawoosh</string>
  <key>CFBundleExecutable</key>              <string>kawoosh</string>
  <key>CFBundleIconFile</key>                <string>kawoosh</string>
  <key>CFBundlePackageType</key>             <string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key>   <string>6.0</string>
  <key>CFBundleShortVersionString</key>      <string>{VERSION}</string>
  <key>CFBundleVersion</key>                 <string>{VERSION}</string>
  <key>LSApplicationCategoryType</key>       <string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key>         <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key> <true/>
  <key>NSServices</key>
  <array>
    <dict>
      <key>NSMenuItem</key><dict><key>default</key><string>Open in Kawoosh</string></dict>
      <key>NSMessage</key><string>openInKawoosh</string>
      <key>NSPortName</key><string>Kawoosh</string>
      <key>NSRequiredContext</key><dict/>
      <key>NSSendFileTypes</key><array><string>public.item</string></array>
      <key>NSSendTypes</key><array><string>public.file-url</string></array>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
{types}    <dict>
      <key>CFBundleTypeName</key>        <string>Document</string>
      <key>CFBundleTypeRole</key>        <string>Editor</string>
      <key>LSHandlerRank</key>           <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.text</string>
        <string>public.data</string>
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key>        <string>Folder</string>
      <key>CFBundleTypeRole</key>        <string>Editor</string>
      <key>LSHandlerRank</key>           <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.folder</string>
        <string>public.directory</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
"#
    )
}

#[test]
fn document_types_are_alternate_handlers() {
    let info = plist(vec![Language {
        name: "A&B".into(),
        extensions: vec!["ab".into()],
    }]);
    assert!(info.contains("<string>A&amp;B</string>"));
    assert!(info.contains("<string>ab</string>"));
    assert!(info.contains("public.folder"));
    assert!(info.contains("public.directory"));
    assert_eq!(info.matches("<string>Editor</string>").count(), 3);
    assert!(info.contains("<string>openInKawoosh</string>"));
    assert!(info.contains("<string>public.file-url</string>"));
    assert_eq!(info.matches("<string>Alternate</string>").count(), 3);
}
