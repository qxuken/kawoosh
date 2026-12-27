-- Project code, run once trusted. xtask chooses the native install path.
local destinations = {
  windows = "%LOCALAPPDATA%\\Programs\\Kawoosh, and a Start menu shortcut",
  mac = "/Applications/Kawoosh.app",
  linux = "~/.local: bin/kawoosh, its fonts, a launcher entry and icon",
}

if destinations[kawoosh.os] then
  kawoosh.opt("compile.commands.install", {
    cmd = "cargo xtask app --install",
    cwd = kawoosh.project.root,
    doc = destinations[kawoosh.os],
  })
end
