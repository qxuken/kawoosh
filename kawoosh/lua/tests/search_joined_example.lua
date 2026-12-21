local dir = os.tmpname()
os.remove(dir)
dir = dir .. "-grapheme"
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
local function write(p, s) kawoosh.fs.write(kawoosh.fs.join(dir, p), s) end
kawoosh.cmd("cd " .. dir)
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

-- Searching for a component can leave the head in the middle of an
-- emoji. Keep the entire example before replacing the filtered matches.
write("joined.txt", "sampleEmoji 👩‍💻T\nsampleEmoji 👨‍💻T\n")
kawoosh.cmd("e joined.txt")
kawoosh.frame()
kawoosh.cmd("search project sampleEmoji")
settled()
press("<C-j>ggj0fTv?💻<CR><Space>sk")
settled()
kawoosh.test.eq(kawoosh.search_ui.state().stages[2].find, "👩‍💻T")
kawoosh.test.eq(kawoosh.search_ui.state().status, "1 match in 1 file")
press("<A-x>")
settled()
press("ggj0/💻<CR>v<Space>sk")
settled()
kawoosh.test.eq(kawoosh.search_ui.state().status, "1 match in 1 file")
kawoosh.cmd("search query")
kawoosh.frame()
press("<Tab>CHANGED<A-CR>")
settled()
kawoosh.test.eq(text("joined.txt"), "CHANGED 👩‍💻T\nsampleEmoji 👨‍💻T\n")
pcall(kawoosh.fs.remove,dir)
