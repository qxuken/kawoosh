-- `kawoosh.formatter(name, def)` with a `run` (docs/design/formatters.md):
-- a formatter written in Lua, answering at once (the text returned) or
-- later (`done`, from a slow job's end); a failure said; its probe read
-- for the indent like any formatter's; `kawoosh.format()`.
local dir = os.tmpname()
os.remove(dir)
dir = dir .. "-formatter"
kawoosh.fs.create(dir, true)
local file = kawoosh.fs.join(dir, "a.ts")
kawoosh.fs.write(file, "if (a) {\nb;\n}\n")
kawoosh.fs.write(kawoosh.fs.join(dir, ".upperrc"), "")

-- At once: the text returned.
kawoosh.formatter("upper", {
  languages = { "typescript" },
  when = { ".upperrc" },
  run = function(ctx, text)
    assert(ctx.path == file, ctx.path)
    assert(ctx.language == "typescript")
    return text:upper()
  end,
})
kawoosh.cmd("e " .. file)
kawoosh.frame()
kawoosh.cmd("format")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "IF (A) {\nB;\n}\n", "returned at once")
kawoosh.test.eq(kawoosh.message(), "formatted with upper (2 edits)")

-- Later: `done` from a process's end.
local later_exits = 0
kawoosh.formatter("later", {
  languages = { "typescript" },
  run = function(_, text, done)
    -- Run a known command directly: the user's shell may be PowerShell,
    -- where `true` is no command and a profile can delay its startup.
    kawoosh.spawn({ "sh", "-c", "exit 0" }, {
      on_exit = function(code)
        later_exits = later_exits + 1
        kawoosh.test.eq(code, 0, "the formatter's background job succeeded")
        done(text .. "// later\n")
      end,
    })
  end,
})
kawoosh.format(nil, { with = "later" })
kawoosh.wait(function() return kawoosh.buf.text():find("// later", 1, true) ~= nil end,
  nil, "the slow formatter's answer")
kawoosh.frame(2)
kawoosh.test.eq(later_exits, 1, "the background job completes exactly once")

-- A failure, said; the text as it was.
kawoosh.formatter("bad", {
  languages = { "typescript" },
  run = function(_, _, done) done(nil, "cannot parse") end,
})
local before = kawoosh.buf.text()
kawoosh.cmd("format bad")
kawoosh.frame()
kawoosh.test.eq(kawoosh.message(), "not formatted: bad: cannot parse")
kawoosh.test.eq(kawoosh.buf.text(), before)

-- Its probe is read like any formatter's: three spaces here.
kawoosh.formatter("upper", {
  languages = { "typescript" },
  when = { ".upperrc" },
  probe = { typescript = "if (a) {\nb;\n}\n" },
  run = function(_, text) return (text:gsub("\nb;", "\n   b;")) end,
})
kawoosh.frame()
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.indent().shiftwidth, 3, "the Lua formatter's indent")

-- Save As formats for the destination while the buffer still has its old name.
local target = kawoosh.fs.join(dir, "b.ts")
kawoosh.formatter("pathfmt", {
  languages = { "typescript" },
  when = { ".upperrc" },
  run = function(ctx) return ctx.path end,
})
kawoosh.cmd("set language.typescript.format_on_save=true")
kawoosh.cmd("set language.typescript.formatter=pathfmt")
kawoosh.frame()
kawoosh.cmd("w " .. target)
kawoosh.frame(2)
kawoosh.test.eq(kawoosh.fs.read(target), target, "the Lua formatter sees the destination")
-- Save As changes identity even when the document version stays put.
local reply
kawoosh.formatter("delayed", {
  languages = { "typescript" },
  run = function(_, _, done) reply = done end,
})
kawoosh.cmd("format delayed")
kawoosh.frame()
local before = kawoosh.buf.text()
kawoosh.cmd("w! " .. kawoosh.fs.join(dir, "c.ts"))
kawoosh.frame()
reply("stale result")
kawoosh.frame(2)
kawoosh.test.eq(kawoosh.buf.text(), before, "an old path's reply cannot edit the new file")
kawoosh.fs.remove(dir)
