-- Node actions (docs/design/node-actions.md): `g.` does what the node
-- under the caret means — flip, operator, split and join, quotes,
-- digits, a name's case — the innermost node an action answers for, up to a body;
-- many carets one step, a node inside another's skipped; `.` again,
-- `u` once; `node action NAME N`; a shipped one off by the settings.
local function text() return kawoosh.buf.text() end
local function tree()
  kawoosh.wait(function() return kawoosh.node.root() ~= nil end, 100, "the tree")
end
local function buf(language, s)
  kawoosh.cmd("enew")
  kawoosh.frame()
  kawoosh.buf.set_text(s)
  kawoosh.cmd("syntax " .. language)
  tree()
end
-- The offset of the first `s` in the text, `skip` bytes into it.
local function at(s, skip)
  return assert(text():find(s, 1, true), s) - 1 + (skip or 0)
end
local function act(s, skip, keys)
  kawoosh.buf.set_cursor(at(s, skip))
  kawoosh.frame()
  tree()
  kawoosh.press(keys or "g.")
  kawoosh.frame()
end

-- flip, in three grammars' spellings.
buf("rust", "fn main() {\n    let a = true;\n}\n")
act("true", 3)
kawoosh.test.eq(text(), "fn main() {\n    let a = false;\n}\n", "rust's true")
kawoosh.test.eq(kawoosh.message(), "flip · true")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("false", 3), "the caret kept its place")
act("false")
kawoosh.test.ok(text():find("= true;", 1, true), "and back")
buf("python", "x = True\n")
act("True")
kawoosh.test.eq(text(), "x = False\n", "python's")
buf("yaml", "a: true\n")
act("true")
kawoosh.test.eq(text(), "a: false\n", "yaml's")

-- operator: mirrored, lua's own not-equal, and a type's `<` left be.
buf("rust", "fn f() -> bool {\n    let v: Vec<u8> = w;\n    a < b && c == d\n}\n")
act("==")
kawoosh.test.ok(text():find("c != d", 1, true), "== → !=")
act("&&")
kawoosh.test.ok(text():find("a < b || c", 1, true), "&& → ||")
act("< b")
kawoosh.test.ok(text():find("a > b", 1, true), "< → >")
local before = text()
act("<u8")
kawoosh.test.eq(text(), before, "a type's < is no comparison")
buf("lua", "local x = a == b\n")
act("==")
kawoosh.test.eq(text(), "local x = a ~= b\n", "lua's ~=")

-- split and join: rust, from anywhere in the list but a name (which
-- `case` takes), the caret on the
-- opener after; the trailing comma; back on one line.
buf("rust", "fn main() {\n    f(a, g(b), c);\n}\n")
act(", c")
kawoosh.test.eq(text(), "fn main() {\n    f(\n        a,\n        g(b),\n        c,\n    );\n}\n")
kawoosh.test.eq(kawoosh.message(), "split · arguments")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("f(", 1), "on the opener")
act("        a")
kawoosh.test.eq(text(), "fn main() {\n    f(a, g(b), c);\n}\n", "joined")
-- The innermost list answers first; the Nth up by name.
act("b)", 0, ":node action split 2<CR>")
kawoosh.test.ok(text():find("f(\n", 1, true), "the second list up: f's")
kawoosh.press("u")
kawoosh.frame()
act("b)", 0, ":node action split<CR>")
kawoosh.test.ok(text():find("g(\n", 1, true), "the first: g's")
kawoosh.press("u")
kawoosh.frame()
-- A one-item tuple keeps its comma; a struct literal its spaces.
buf("rust", "fn main() {\n    let t = (\n        1,\n    );\n    let s = S {\n        a: 1,\n    };\n}\n")
act("(\n")
kawoosh.test.ok(text():find("let t = (1,);", 1, true), "(1,)")
act("{\n        a")
kawoosh.test.ok(text():find("S { a: 1 };", 1, true), "S { a: 1 }")
-- A comment in the list: no join, and the climb finds nothing more.
buf("rust", "fn main() {\n    f(\n        a, // why\n        b,\n    );\n}\n")
before = text()
act("(\n")
kawoosh.test.eq(text(), before, "a line comment would swallow b")
kawoosh.test.eq(kawoosh.message(), "no node action here")
-- The climb stops at a body: a closure's does not split the call.
buf("rust", "fn main() {\n    f(|| { x }, y);\n}\n")
before = text()
act(" x }")
kawoosh.test.eq(text(), before, "not from inside the closure's body")
-- Other languages' rules: go's comma, json's none, lua's call and table.
buf("go", "package p\n\nvar x = []int{1, 2}\n")
local unit = kawoosh.buf.indent().unit
act("1,")
kawoosh.test.eq(text(), "package p\n\nvar x = []int{\n" .. unit .. "1,\n" .. unit .. "2,\n}\n", "go")
buf("json", "[1, 2]\n")
unit = kawoosh.buf.indent().unit
act("1,")
kawoosh.test.eq(text(), "[\n" .. unit .. "1,\n" .. unit .. "2\n]\n", "json: no trailing comma")
buf("lua", "f(a, b)\nlocal t = {\n  1,\n  2,\n}\n")
unit = kawoosh.buf.indent().unit
act(", b")
kawoosh.test.ok(text():find("f(\n" .. unit .. "a,\n" .. unit .. "b\n)", 1, true), "a lua call: no trailing comma")
act("{\n")
kawoosh.test.ok(text():find("local t = { 1, 2 }", 1, true), "a lua table joined, padded")

