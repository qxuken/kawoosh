
-- Drive the bundled pairs bindings, including their delegated commands.
local function change(text, keys)
    kawoosh.cmd("enew")
    kawoosh.frame()
    kawoosh.buf.set_text(text)
    kawoosh.frame()
    kawoosh.press("gg0V<Space>vbpx<CR><CR>c" .. keys)
    kawoosh.frame()
end

change("xxx", "X<BS>Y<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "YYY")
change("xxx", "<CR>X<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "\nX\nX\nX")

for _, how in ipairs({"edits", "selections", "cursor"}) do
    change("xxxZ", "")
    for _, at in ipairs({1, 0}) do
        if how == "edits" then
            kawoosh.buf.edits({}, nil, {carets = {{at = at}}})
        elseif how == "cursor" then
            kawoosh.buf.set_cursor(at)
        else
            kawoosh.buf.set_selections({{at, at}})
        end
        kawoosh.frame()
    end
    kawoosh.press("Q<Esc>")
    kawoosh.frame()
    kawoosh.test.eq(kawoosh.buf.text(), "QZ")
end

change("xxx", "(Y)<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "(Y)(Y)(Y)")
change("xxx", "(<BS>Y<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "YYY")
change("xxx", ")Y<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), ")Y)Y)Y")

-- A regional indicator before the replacement may join the first
-- character typed, but Backspace only removes what each site received.
for _, input in ipairs({"🇺", "🇺🇸"}) do
    change("🇬xx", input .. "<BS>Q<Esc>")
    kawoosh.test.eq(kawoosh.buf.text(), "🇬QQ")
    kawoosh.press("u.")
    kawoosh.frame()
    kawoosh.test.eq(kawoosh.buf.text(), "🇬QQ")
end

-- Removing the selection temporarily joins the neighboring indicators.
change("🇺xx🇸", "Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇺QQ🇸")
change("🇺x🇸", "Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇺Q🇸")

-- The following letter prevents automatic closing. Even temporarily
-- distinct carets still belong to the same change through correction.
change("AxxxB", "(<BS>Y<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "AYYYB")
kawoosh.press("u.")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "AYYYB")
for _, keys in ipairs({")<BS>Y", "X<C-w>Y", "X<C-u>Y"}) do
    change("xxx", keys .. "<Esc>")
    kawoosh.test.eq(kawoosh.buf.text(), "YYY")
    kawoosh.press("u.")
    kawoosh.frame()
    kawoosh.test.eq(kawoosh.buf.text(), "YYY")
end

-- Corrections through pairs must not reset the start of typed text.
for _, key in ipairs({"(", ")"}) do
    change("🇬xx", "🇺" .. key .. "<BS><BS>Q<Esc>")
    kawoosh.test.eq(kawoosh.buf.text(), "🇬QQ")
    kawoosh.press("u.")
    kawoosh.frame()
    kawoosh.test.eq(kawoosh.buf.text(), "🇬QQ")
end
change("axxx", utf8.char(0x301) .. ")<BS><BS>Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "aQQQ")

-- A forward erase acts on the insertion sites, even inside a flag.
change("AxxxB", "<Del>Z<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "AZZZ")
change("🇺x🇸", "<Del>Z<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇺Z")

-- Equal-position sites retain their primary through a plugin edit.
kawoosh.cmd("enew")
kawoosh.frame()
kawoosh.buf.set_text("xxxx")
kawoosh.frame()
kawoosh.press("gg0V<Space>vbpx<CR><CR>)c(")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "()()()()")
kawoosh.test.ok(kawoosh.buf.selections()[2].primary)
kawoosh.press("<Esc>,")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.cursor().offset, 2)

change("🇬xx", ")<BS>)<BS>🇺<BS>Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇬QQ")
change("AxxxB", "<D-Del>Z<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "AZZZ")
change("🇺x🇸", "<D-Del>Z<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇺Z")

change("AxxB", "🇬<Esc>x")
kawoosh.test.eq(kawoosh.buf.text(), "AB")

-- Distinct replacements can also join a neighboring grapheme.
change("ax bx", utf8.char(0x301) .. "<BS>Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "aQ bQ")
change("🇬x x", "🇺<BS>Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇬Q Q")
change("x🇸 x🇸", "🇺Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "🇺Q🇸 🇺Q🇸")

change("xx", "A<Del>é<BS>Q<Esc>")
kawoosh.test.eq(kawoosh.buf.text(), "AQQ")

-- Plugin order cannot change which original bytes Backspace preserves.
for _, order in ipairs({{2, 1, 1}, {1, 1, 2}}) do
    kawoosh.cmd("enew")
    kawoosh.frame()
    kawoosh.buf.set_text("ab")
    kawoosh.frame()
    kawoosh.press("i")
    kawoosh.frame()
    kawoosh.buf.edits({}, nil, {typing = true, carets = {
        {at = order[1]}, {at = order[2], primary = true}, {at = order[3]},
    }})
    kawoosh.frame()
    local sites = kawoosh.buf.selections(nil, true)
    kawoosh.test.eq(#sites, 3)
    kawoosh.test.eq(sites[1].head, 1)
    kawoosh.test.eq(sites[2].head, 1)
    kawoosh.test.eq(sites[3].head, 2)
    kawoosh.test.ok(sites[order[1] == 2 and 1 or 2].primary)
    kawoosh.press(utf8.char(0x301) .. "<BS><Esc>")
    kawoosh.frame()
    kawoosh.test.eq(kawoosh.buf.text(), "ab")
end

-- Reordering an existing set must not permute its document-ordered starts.
kawoosh.cmd("enew")
kawoosh.frame()
kawoosh.buf.set_text("ab")
kawoosh.frame()
kawoosh.press("i")
kawoosh.frame()
for _, offsets in ipairs({{1,1,2}, {2,1,1}}) do
    kawoosh.buf.edits({}, nil, {typing = true, carets = {
        {at = offsets[1]}, {at = offsets[2]}, {at = offsets[3]},
    }})
    kawoosh.frame()
end
kawoosh.press(utf8.char(0x301) .. "<BS><Esc>")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "ab")

-- A pair under the first caret does not change what Backspace means
-- at a second caret following a combining cluster.
kawoosh.cmd("enew")
kawoosh.frame()
kawoosh.buf.set_text("()\ne" .. utf8.char(0x301) .. "x")
kawoosh.frame()
kawoosh.press("<C-j>li<BS><Esc>")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "\nx")

-- Starting Insert directly between adjacent pairs can make the sites coincide.
kawoosh.cmd("enew")
kawoosh.frame()
kawoosh.buf.set_text("()()")
kawoosh.frame()
kawoosh.buf.set_selections({{1,1}, {3,3}})
kawoosh.frame()
kawoosh.press("i<BS>Q<Esc>")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), "QQ")

-- The paired delimiters may share a grapheme with neighboring text.
kawoosh.cmd("enew")
kawoosh.frame()
kawoosh.buf.set_text(utf8.char(0x600))
kawoosh.frame()
kawoosh.press("A(<BS><Esc>")
kawoosh.frame()
kawoosh.test.eq(kawoosh.buf.text(), utf8.char(0x600))
