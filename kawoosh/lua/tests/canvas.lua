-- With no text in the view, the pane still needs an accessible name.
-- The harness fails the test on any kui warning.
local laid_out
kawoosh.view("canvas_probe", function()
  local layer = drawing(function(p)
    p:segment(0, 12, 32, 4, 1, 0xffffffff)
  end)
  return canvas { width = 32, height = 16, layers = { layer }, on_layout = { kind = "size" } }
end, function(ev)
  if ev.kind == "size" then laid_out = ev.layout end
end)

kawoosh.cmd("view canvas_probe")
kawoosh.frame(3)
assert(laid_out and laid_out.w == 32 and laid_out.h == 16, "the canvas filled its box")
