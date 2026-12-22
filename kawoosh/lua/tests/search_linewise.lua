local function press(keys)
  kawoosh.press(keys)
  kawoosh.frame(2)
end

-- The CRLF under the caret belongs to the selected line.
for _, ending in ipairs({"\n", "\r\n"}) do
  kawoosh.cmd("enew")
  kawoosh.frame()
  kawoosh.buf.set_text("alpha β" .. ending .. "second" .. ending)
  kawoosh.frame()
  for _, keys in ipairs({"gg0$lV", "gg0v$l"}) do
    kawoosh.press(keys)
    kawoosh.frame()
    press("<Space>ss")
    kawoosh.test.eq(kawoosh._field("lua:search/find").text, "alpha β")
    press("<C-c>")
  end
end
