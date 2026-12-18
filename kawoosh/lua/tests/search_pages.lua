-- Expanding to all files uses each edited excerpt's live range. One undo
-- reverses replacement across the page boundary but keeps the prior edit.
local dir = os.tmpname()
os.remove(dir)
dir = dir .. "-pages"
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
local function path(i) return kawoosh.fs.join(dir, ("%02d.txt"):format(i)) end
local function read(i)
  local f = assert(io.open(path(i)))
  local text = f:read("a")
  f:close()
  return (text:gsub("\r", ""))
end
local original = "one\ntwo\nold_name\nfour\nfive\n"
local added = "hello\nthere\nagain\n"
for i = 1, 16 do kawoosh.fs.write(path(i), original) end
kawoosh.cmd("cd " .. dir)
kawoosh.frame()
kawoosh.cmd("e 01.txt")
kawoosh.frame()

local function replace(n, turn)
  if n == 17 then kawoosh.fs.write(path(17), original) end
  kawoosh.cmd("search project old_name")
  kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "search")
  kawoosh.frame(2)
  kawoosh.field_set("search", "replace", "new_name")
  kawoosh.cmd("search results")
  kawoosh.frame()
  kawoosh.press("ggjOhello<CR>there<CR>again<Esc>")
  kawoosh.frame(2)
  if turn then
    kawoosh.cmd("search page next")
    kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "page")
    kawoosh.frame(2)
    kawoosh.test.ok(kawoosh.buf.text():find("17.txt", 1, true))
  end
  kawoosh.cmd("search replace all")
  kawoosh.frame(2)
  kawoosh.cmd("w")
  kawoosh.frame(2)
  for i = 1, n do
    local prefix = i == 1 and added or ""
    kawoosh.test.eq(read(i), prefix .. "one\ntwo\nnew_name\nfour\nfive\n", n .. " files, file " .. i)
  end
  kawoosh.press("u")
  kawoosh.frame()
  kawoosh.cmd("w")
  kawoosh.frame(2)
  for i = 1, n do
    kawoosh.test.eq(read(i), (i == 1 and added or "") .. original, "undo file " .. i)
  end
  kawoosh.press("u")
  kawoosh.frame()
  kawoosh.cmd("w")
  kawoosh.frame(2)
  kawoosh.test.eq(read(1), original)
end
replace(16, false)
replace(17, false)
replace(17, true)
-- Dropping an earlier match must not skip the first unseen file.
local function settle()
  kawoosh.frame(2)
  kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "refresh")
  kawoosh.frame(2)
end
kawoosh.fs.write(path(18), original)
kawoosh.cmd("search project old_name")
settle()
kawoosh.cmd("search results")
kawoosh.frame()
kawoosh.press("gg3jdd")
kawoosh.frame(2)
kawoosh.cmd("search page next")
settle()
kawoosh.test.ok(kawoosh.buf.text():find("17.txt", 1, true), kawoosh.buf.text())

-- Page one has live excerpts. File 18 can also change in its own pane.
kawoosh.cmd("search page prev")
settle()
kawoosh.press("<C-w>h")
kawoosh.frame(2)
kawoosh.cmd("e " .. path(18))
kawoosh.frame(2)
kawoosh.press("ggOhello<CR>there<CR>again<Esc>")
kawoosh.frame(2)
kawoosh.press("<C-w>l")
kawoosh.frame(2)
kawoosh.test.eq(kawoosh.buf.name(), "*search*")
kawoosh.field_set("search", "replace", "new_name")
kawoosh.cmd("search replace all")
kawoosh.frame(2)
kawoosh.test.ok(kawoosh.message():find("Results changed", 1, true), kawoosh.message())
-- Saving and closing the off-page source hides its buffer version. The
-- next replacement must still wait for a search at the new positions.
kawoosh.press("<C-w>h")
kawoosh.frame(2)
kawoosh.cmd("w")
kawoosh.frame(2)
kawoosh.cmd("bd")
kawoosh.frame(2)
kawoosh.press("<C-w>l")
kawoosh.frame(2)
kawoosh.cmd("search replace all")
kawoosh.frame(2)
kawoosh.test.ok(kawoosh.message():find("Results changed", 1, true), kawoosh.message())
kawoosh.test.eq(kawoosh.search_ui.state().replaced, false)
pcall(kawoosh.fs.remove, dir)
