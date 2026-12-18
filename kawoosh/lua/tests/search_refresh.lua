-- Only a completed search whose inputs still match the bar may edit files.
local dir = os.tmpname()
os.remove(dir)
dir = dir .. "-refresh"
kawoosh.fs.create(kawoosh.fs.join(dir, ".git"), true)
local function write(p, s) kawoosh.fs.write(kawoosh.fs.join(dir, p), s) end
write("app.txt", "alpha approved\nbeta draft\n")
write("tests.txt", "alpha draft\nbeta approved\n")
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

-- Removing the sole stage clears the results and disables replacement.
kawoosh.cmd("search project alpha")
settled()
press("<Tab>GONE<A-x>")
press("<A-CR>")
kawoosh.test.eq(text("app.txt"), "alpha approved\nbeta draft\n")
kawoosh.test.eq(text("*search*"), "nothing searched yet\n")
kawoosh.test.ok(kawoosh.message():find("nothing to replace", 1, true), kawoosh.message())

-- Both ways to replace wait for a changed Exclude to be submitted.
kawoosh.cmd("search project alpha")
settled()
press("<Tab><Tab><Tab>tests.txt")
kawoosh.test.eq(kawoosh.search_ui.state().status, "Filters changed · Enter to refresh")
press("<A-CR>")
kawoosh.cmd("search replace one")
kawoosh.frame()
kawoosh.test.eq(text("app.txt"), "alpha approved\nbeta draft\n")
kawoosh.test.eq(text("tests.txt"), "alpha draft\nbeta approved\n")
press("<CR>")
settled()
press("<A-CR>")
kawoosh.test.eq(text("app.txt"), "GONE approved\nbeta draft\n")
kawoosh.test.ok(kawoosh.message():find("1 match replaced in 1 file", 1, true), kawoosh.message())
press("<C-j>u")
kawoosh.cmd("search query")
kawoosh.frame()
kawoosh.field_set("search", "exclude", "")
kawoosh.field_set("search", "replace", "")
kawoosh.frame()

-- Submitting Keep must pick up an edit made before adding the stage.
kawoosh.cmd("search project alpha")
settled()
press("<C-u>beta<A-a>")
press("<A-k>approved<CR>")
settled()
press("<Tab>GONE<A-CR>")
kawoosh.test.eq(text("app.txt"), "alpha approved\nbeta draft\n")
kawoosh.test.eq(text("tests.txt"), "alpha draft\nGONE approved\n")
pcall(kawoosh.fs.remove, dir)