-- quotes: javascript's three, python's prefix, a decline.
buf("javascript", "const s = \"a\";\nconst t = \"it's\";\n")
act("\"a\"", 1)
kawoosh.test.ok(text():find("const s = 'a';", 1, true), "\" → '")
act("'a'", 1)
kawoosh.test.ok(text():find("const s = `a`;", 1, true), "' → `")
act("`a`", 1)
kawoosh.test.ok(text():find("const s = \"a\";", 1, true), "` → \"")
before = text()
act("it's")
kawoosh.test.eq(text(), before, "it's cannot be '…'")
buf("python", "x = f\"a\"\n")
act("a\"")
kawoosh.test.eq(text(), "x = f'a'\n", "the prefix kept")

-- digits.
buf("rust", "fn main() {\n    let n = 1000000u64 + 1000;\n}\n")
act("1000000")
kawoosh.test.ok(text():find("1_000_000u64", 1, true), "grouped, the suffix kept")
act("1_000")
kawoosh.test.ok(text():find("1000000u64", 1, true), "and back")
before = text()
act("1000;")
kawoosh.test.eq(text(), before, "four digits are left")

-- Many carets: one step, one undo; a node inside another's skipped.
buf("rust", "fn main() {\n    let a = true;\n    let b = false;\n}\n")
tree()
kawoosh.buf.set_selections({ { at("true"), at("true") }, { at("false"), at("false"), primary = true } })
kawoosh.frame()
kawoosh.press("g.")
kawoosh.frame()
kawoosh.test.eq(text(), "fn main() {\n    let a = false;\n    let b = true;\n}\n", "both")
kawoosh.test.eq(#kawoosh.buf.selections(), 2, "both carets kept")
kawoosh.press("u")
kawoosh.frame()
kawoosh.test.eq(text(), "fn main() {\n    let a = true;\n    let b = false;\n}\n", "one undo")
buf("rust", "fn main() {\n    f(true, x);\n}\n")
kawoosh.buf.set_selections({ { at("true"), at("true") }, { at(", x"), at(", x"), primary = true } })
kawoosh.frame()
kawoosh.press("g.")
kawoosh.frame()
kawoosh.test.ok(text():find("f(\n        true,\n        x,\n    )", 1, true), "the list split, the flip inside it not")
kawoosh.test.eq(kawoosh.message(), "split · arguments · 1 inside another skipped")

-- `.` does it again elsewhere.
buf("rust", "fn main() {\n    let a = true;\n    let b = true;\n}\n")
act("true")
kawoosh.buf.set_cursor(at("true"))
kawoosh.frame()
tree()
kawoosh.press(".")
kawoosh.frame()
kawoosh.test.eq(text(), "fn main() {\n    let a = false;\n    let b = false;\n}\n", ". flips the next")

-- From visual mode: the selection picks the node, normal mode after.
buf("rust", "fn main() {\n    let a = true;\n}\n")
kawoosh.buf.set_cursor(at("true"))
kawoosh.frame()
kawoosh.press("vl")
kawoosh.press("g.")
kawoosh.frame()
kawoosh.test.eq(text(), "fn main() {\n    let a = false;\n}\n", "visual")
kawoosh.test.eq(kawoosh.mode(), "normal")

-- Off by the settings; a plugin's own action, newest first.
kawoosh.opt("node_actions", { flip = false })
act("false")
kawoosh.test.eq(text(), "fn main() {\n    let a = false;\n}\n", "flip turned off")
kawoosh.opt("node_actions", {})
kawoosh.node.action("shout", {
  languages = { "rust" },
  types = { "false" },
  run = function(n) return n:text():upper() end,
})
act("false")
kawoosh.test.ok(text():find("= FALSE;", 1, true), "a plugin's action before the shipped one")
kawoosh.node.action("shout", nil)

-- `:node actions`: every answer from the caret up, innermost first; the
-- pick acts on the buffer and caret it was opened from.
buf("rust", "fn main() {\n    f(true, x);\n}\n")
kawoosh.buf.set_cursor(at("true"))
kawoosh.frame()
tree()
kawoosh.cmd("node actions")
kawoosh.frame()
kawoosh.test.eq(table.concat(kawoosh.picker.state().rows, " ; "), "flip · true ; split · arguments ; swap_next · arguments")
kawoosh.press("<C-n><CR>")
kawoosh.frame()
kawoosh.test.eq(text(), "fn main() {\n    f(\n        true,\n        x,\n    );\n}\n", "the second picked")

-- Explicit recursive actions from the picker or by name. Preserve the
-- actual JSON tokens, even repeated keys and a number beyond 2^53.
local literal = [=["a  b, [\"}]:\\\u00e9//"]=]
local compact = '{"x":[' .. literal .. ',{"x":9007199254740993,"x":-2.0e+3}],"empty":[{},[]]}\n'
buf("json", compact)
unit = kawoosh.buf.indent().unit
local expanded = table.concat({
  "{", unit .. '"x": [', unit:rep(2) .. literal .. ",", unit:rep(2) .. "{",
  unit:rep(3) .. '"x": 9007199254740993,', unit:rep(3) .. '"x": -2.0e+3',
  unit:rep(2) .. "}", unit .. "],", unit .. '"empty": [',
  unit:rep(2) .. "{},", unit:rep(2) .. "[]", unit .. "]", "}", "",
}, "\n")
act("{", 0, "g:")
kawoosh.test.eq(table.concat(kawoosh.picker.state().rows, " ; "), "split · object ; expand · object ; compact · object")
kawoosh.press("<C-n><CR>")
kawoosh.frame()
kawoosh.test.eq(text(), expanded, "nested JSON expanded in the picker")
act("9007", 0, ":node action compact 3<CR>")
kawoosh.test.eq(text(), compact, "the third enclosing list compacted without re-encoding")
kawoosh.press("u")
kawoosh.frame()
kawoosh.test.eq(text(), expanded, "one undo for the whole subtree")
buf("json", '  {"a":[1,2],"b":[]}\n')
act("[", 0, ":node action expand<CR>")
kawoosh.test.eq(text(), '  {"a":[\n  ' .. unit .. '1,\n  ' .. unit .. '2\n  ],"b":[]}\n', "only this array")
kawoosh.test.ok(not kawoosh.json.valid("[1, 2,]"))
buf("jsonc", "[1e+400, 2,]\n")
act("[", 0, ":node action compact<CR>")
kawoosh.test.eq(text(), "[1e+400,2,]\n", "JSONC keeps its trailing comma")
for _, depth in ipairs({ 1, 160 }) do
  local open, close = ("["):rep(depth), ("]"):rep(depth)
  buf("json", open .. "1e+400, 2.0e+3" .. close)
  act("[", 0, ":node action compact<CR>")
  kawoosh.test.eq(text(), open .. "1e+400,2.0e+3" .. close, "no conversion or decoder depth limit")
end
for _, unsafe in ipairs({ "[1, // a\n 2]\n", "[1,,2]\n", "[1e+, 2]\n" }) do
  buf("json", unsafe)
  act("[", 0, ":node action compact<CR>")
  kawoosh.test.eq(text(), unsafe, "comments and errors left alone")
end
local wide = "[" .. ('{"a":[1,2,{"b":true}]},'):rep(2000) .. "null]\n"
buf("json", wide)
act("[", 0, ":node action expand<CR>")
kawoosh.test.ok(#text() > #wide * 2, "a large nested array expanded")
act("[", 0, ":node action compact<CR>")
kawoosh.test.ok(text() == wide, "large JSON round trip")
local deep = ("["):rep(1000) .. "0" .. ("]"):rep(1000)
buf("json", deep)
act("0", 0, "g:")
local rows = kawoosh.picker.state().rows
kawoosh.test.ok(#rows >= 3 and #rows < 150, "bounded picker on deeply nested JSON")
kawoosh.press("<C-n><CR>")
kawoosh.frame()
kawoosh.test.eq(text(), deep:gsub("0", "\n" .. unit .. "0\n"), "materialise only the chosen expansion")

-- Swap whole arguments, keeping whitespace, the trailing comma and
-- the caret's place within its argument. Undo or swap back.
local call = "fn f() {\n    f(\n        nested(a, b),\n        x,\n    );\n}\n"
buf("rust", call)
act("nested", 2, ":node action swap_next<CR>")
kawoosh.test.eq(text(), "fn f() {\n    f(\n        x,\n        nested(a, b),\n    );\n}\n")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("nested", 2), "the caret follows the argument")
kawoosh.press("u")
kawoosh.frame()
kawoosh.test.eq(text(), call, "one undo for a swap")
act("x,", 0, ":node action swap_prev<CR>")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("x,"), "the caret also follows a move back")
act("x,", 0, ":node action swap_next<CR>")
kawoosh.test.eq(text(), call)
buf("javascript", "f(a, /* why */ b)\n")
act("a,", 0, ":node action swap_next<CR>")
kawoosh.test.eq(text(), "f(a, /* why */ b)\n", "leave a comment between items alone")
buf("python", "f(a, b=1)\n")
act("a,", 0, ":node action swap_next<CR>")
kawoosh.test.eq(text(), "f(a, b=1)\n", "keep positional arguments before keywords")
local go = "package p\nfunc f() { append(dst, src...) }\n"
buf("go", go)
act("dst", 0, ":node action swap_next<CR>")
kawoosh.test.eq(text(), go, "a Go variadic argument must stay last")
act("src", 0, ":node action swap_prev<CR>")
kawoosh.test.eq(text(), go, "variadic argument cannot move left")
buf("javascript", "f(a, bb, c, ddd)\n")
kawoosh.buf.set_selections({ { at("a"), at("a") }, { at("c"), at("c"), primary = true } })
kawoosh.frame()
kawoosh.cmd("node action swap_next")
kawoosh.frame()
kawoosh.test.eq(text(), "f(bb, a, ddd, c)\n", "two disjoint swaps in one list")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("c"), "primary caret follows the second swap")
kawoosh.press("u")
kawoosh.frame()
kawoosh.test.eq(text(), "f(a, bb, c, ddd)\n", "one undo for both swaps")
-- The first swap wins an overlap. Its other item can have a caret
-- whose own request was skipped, or no further neighbour at all.
for _, case in ipairs({
  { "swap_next", "a", "bb", 0 },
  { "swap_next", "a", "bb", 1 },
  { "swap_prev", "c", "bb", 1 },
  { "swap_prev", "bb", "a", 0 },
  { "swap_next", "a", ",", 0 },
}) do
  local action, other, primary, offset = table.unpack(case)
  local original = "f(a, bb, c)\n"
  buf("javascript", original)
  local x, y = at(other), at(primary, offset)
  kawoosh.buf.set_selections({ { x, x }, { y, y, primary = true } })
  kawoosh.frame()
  kawoosh.cmd("node action " .. action)
  kawoosh.frame()
  kawoosh.test.eq(text(), "f(bb, a, c)\n")
  kawoosh.test.eq(kawoosh.buf.cursor().offset, at(primary, offset), "primary follows " .. primary)
  local sels = kawoosh.buf.selections()
  kawoosh.test.eq(#sels, 2)
  for _, s in ipairs(sels) do
    if not s.primary then kawoosh.test.eq(s.head, at(other), "other follows " .. other) end
  end
  kawoosh.press("u")
  kawoosh.frame()
  kawoosh.test.eq(text(), original)
  kawoosh.test.eq(kawoosh.buf.cursor().offset, y)
end
buf("json", '{"a":[1,2],"b":3}\n')
act('"a"', 1, ":node action swap_next<CR>")
kawoosh.test.eq(text(), '{"b":3,"a":[1,2]}\n', "a key moves with its value")

-- A list a user adds to `split`'s table is split.
kawoosh.node_actions.lists.rust.token_tree = { trailing = false }
buf("rust", "fn main() {\n    m!(a, b);\n}\n")
act(", b")
kawoosh.test.eq(text(), "fn main() {\n    m!(\n        a,\n        b\n    );\n}\n", "a macro's tokens, added")
kawoosh.node_actions.lists.rust.token_tree = nil

-- nu: commas optional — a list's items are its nodes, apart by a space
-- on one line, a record's and a signature's by a comma, all without
-- on lines of their own; a table's head keeps its `;`; `opr`'s
-- operators and nu's own; `"` ↔ `'`, a backquoted word left; digits;
-- the climb stops at a closure.
buf("nu", "let x = [1 2 3]\nlet r = {a: 1, b: 2}\n")
unit = kawoosh.buf.indent().unit
act("2 3")
kawoosh.test.eq(text(), "let x = [\n" .. unit .. "1\n" .. unit .. "2\n" .. unit .. "3\n]\nlet r = {a: 1, b: 2}\n", "a nu list split without commas")
act("2\n")
kawoosh.test.ok(text():find("let x = [1 2 3]\n", 1, true), "joined by spaces")
act(": 2")
kawoosh.test.ok(text():find("{\n" .. unit .. "a: 1\n" .. unit .. "b: 2\n}", 1, true), "a record split, its commas shed")
act(": 2")
kawoosh.test.ok(text():find("{a: 1, b: 2}", 1, true), "joined by commas")
buf("nu", "def f [a: int, b = 2, --flag] { $a }\n")
unit = kawoosh.buf.indent().unit
act("= 2")
kawoosh.test.ok(text():find("[\n" .. unit .. "a: int\n" .. unit .. "b = 2\n" .. unit .. "--flag\n]", 1, true), "a signature split")
act("= 2")
kawoosh.test.ok(text():find("[a: int, b = 2, --flag]", 1, true), "and joined")
buf("nu", "let t = [[a b]; [1 2] [3 4]]\n")
unit = kawoosh.buf.indent().unit
act("3 4", 1)
kawoosh.test.ok(text():find("[\n" .. unit .. "3\n" .. unit .. "4\n]]", 1, true), "the inner row first")
act("3\n")
kawoosh.test.ok(text():find("[3 4]]", 1, true), "and joined")
act(";")
kawoosh.test.ok(text():find("[\n" .. unit .. "[a b];\n" .. unit .. "[1 2]\n" .. unit .. "[3 4]\n]", 1, true), "the table from its `;`: the head keeps it")
act(";")
kawoosh.test.ok(text():find("[[a b]; [1 2] [3 4]]", 1, true), "and joined by spaces")
buf("nu", "each {|x| $x } | [$a {|y| $y } 2]\n")
act("$y")
kawoosh.test.eq(kawoosh.message(), "no node action here", "a caret in a closure reaches no list around it")
buf("nu", "if $a == $b and $c =~ 'x' { 1 }\nlet y = 'a' in [1]\n")
act("==")
kawoosh.test.ok(text():find("$a != $b", 1, true), "nu's ==")
act("and")
kawoosh.test.ok(text():find("$b or $c", 1, true), "and → or")
act("=~")
kawoosh.test.ok(text():find("$c !~ 'x'", 1, true), "=~ → !~")
act("in [")
kawoosh.test.ok(text():find("'a' not-in [1]", 1, true), "in → not-in")
buf("nu", "let s = \"hi\"\nlet u = `hi there`\nlet n = 1000000\n")
act("hi\"", 1)
kawoosh.test.ok(text():find("let s = 'hi'", 1, true), "\" → '")
act("'hi'", 1)
kawoosh.test.ok(text():find("let s = \"hi\"", 1, true), "and back")
act("hi there")
kawoosh.test.ok(text():find("`hi there`", 1, true), "a backquoted word is left")
act("1000000", 2)
kawoosh.test.ok(text():find("1_000_000", 1, true), "nu's digits")

-- case: a name's style cycled, this occurrence only — snake, camel,
-- Pascal, SCREAMING, back; the words found where the case turns; what
-- leads and trails kept; kebab where a name may hold a `-`. A name in a
-- list is the name's, not the list's.
buf("rust", "fn main() {\n    let parse_http2_request = 1;\n}\n")
act("parse", 2)
kawoosh.test.eq(text(), "fn main() {\n    let parseHttp2Request = 1;\n}\n", "snake → camel")
kawoosh.test.eq(kawoosh.message(), "case · identifier")
kawoosh.test.eq(kawoosh.buf.cursor().offset, at("parse", 2), "the caret kept its place")
act("parse")
kawoosh.test.ok(text():find("let ParseHttp2Request", 1, true), "→ Pascal")
act("Parse")
kawoosh.test.ok(text():find("let PARSE_HTTP2_REQUEST", 1, true), "→ SCREAMING")
act("PARSE")
kawoosh.test.ok(text():find("let parse_http2_request", 1, true), "→ snake: rust has no kebab")
buf("javascript", "const parseHTTPRequest = this.#raw_body;\n")
act("parse")
kawoosh.test.ok(text():find("const ParseHttpRequest", 1, true), "an acronym is a word")
act("raw")
kawoosh.test.ok(text():find("this.#rawBody", 1, true), "a private field's # kept")
buf("python", "def __init__(self, _x): pass\n")
act("_x")
kawoosh.test.ok(text():find("_X)", 1, true), "a lone word: Pascal next, its _ kept")
buf("rust", "fn main() {\n    f(a, b);\n}\n")
act("b)")
kawoosh.test.eq(text(), "fn main() {\n    f(a, B);\n}\n", "a name in a list: case, not split")
buf("nu", "def my_cmd [--long_flag] { let my_var = 1 }\n")
for _ = 1, 4 do act("def ", 4) end
kawoosh.test.ok(text():find("def my-cmd", 1, true), "a nu command's kebab, after SCREAMING")
act("def ", 4)
kawoosh.test.ok(text():find("def my_cmd", 1, true), "and round to snake")
for _ = 1, 4 do act("--", 2) end
kawoosh.test.ok(text():find("[--long-flag]", 1, true), "a flag's, its -- kept")
for _ = 1, 4 do act("let ", 4) end
kawoosh.test.ok(text():find("let my_var", 1, true), "a variable has none: round to snake in four")
before = text()
buf("python", "def __init__(self): pass\n")
act("init")
kawoosh.test.eq(text(), "def __init__(self): pass\n", "a dunder is left")

-- User actions may replace just part of their node. Outside carets
-- remain on the same text, including a caret after a shrinking edit.
kawoosh.node.action("null_first", {
  types = { "array" },
  run = function(n)
    return { from = n.from + 1, to = n.from + 6, text = "null" }
  end,
})
for _, mark in ipairs({ "[", "]" }) do
  buf("json", "[false, true]\n")
  act(mark)
  kawoosh.test.eq(text(), "[null, true]\n", "a subrange without an explicit cursor")
  kawoosh.test.eq(kawoosh.buf.cursor().offset, at(mark), "still on " .. mark)
end
kawoosh.node.action("null_first", nil)
