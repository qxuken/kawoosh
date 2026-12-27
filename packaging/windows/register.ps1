# Per-user shortcut and file associations for cargo xtask app --install.
$ErrorActionPreference = 'Stop'

$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:KAWOOSH_LNK)
$s.TargetPath = $env:KAWOOSH_EXE
$s.IconLocation = "$env:KAWOOSH_EXE,0"
$s.WorkingDirectory = $env:KAWOOSH_HOME
$s.Description = $env:KAWOOSH_DESC
$s.Save()

$hkcu = [Microsoft.Win32.Registry]::CurrentUser
function Put($path, $name, $value) {
  $k = $hkcu.CreateSubKey($path); $k.SetValue($name, $value); $k.Close()
}
function Types($path, $value) {
  $k = $hkcu.CreateSubKey($path)
  foreach ($e in $env:KAWOOSH_EXTS -split ' ') { $k.SetValue(".$e", $value) }
  $k.Close()
}
$exe = $env:KAWOOSH_EXE
$icon = "`"$exe`",0"
# `--reuse`: into the Kawoosh running already, raised (main.rs).
$open = "`"$exe`" --reuse `"%1`""
$folder = "`"$exe`" --reuse `"%V`""
$classes = 'Software\Classes'
$app = "$classes\Applications\kawoosh.exe"
$progid = "$classes\Kawoosh.File"
$caps = 'Software\Kawoosh\Capabilities'
$paths = 'Software\Microsoft\Windows\CurrentVersion\App Paths\kawoosh.exe'
foreach ($k in $app, $progid, 'Software\Kawoosh', $paths,
    "$classes\*\OpenWithList\kawoosh.exe",
    "$classes\Directory\shell\Kawoosh",
    "$classes\Directory\Background\shell\Kawoosh") {
  $hkcu.DeleteSubKeyTree($k, $false)
}

Put $paths '' $exe
Put $paths 'Path' (Split-Path $exe)

Put $app 'FriendlyAppName' 'Kawoosh'
Put "$app\DefaultIcon" '' $icon
Put "$app\shell\open\command" '' $open
Types "$app\SupportedTypes" ''
$hkcu.CreateSubKey("$classes\*\OpenWithList\kawoosh.exe").Close()

Put $progid '' 'Kawoosh document'
Put "$progid\DefaultIcon" '' $icon
Put "$progid\shell\open\command" '' $open
Put $caps 'ApplicationName' 'Kawoosh'
Put $caps 'ApplicationDescription' 'A modal editor with terminals'
Put $caps 'ApplicationIcon' $icon
Types "$caps\FileAssociations" 'Kawoosh.File'
Put 'Software\RegisteredApplications' 'Kawoosh' $caps

foreach ($k in "$classes\Directory\shell\Kawoosh", "$classes\Directory\Background\shell\Kawoosh") {
  Put $k '' 'Open in Kawoosh'
  Put $k 'Icon' $icon
  Put "$k\command" '' $folder
}

# SHCNE_ASSOCCHANGED: Explorer reads the associations again.
Add-Type -Namespace Kawoosh -Name Shell -MemberDefinition '
  [DllImport("shell32.dll")]
  public static extern void SHChangeNotify(int e, uint f, IntPtr a, IntPtr b);
'
[Kawoosh.Shell]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
