-- Refreshing pages should keep progressing through surviving files.
local dir = os.tmpname()
os.remove(dir)
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
for i = 1, 35 do
  kawoosh.fs.write(kawoosh.fs.join(dir, ("%02d.txt"):format(i)), "alpha sample\n")
end
local function settle()
  kawoosh.frame(2)
  kawoosh.wait(function() return not kawoosh.search_ui.state().running end, 400, "paging")
  kawoosh.frame(2)
end
kawoosh.cmd("cd " .. dir)
kawoosh.frame()
kawoosh.cmd("e 17.txt")
kawoosh.frame()
kawoosh.cmd("search project alpha")
settle()
kawoosh.press("<Tab>beta<C-j><C-w>h")
kawoosh.frame()
kawoosh.press("ggdd<C-w>l")
kawoosh.frame()
kawoosh.cmd("search page next")
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "18.txt  1")

-- Losing the entire last page should leave us on the preceding one.
for _, name in ipairs { "34.txt", "35.txt" } do
  kawoosh.press("<C-w>h")
  kawoosh.frame()
  kawoosh.cmd("e " .. name)
  kawoosh.frame()
  kawoosh.press("ggdd<C-w>l")
  kawoosh.frame()
end
kawoosh.cmd("search page next")
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "18.txt  1")

-- A deleted panel has no live page to splice into a replacement.
kawoosh.cmd("bd")
kawoosh.frame(2)
-- Even a direct invocation from a plugin cannot splice an absent page.
kawoosh.search_ui.replace(false)
kawoosh.frame(2)
kawoosh.test.eq(kawoosh.search_ui.state().replaced, false)
kawoosh.cmd("search project")
settle()
kawoosh.press("<C-j>")
kawoosh.frame()
kawoosh.cmd("search replace all")
kawoosh.frame(2)
kawoosh.test.ok(kawoosh.message():find("nothing to replace", 1, true), kawoosh.message())
kawoosh.test.ok(kawoosh.message():find(":search run", 1, true), kawoosh.message())
kawoosh.test.eq(kawoosh.search_ui.state().status, "No search yet · :search run to refresh")
kawoosh.test.eq(kawoosh.search_ui.state().replaced, false)
kawoosh.cmd("search run")
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "01.txt  1")

-- A failed later stage still permits reading the previous answer
-- after an excerpt edit, without authorizing replacement.
kawoosh.cmd("search query")
kawoosh.frame()
kawoosh.press("<A-a><A-k><A-r>[<CR>")
settle()
kawoosh.test.ok(kawoosh.search_ui.state().stages[2].err)
kawoosh.press("<C-j>ggj0iX<Esc>")
kawoosh.frame()
kawoosh.cmd("search page next")
settle()
kawoosh.test.eq(kawoosh.buf.line(1), "18.txt  1")
kawoosh.cmd("search replace all")
kawoosh.frame(2)
kawoosh.test.eq(kawoosh.search_ui.state().replaced, false)

-- A late answer cannot resurrect the deleted panel or authorize edits.
local finish
kawoosh.search_ui.kind("delayed", { run = function(prev, stage, done)
  finish = function() done(prev) end
end })
kawoosh.cmd("search query")
kawoosh.frame()
kawoosh.press("<A-k><A-k><CR>") -- keep -> drop -> delayed
kawoosh.wait(function() return finish ~= nil end, 400, "delayed stage")
kawoosh.press("<C-j>")
kawoosh.frame()
-- Moving a match during the worker run invalidates even the first page.
kawoosh.press("<C-w>h")
kawoosh.frame()
kawoosh.cmd("e 01.txt")
kawoosh.frame()
kawoosh.press("ggOone<CR>two<CR>three<Esc>")
kawoosh.frame()
kawoosh.cmd("w")
kawoosh.frame()
kawoosh.press("<C-w>l")
kawoosh.frame()
finish()
settle()
kawoosh.cmd("search replace all")
kawoosh.frame(2)
kawoosh.test.ok(kawoosh.message():find("Results changed", 1, true), kawoosh.message())
kawoosh.test.eq(kawoosh.search_ui.state().replaced, false)
finish = nil
kawoosh.cmd("search run")
kawoosh.wait(function() return finish ~= nil end, 400, "second delayed stage")
kawoosh.cmd("bd")
kawoosh.frame(2)
finish()
kawoosh.frame(2)
for _, buffer in ipairs(kawoosh.buf.list()) do
  kawoosh.test.ok(kawoosh.buf.name(buffer) ~= "*search*", "deleted panel returned")
end
pcall(kawoosh.fs.remove, dir)
