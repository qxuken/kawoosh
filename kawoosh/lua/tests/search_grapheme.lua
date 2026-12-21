-- An example ends after the whole grapheme, including the combining accent.
local dir = os.tmpname()
os.remove(dir)
dir = dir .. "-grapheme"
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
local function write(p, s) kawoosh.fs.write(kawoosh.fs.join(dir, p), s) end
write("app.txt", "sampleZZ é\nsampleZZ elf\n")
kawoosh.cmd("cd " .. dir)
kawoosh.frame()
kawoosh.cmd("e app.txt")
kawoosh.frame()
local function settled()
  kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "search")
  kawoosh.frame(2)
end
local function press(keys)
  kawoosh.press(keys)
  kawoosh.frame(2)
end
local function text(name)
  for _, h in ipairs(kawoosh.buf.list({ borrowed = true })) do
    if kawoosh.buf.name(h) == name then return (kawoosh.buf.text(h):gsub("\r", "")) end
  end
end

kawoosh.cmd("search project sampleZZ")
settled()
press("<C-j>ggj0wv<Space>sk")
settled()
kawoosh.test.eq(kawoosh.search_ui.state().status, "1 match in 1 file")
kawoosh.cmd("search query")
kawoosh.frame()
press("<Tab>CHANGED<A-CR>")
settled()
kawoosh.test.eq(text("app.txt"), "CHANGED é\nsampleZZ elf\n")
-- Only the final combining mark differs, just beyond the first window.
local stem = "sampleLong e" .. string.rep(utf8.char(0x301), 127)
write("long.txt", stem .. utf8.char(0x300) .. "\n" .. stem .. utf8.char(0x302) .. "\n")
kawoosh.cmd("search project sampleLong")
settled()
press("<C-j>ggj0wv<Space>sk")
settled()
kawoosh.test.eq(kawoosh.search_ui.state().status, "1 match in 1 file")
pcall(kawoosh.fs.remove,dir)
