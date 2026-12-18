-- Page boundaries and example filters use the source files' identities.
local dir = os.tmpname()
os.remove(dir)
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
local function path(i) return kawoosh.fs.join(dir, ("%02d.txt"):format(i)) end
for i = 1, 49 do
  local tag = (i == 1 or i == 35) and "keep" or "other"
  kawoosh.fs.write(path(i), ("alpha %s %d\n"):format(tag, i))
end
local function settle()
  kawoosh.frame(2)
  kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "anchor")
  kawoosh.frame(2)
end
kawoosh.cmd("cd " .. dir)
kawoosh.frame()
kawoosh.cmd("e 17.txt")
kawoosh.frame()
kawoosh.cmd("search project alpha")
settle()
kawoosh.press("<C-j>")
kawoosh.frame()
-- The optional starting path remains supported for plugin callers.
kawoosh.search_ui.run(1, path(33))
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "33.txt  1")
-- Two files survive filtering on different pages. Removing the filter
-- should return to the example, not the first of the two survivors.
kawoosh.press("gg7j0wve<Space>sk")
settle()
kawoosh.test.eq(kawoosh.buf.line(kawoosh.buf.cursor().line), "alpha keep 35")
kawoosh.press("<A-x>")
settle()
kawoosh.test.eq(kawoosh.buf.line(kawoosh.buf.cursor().line), "alpha keep 35")

-- Show All survives narrowing to two files and widening again.
kawoosh.cmd("search page all")
settle()
kawoosh.press("gg103j0wve<Space>sk")
settle()
kawoosh.test.eq(kawoosh.buf.line(kawoosh.buf.cursor().line), "alpha keep 35")
kawoosh.press("<A-x>")
settle()
kawoosh.test.eq(kawoosh.buf.line(kawoosh.buf.cursor().line), "alpha keep 35")
kawoosh.test.ok(kawoosh.buf.text():find("49.txt", 1, true))

-- Dropping the current source lands on the first surviving body.
kawoosh.press("ggj0wve<Space>sd")
settle()
kawoosh.test.eq(kawoosh.buf.line(kawoosh.buf.cursor().line), "alpha other 2")
kawoosh.press("<A-x>")
settle()
kawoosh.search_ui.run(1, path(33))
settle()

-- When the entire preceding page vanishes, Prev must still move back.
kawoosh.press("<C-w>h")
kawoosh.frame()
for i = 17, 32 do
  kawoosh.cmd("e " .. path(i))
  kawoosh.frame()
  kawoosh.press("ggdd")
  kawoosh.frame()
end
kawoosh.press("<C-w>l")
kawoosh.frame()
kawoosh.cmd("search page prev")
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "01.txt  1")
pcall(kawoosh.fs.remove, dir)
