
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

for _, how in ipairs({"edits", "selections"}) do
    change("xxxZ", "")
    for _, at in ipairs({1, 0}) do
        if how == "edits" then
            kawoosh.buf.edits({}, nil, {carets = {{at = at}}})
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
