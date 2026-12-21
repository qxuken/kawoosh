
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
