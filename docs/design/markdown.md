# The markdown buffer: the source, rendered

Status: decided 2026-09-21 (roadmap step 9), built 2026-09-23 (step 17;
"Built" at the end says where it departed); the "markdown,
the fancy buffer" item of the roadmap's buffers track and the buffer
[kui.md](kui.md) Decision 13 left for its own decision. Its kui half
turned out to be there already: what D13 asked of kui — a per-run size
and weight on `rich_text` — is answered by what a row already is (one
`rich_text` node with its own `TextStyle`, so a heading row has its own
size) and by what a span has carried since kui's C22 (`bold`, `italic`,
`underline`, `strikethrough`, `bg`). What this buffer needs of kui that
the plain pane does not use is soft wrap on a row (`wrap = word`, and
`Ui::caret_rect` for the caret on a wrapped row — kui.md's "road to
soft wrap") and the `image` node. Both exist; the round's first day
verifies the three doors headless (Build order). No kui round comes
first. Each decision keeps the alternative it beat.

## The thesis

"Rendered" here is not a preview: not obsidian's reading view, not
vscode's split, not a browser. It is the buffer itself drawn with its
marks hidden and its structure given weight — typora's and obsidian's
live preview, nvim's conceal — while the text under it stays the
source: the same `Buffer`, the same motions, `:w` writes what `:e`
read, search runs over the bytes, the undo tree is the file's, marksman
speaks LSP to it. The line the caret is on shows its source, so the
marks are editable where they are and the caret never stands in a
hidden byte.

Why not a preview pane: it doubles nothing useful. The eye is on the
edit; a second pane is a second place to look, and the moment it is
scrolled to the same paragraph it is this buffer with a lag.

What the plain pane cannot do, and this one must: draw a row larger
than the others, hide bytes out of a row's columns while a click still
lands on the right byte, and wrap a paragraph — prose is long lines,
and a long line scrolled sideways is what makes a markdown file
unreadable in a code editor today.

## Decisions

### 1. A way of drawing the buffer, not a buffer kind

`markdown.render` is a setting, `true` by default for the markdown
language; `:set -markdown.render` turns it off and `markdown toggle`
(`<leader>cr`, *render*, under the code group) flips it. When it holds
and the buffer's language is markdown, `rows::emit_line` reads a
`Rendered` for the line (a new `kawoosh/src/markdown.rs`) and draws
from it; otherwise the row is what it is today. Nothing else in the
editor knows: the buffer, the file, the histories, the LSP, the picker's
preview (which is the plain pane's rows) are unchanged.

*Beat:* a rendered buffer kind — a `*preview*` scratch re-rendered on
change, in a split or a browser (markdown-preview.nvim's shape): the
pane that is never the one being edited.

### 2. The runs are the grammar's; nothing parses twice

The ts thread already yields the runs (kui.md D13): `Heading`,
`Strong`, `Emphasis`, `Link`, `Raw`, and tree-sitter-md's markers as
`Punctuation` (`@punctuation.special` for `#`, list markers and the
fence's backticks; `@punctuation.delimiter` for `*`, `_`, the link's
brackets and parentheses), the inline grammar injected into every
paragraph and a fence's language into its content. `Rendered` reads
those runs and the line's text and produces three things per row:

- **the spans** — `Strong` → `bold`, `Emphasis` → `italic`, `Link`'s
  label → `underline`, `Raw` (a code span) → a `bg` of the panel
  colour, the injected language's tokens as their colours;
- **the row's size** — a `Heading` row by its level (the count of
  leading `#`; a setext heading by its underline's character), from
  `markdown.heading` (`{ 1.6, 1.35, 1.15, 1.0 }`, h4 and below at the
  body size, bold); everything else the body;
- **the fold table** — byte ranges of the row drawn as something
  else: the marks hidden (`""`), a list's `-` `*` `+` drawn `•`, `[ ]`
  and `[x]` drawn as the shipped Nerd Font's boxes (`U+F0131`, and
  `U+F0C52` in the links' accent — `☐` `☑` until 2026-09-27, which few
  monospaced faces have, so a fallback drew them thin and small), `[-]`
  opening an item a struck box (`U+F12ED`, the item's text dim; Built,
  2026-10-16), a blockquote's `>` a bar in the margin
  colour, a fence's opening and closing lines a thin rule with the
  info string dim, a link's destination hidden with its parentheses,
  `---` a rule across the row.

`Drawn` (rows.rs) grows from a one-for-one mapping (tabs to spaces,
spaces to NBSP) to a table, so a click's x → byte and a byte → x still
answer through it; the plain pane's table is the identity.

*Beat:* a markdown parser in kawoosh (pulldown-cmark) — a second
opinion of the text beside the grammar's, disagreeing at the edges (a
fence inside a list, an emphasis across a link), without the
injections the grammar already has.

### 3. The caret's line is the source

Every line holding a selection's head — every caret's line, in every
mode — is drawn raw: no fold, the marks visible, the row's size kept
(a heading stays large so the page does not jump), still wrapped
(Decision 4). The rows around it are rendered. This is nvim's
`concealcursor=""` and obsidian's live preview, and it decides three
things at once: the caret is always on a one-for-one row, so today's
column math holds where it matters; `l` never crosses a hidden `**`;
`x` never deletes a byte the user could not see.

The cost is the jump: moving `j` onto a rendered line makes its marks
appear, and the byte column the caret keeps (`goal column`) lands
where it would in the source. Known from nvim, lived with.

*Beat:* the caret moving over rendered text, every motion and text
object reading the fold table to skip hidden bytes — the whole engine
learning about drawing.

*Amended 2026-09-27, from use:* in visual mode every line a selection
covers is raw, not only its head's. With the head's alone, a selection
grown by `j` turned each line it reached raw and the one it left
rendered again, so the text reflowed under the selection at every
step; now a line turns raw once, as the selection reaches it, and
stays so until visual mode ends. The selection is on the source it
takes.

*Amended 2026-09-30, to experiment with:* `markdown.reveal` says how
much source the caret shows. `line` is the rule above and the default.
`span` keeps the line rendered and shows the marks of the inline
element the caret is in or just after (the run of painted bytes around
it: an emphasis with its delimiters, a code span with its backticks, a
link from `[` to `)`), a heading's `#`s from anywhere on the heading,
and a list's marker, box or quote bar the caret is on — typora's and
obsidian's live preview. `none` shows no hidden mark — a block caret on a
folded byte stands on the next character drawn — but a mark drawn as
something else (a box, a bullet, a quote's bar) shows its source while
the caret is on it: `[ ]` is three bytes drawn as one glyph, and a
caret on any of them had nowhere to stand, so a box could hardly be
edited. Under `span`, what was shown around the caret last frame is
carried through the edits since and kept while a caret touches it
(`markdown::Shown`): the runs a frame reads are the last parse's
carried over the edit, and a byte typed at a run's edge is in
neither, so a code span typed into looked cut in two — its opening
backtick folded — until the parser answered. And under every mode, a
lone `-` the caret is on under a paragraph leaves the paragraph a
paragraph: CommonMark reads it as a setext underline (an empty list
item cannot interrupt a paragraph), but typed, it is the start of
`- item`. Typed on (`- [`), it is a list item and the paragraph a
paragraph again — which the structure layer did not repaint: an edit
was widened to the block it is in in the new tree, the list, and the
heading above was the old tree's. It is widened to the block it was
in before as well (`ts.rs`,
`a_setext_underline_typed_on_into_a_list_item_unpaints_its_heading`). Under either, a line
the caret has nowhere to stand on otherwise — a table's row, a line of
images, a rule, a line folded to nothing — is still its source
(`Rendered::caret_needs_source`). A read-only buffer is under `none`
whatever the setting says: the source is shown so that what is typed
is seen, and nothing is typed there — a help page, a page reached from
one by `gx` among them (every buffer opened from the run's help
directory is read-only), reads as a page. The frame and a click decide it in
one place (`markdown::Carets`), so a click maps through the fold that
was drawn. `markdown.navigation = "row"` binds `j` `k` and the arrows
to `move down row` / `move up row` under the `rows` fact, a local map
(local-maps.md), with an operator's `j` `k` kept line moves; `gj` `gk`
now work in a rendered pane whatever it says, since its rows are
recorded for them as a wrapped code pane's are.

### 4. Rendered rows wrap, and this is where soft wrap enters

A rendered row's text gets `wrap = break-spaces` (a word wrap whose
spaces take their cells; see the notes) at the pane's text width, and
its box is `Sizing::Fit`: the pane is a column of rows of the height
kui gives them. Scrolling stays by row — `top` is a line — and the
pane emits from `top` as many rows as the viewport holds at the body
height (more than fit once rows wrap; the clip hides the rest), so a
tall row costs nothing new. What changes is that the pane no longer
knows a row's height before the frame: the last visible row, which
`scrolloff` and `<C-d>` need, is read from last frame's rects (the
pane records each row's bottom the way `Layout.rects` records panes);
and the caret on a wrapped row is placed by `Ui::caret_rect(row, byte)`,
which answers from the last frame. So the frame that types draws the
caret where it was, and the pane asks for one more frame, which moves
it — one frame late on a wrapped row, never wrong on a still one.
`j` and `k` stay by line; `gj` `gk` by visual line are not this round.

*Beat:* no wrap — the plain pane's long line scrolled sideways, which
is the thing that makes prose unreadable.

*Amended 2026-10-10, asked: "markdown wrap. it should disable or
enable including pane local settings. when wrap is on, it should wrap
inside tables".* `markdown.wrap` (`true` by default), a setting a pane
may hold (pane-settings.md), and `:wrap` in a rendered pane flips the
pane's own, since `editor.wrap` means nothing there. **On**, a table
wraps too: it is held to the pane's width (`NodeSpec::table()` grown,
not fit), its fit columns compressed into it as kui compresses them,
the widest first, each cell's text wrapping `break-spaces` in its
column down to its longest word (`Min::AUTO`), the row as tall as its
tallest cell (`TableRow::wrap`: the cells and their rules `Fit`/grown,
not a fixed height). A row's number is then no longer in a column
beside the table — that column's rows had their heights before the
frame, and a wrapped row's is known after it — but a float on the row,
left of the table (`RowForm::gutter_at`, `kept: false`). The caret's
row, its source, wraps across the table's width. **Off**, a row is as
long as its line and the pane scrolls sideways as a code pane does:
the lines column `scroll_x`, the view's `left` its offset, followed to
the caret measured in the row's face and size, the wheel's held to
last frame's room (`Kawoosh::left_max`) — kui clamps the scroll to
the content and animates it back, and what the offset places would
otherwise part from the text through a fast swipe, as it did the
first day. The numbers stay at the pane's left edge: each a float on
its row at `left`, on the row's ground the line's height, with its
room kept in the flow (`kept: true`); a table's column of them a float
the same way. A table is as wide as its columns and the pane scrolls
over it as over a long line.

*Beat:* a table that scrolls on its own inside a pane that scrolls —
two sideways scrollers, one inside the other, and a table cut at the
pane's edge once the pane had scrolled. Its own scroll (the block's
`scroll_x`, `md_table_left`, its caret follow and its `table` scroll
tag) is gone with this amendment: on, nothing is wider than the pane;
off, the pane is what scrolls. And wrap for every language
in the same round: the door is the same, and a `wrap` setting can
follow through it, but a code buffer's wrap changes the long-line
windowing (`LONG_LINE_BYTES`), the caret measure and every column
assumption at once; the markdown buffer is one language, whose rows
already need their own drawing.

*2026-10-18:* typing in a task item with `markdown.reveal = span`
drew the bar off by the box's width for a frame per letter: the caret
was measured in the row's face, the box is `font.icons`' glyph. The bar
is measured in the faces the row draws (wrap.md Decision 7).

### 5. The mono face, at sizes

Headings are the mono face at a ratio, not a proportional face: a
proportional face is still a non-goal, and a mono heading in the same
face reads as the same document. A heading row's cell width is its
size's, so its columns are its own (`Drawn`'s `cell_w` becomes
per-row); its line height is the ratio times `font.line_height`.
Bold and italic come from the face's variants as kui finds them.

*Beat:* `font.prose`, a second `Face` for rendered rows — a second face
through every mono path for a difference nobody asked for.

*Amended 2026-10-08, with kui alpha.43 (F130: a span in a face and a
size of its own).* The beat's cost is gone: a rendered row is already
its own path (Decision 4's `RowForm`), kui places a caret, a hit and a
selection by the glyphs it drew whatever their face, and a span's own
family lets a code span keep the editor's face inside a prose row. So
`font.prose` names a face for the rendered prose alone — `sans`,
`serif`, or an installed family; empty, the default, keeps the editor's
face and nothing here changes. Under it a paragraph, a heading, a list,
a quote and a table-less line shape in the prose face at the body's
size and the heading ratios; a code span in them (`Mark::mono`), a code
block's rows, a table's rows (their columns are cells) and the caret's
line (its source, Decision 3) stay in the editor's face. The editor's
face is still the one `Face`: the prose family is a `FontFamily` the
row's base style and no mono path carries (`RowForm::family`). A family
that resolves to nothing is a toast, once, and the editor's face. The
`:fonts` pane and the lab show the editor's face alone; the prose face
is picked by name (`:set font.prose=`, completed with `sans`, `serif`
and the families).

### 6. An image line is an image row

A line that is only `![alt](path)` with a local path is drawn as kui's
`image` node: the bytes read by the io thread, `add_image` once per
path, at most the pane's width and by aspect, capped in size
(`markdown.image_max_mb`); the source line when the caret is on it. A
URL or a path that does not read shows the alt, dim. Nothing inline —
kui shapes a text as one paragraph and an image is not a glyph.

### 7. Tables align, links open

A table's rows are padded through the fold table so the pipes line up
— `Rendered` for a table's lines reads the whole table's node from the
tree, since the widths need every row. `gx` on a link (free in keys.md;
nvim's) opens it: a relative path through `kawoosh.open` (the openers,
so a `.md` beside opens here), a URL through the OS. Both after the
rest if the round runs long.

### Deliberately not

- **A preview pane**, live or otherwise.
- **Math, diagrams, HTML.** Drawn as their source.
- **A proportional face for the editor.** Decision 5: `font.prose` is
  the rendered prose's alone; code, tables and the caret's line stay in
  the editor's face.
- **Wrap for other buffers, in this round.** Decision 4.
- **`gj` `gk`.** With wrap, later, if missed.
- **Editing through the rendering** (typing `**` around a word and
  seeing bold as you type). You see it when the caret leaves the line.

*Two things a drag found (2026-10-08, from a video of one over the
README's list, a frame at a time).* A pointer hit's byte is in the text
the frame drew, so it maps to source through that row as drawn
(`wrap_rows`), not through a render around the carets as they are at
the event — the press had put one on the line, the render folded the
marker the frame showed, and the head landed two cells off. And a
caret on a rendered row is placed by kui's layout of the row's text
*last* frame; on the frame the text changes under the key (the marker
folding as the head leaves it), that layout is the old text's and the
caret stood at the byte's place in it. A row whose stamp moved since
last frame (`RowForm::stale`) places its carets by measure that frame,
right on the first visual line, and the pane's request for the frame
that measures the row anew places them by the new layout.

## Build order

One round, one commit, in this order:

1. **The doors, headless, on day one.** A wrapped `rich_text` row with
   `bold` and `italic` spans and a `Fit` height in a clipped column;
   `Ui::caret_rect` on it after a settled frame, and whether it answers
   on the frame the row was declared; an `image` in a row. Each in a
   test against kui's headless core before any of kawoosh's code moves.
2. **`markdown.rs`.** `Rendered` from the runs: the spans, the size,
   the fold table; `Drawn` on a table; headings, emphasis, strong,
   links, code spans, fences, lists, checkboxes, quotes, rules; the
   caret-line rule; `markdown.render`, `markdown.heading`, the toggle
   and its key.
3. **Wrap.** `wrap = word` and `Fit` on rendered rows, the rows' rects,
   `scrolloff` and the half-page moves from them, `caret_rect` with the
   follow-up frame.
4. **Images, tables, `gx`.**
5. keys.md (`<leader>cr`, `gx`), kui.md D13's paragraph pointed here,
   the roadmap's item struck.

Tests (`kawoosh/tests/markdown.rs`, a fixture with every construct):
the heading row's size and the body's; the `**` folded on a rendered
row and present on the caret's; a click on a rendered row landing on
the right byte through the table; `caret_rect` on a wrapped row after
the follow-up frame; the toggle; the image row's height; `:w`
writing the source unchanged. The picker's preview of the same file
unchanged.

## Risks

- **The marker captures.** `Token::from_capture` maps
  `punctuation.special` and `punctuation.delimiter` to `Punctuation`,
  the same token a code buffer's `;` has. Inside markdown that is what
  the fold reads (with the run's text saying which mark), but inside
  an injected fence the tokens are the fence language's and must not
  fold — the injection's range says which is which; if it is not
  enough, a `Marker` token for the two markdown captures is the small
  fix.
- **`caret_rect`'s lag under a held key.** A frame behind at the key
  repeat rate; the follow-up frame is at once, so the caret trails by
  a frame while a key is held and catches up when it is released.
  Watch it; if it reads as wrong, the caret's row can be measured the
  plain way while it does not wrap (most rows do not).
- **Fit rows and the frame's scroll.** Scrolling past a tall image row
  jumps by its height — by design (scroll by row), and what nvim does.
- **The grammar under a half-typed mark.** A lone `**` makes the rest
  of the paragraph strong until its pair is typed — on the caret's
  line it is raw, so the flicker is on the lines below, which is what
  every live preview does.

## Built

2026-09-23, one round, as decided but for these:

- **A structure layer beside the syntax's (Decision 2, and Risk
  one).** The runs alone cannot say which line is a fence's: tree-sitter-md
  paints `code_fence_content` `@none`, so a fence's lines are either
  unpainted or the injected language's, and a heading's `#` is
  `Punctuation` like any other. So a grammar may carry a second query,
  a *structure* query (`Grammar::with_structure`, captures
  `@block.NAME`, a `Block` each: a code block, a fence and its info, a
  table with its header and delimiter row, a quote's `>`, a bullet, an
  ordered marker, a task's box, a heading by level, a setext underline,
  a rule, verbatim HTML), painted by the ts thread from the same tree
  into the `structure` layer in the same answer — one parse, no second
  parser. The inline marks are still read off the syntax's runs, byte
  by byte.
- **Row heights from kui's layout, a frame behind (Decision 4).** Each
  rendered row is keyed and declares `on_layout`; its height is read
  back with `layout_of` the next frame (`Kawoosh::md_heights`), the
  pane follows the caret by those heights (`md_follow`, a row not seen
  yet at the body's), and a row that measured otherwise than the
  scroll assumed asks for a frame more. The first headless check found
  a real defect of the plan: an overflowing column compresses its
  children toward their floors, so a wrapped row was squeezed back to
  its first lines until it said `min_height = fit`.
- **The line number is in the row.** A gutter column of fixed rows
  cannot sit beside rows of their own heights; each rendered row
  carries its number in a `Role::None` cell, which kui's line bytes
  do not count.
- **No horizontal scroll; prose and code wrap by word.** A rendered
  pane's rows are the pane's width; prose and a code block's lines wrap
  by word with their spaces taking cells (`break-spaces`, kui F106; cut,
  a line would be lost off the edge), a word wider than the row by
  glyph, and a table not at all (its rows are clipped: the alignment is
  the point). Code wrapped by glyph until 2026-09-28, where a trailing
  space could hang past the pane.
- **The bar caret by `caret_rect`, as planned; no ghost.** The
  completion's ghost is a node beside the text, and a wrapped row's
  text is one paragraph; a rendered row draws none (`<C-x>` still lists
  the candidates).
- **Images on the io thread with the `image` crate**, already in the
  tree through kui's clipboard (PNG, JPEG, GIF), capped by
  `markdown.image_max_mb`, registered with kui on the next frame; a
  URL, a path that does not read, or one still being read shows its
  alt, dim.
- **Tables and `gx` made the round**, as did `markdown.heading`.

`kawoosh/src/markdown.rs`, the structure query in
`languages/src/markdown.rs`, `Drawn::folded` and `RowForm` in
`rows.rs`, `kawoosh/tests/markdown.rs` (the fixture
`tests/fixtures/rendered.md`), and the renderer's unit tests.

After a day's use (2026-09-23), five more:

- **The structure is repainted over whole lines.** A heading typed a
  `#` at a time kept its first byte an h1 while the line became an h2:
  the reparse's changed span was the typed byte, and the layer's runs
  outside it stood. The ts thread widens every structure span to the
  lines it touches.
- **A table scrolls on its own** (until 2026-10-10: Decision 4's
  amendment wraps it to the pane, or scrolls the pane over it). A table's rows are one block, keyed
  by its first line, that scrolls sideways — the wheel's `dx` over it,
  and the caret, which slides it to show itself — its line numbers in
  a column beside it that does not scroll; the rest of the pane does
  not move. Its rows are as wide as their text (`RowForm::fit`).
- **A line of images is a row of images**, side by side, each at most
  its share of the width. A `data:` URI's base64 is decoded in place.
- **A table is a kui table** (kui's ADR 0033, `NodeSpec::table()`): its
  rows are the table's rows and their cells its cells — a 1px rule, a
  cell, a rule, …, a rule — so the layout lines the columns up whatever
  is in them, a text or an image, and a rule is as tall as its row and
  meets the next row's. The delimiter row is a rule across each cell;
  the edges above the first row and below the last are rows of rules,
  1px, as wide as the columns. A row's drawn text is its cells' texts
  one after another — the pipes, the pads and an image's source folded
  away, a cell's inline marks as prose's — and kui reads a line's text
  from its text nodes in order, so a click through a cell lands on its
  byte. The caret's row is its source, a child of the table and not a
  row of it. Each block of a table holds a row of the whole table's
  widest cells, 0px tall (`rows::table_ghost`), so the columns keep
  their widths: without it `j` and `k` through a table moved every
  column whose widest cell was on the caret's row, and a scroll through
  it every column, as rows wider or narrower came into sight
  (2026-10-08). The widest cells are worked out once — each row of the
  table, up to 500, rendered folded — and kept while the text and its
  syntax and structure layers hold (`markdown::TableCache`; a layer
  counts its changes, `Buffer::layer_changes`): a keystroke beside a
  500-row table 0.5ms, not 6. An edit reads the table again, and the
  parse's answer after it again — about 3ms each for 500 rows. An edit
  whose reads come to more than `markdown::SLOW_TABLES` (4ms) is a slow
  one, and three slow edits of the last five offer once a buffer, in a
  toast, to draw markdown as its source (`markdown toggle`): one slow
  edit is a busy CPU as likely as a big table. On the machine it was
  measured on, a 500-row table offers and a 300-row one does not. A cell is inline like a
  paragraph: the grammar injects `markdown_inline` into
  `pipe_table_cell` too, which tree-sitter-md's own query does not, and
  a cell's `**bold**` had kept its stars. An image is a cell, at most its column's share of the pane,
  so a README's light and dark screenshots sit under their headers.
  This replaced cells padded to monospace widths between box-drawing
  characters: `│` is a glyph shorter than its line, so the sides never
  met, and a column as wide as the source's `![…](…)` had nothing to do
  with the image drawn under it.
- **A row of empty cells does not swallow the document.** tree-sitter-md
  lost its place on a table's row with an empty cell — a lone `|` took
  the blank line and the heading after it into the table, `|||` made
  the rest of the document one ERROR, every heading and fence in it
  gone — which is every row on its way to being typed. Fixed in the
  grammar, in our fork (commit af36b1d). An empty cell is a
  zero-width `pipe_table_cell` just before its closing `|`, a lone `|`
  is a row with no cells, a delimiter cell needs a `-`, and a row of
  blank cells no longer starts a second table. Until then the grammar
  carried stand-ins (`Grammar::stand_ins`), rows the parser read as
  `|   |` of their own length, and a document with one was parsed whole
  on every edit; they are gone, and such a document parses
  incrementally like any other.
- **Code spans are CommonMark's** (2026-10-16). From the todo, about
  its own line ``- [ ] movements like 'y2t`' - yank up to second '`'``:
  "is broken? my neovim's markdown plugin draws the same, but can we
  better?" That line is right as drawn: a backtick run opens a span
  closed by the next run of its length, so its two single backticks are
  one span, `` ' - yank up to second ' `` between them, as GitHub and
  nvim draw it. No drawing of that source is both CommonMark and what
  was meant, and kawoosh does not guess against the spec; a literal
  backtick is written escaped, `` \` ``, outside a span. What the line
  led to was a grammar defect on text near it: tree-sitter-md's scanner
  closed a span on the tail of a longer run inside it — ``` ` foo `` bar ` ```
  was a span ending at its inner double backtick, and a stray one after, and in
  ```` `use ``` for fences` ```` the span ended at the third backtick and
  the rest of the line paired the wrong ones — and it took an HTML tag
  inside a span, whose attribute's backtick then closed it (spec 0.31.2
  examples 330, 331, 340, 343). Fixed in the grammar, not in our runs:
  the runs are the grammar's (Decision 2), and where a span ends decides
  what everything after it on the line is, which no correction of the
  runs can redo. kawoosh takes tree-sitter-md from our fork,
  github.com/qxuken/tree-sitter-markdown (branch `kawoosh`, a rev
  pinned in `[patch.crates-io]`), its inline grammar's code span taking
  a run of another length as one `_unclosed_span` token and no
  `_html_tag`, with corpus tests that pin the delimiters' ranges
  (`code_spans.txt`, `:cst`). Every code-span example of the spec passes
  (`markdown_code_spans_pair_as_commonmark_says`).
- **What the fork still fixes** (2026-12-28). Upstream's maintained
  branch is `split_parser`. Its [v0.5.4 release](https://github.com/tree-sitter-grammars/tree-sitter-markdown/releases/tag/v0.5.4)
  includes the comment block, closing fence, fence info string and Rust
  binding fixes. It also dropped the MSVC pragma. The fork removes the
  unused emphasis mask so the scanner no longer redefines `UNUSED`.
  To check whether we can drop the fork, run its corpus against both
  parsers with `ALL_EXTENSIONS=1 node scripts/build.js` and
  `node scripts/test.js`, using separate `TREE_SITTER_LIBDIR` directories.
  Of 689 cases, v0.5.4 still fails ten for pipe tables, six for code and
  math spans and one for emphasis ending in a digit (`_foobar1_`, #238).
  The fork passes all of them.
- **A key takes only a ghost it can see.** A rendered row that wraps
  draws no completion ghost (Decision 4's "no ghost"), but `<Tab>` and
  `<CR>` still took the completion: `Setex` then Enter put `Setext` in
  the paragraph and no newline. `emit_line` answers whether it drew the
  ghost, the pane keeps it (`Kawoosh::ghost_shown`), and the keys accept
  only then — in a paragraph `<CR>` is a newline; on a table's source
  row, where the ghost is drawn, it completes as before. A code block's
  rows wrap too and draw none either, so a fence in the rendered
  buffer does not complete in place (`<C-x>` lists the candidates).
- **Prose wraps at the width of this frame.** A wrapped row's text was a
  box fixed at the pane's width as last frame's layout recorded it, and
  a pane drawn for the first time — a restored tab shown, a split made —
  had none: it wrapped at 40px for a frame, a word or a syllable a
  line. The text now grows to its row and kui wraps it there, in the
  frame it is drawn; an image's share of the width, which still needs a
  number, takes the window's when the pane has no rect yet.
- **Every space of a wrapped row has a cell** (2026-09-28, kui F106). A
  space typed after a full row's last word put the caret past the pane,
  the next back on the full stop, the next on the following row, and
  normal mode's block on those spaces drew past the pane or not at all:
  kui's `word` wrap hung one trailing space over the edge and dropped
  the ones a break fell at. Prose wraps `break-spaces` now — a space
  that does not fit starts the next row, as a letter would — so the
  caret has a place on every byte, inside the pane
  (`every_space_of_a_wrapped_row_has_a_cell_in_the_pane`). A code
  block's rows wrap `break-spaces` too, since the same day: by glyph,
  one trailing space hung there as well.
- **The cell past a wrapped row's end has a place too** (2026-10-01).
  The block caret on the newline (`$` then `l`, `j` onto a shorter line)
  and a selection over it are one cell after the text, a float at where
  the last visual line ends; where that line was full to the pane's
  edge the cell hung past it, on the divider ("markdown again allows
  cursor past the boundaries"). A wrapped row with such a cell now ends
  in a space of its own, which `break-spaces` wraps like a letter: the
  row grows a line and the cell stands at the next one's start, always
  inside the pane (`the_cell_past_a_rows_end_stays_in_the_pane`, every
  length of a row). The row's text then ends in that space where a cell
  is drawn. The caret *may* stand on the newline in normal mode — `j`
  onto a short line puts it there on purpose, so text typed lands
  after the line (vim's `$` and `l` stop on the last character; this
  engine's `l` and `j` do not) — it is the drawing that cannot leave
  the pane. The newline is the character under such a caret: `x`
  deletes it, joining the next line on, and a visual selection over it
  takes it (2026-10-02, keys.md).
- **`gx` on an anchor goes to its heading**: `#seed-data`, or
  `file.md#top` after opening the file, by GitHub's slug (lower-cased,
  punctuation dropped, spaces as `-`, a repeat numbered); it had opened
  the directory.
- **Heights are their buffer's** (2026-09-30). A file opened into a
  pane that had drawn another — `:e`, the picker — filled in a few
  rows a frame, which under load read as the document rendering line
  by line: the pane scrolls by the heights it measured, by line, and
  kept the other file's, so a pane that had shown long paragraphs
  drew a short-lined file's first five rows and grew. The heights now
  carry the buffer, version and width they were measured at
  (`markdown::Heights`): another buffer or width forgets them, an edit
  keeps the lines above it and carries those below by the lines it put
  in or took out. A row's layout is read a frame late by its key
  (`md{ln}`), which after a switch or an edit above was another line's,
  so each row is stamped with what it drew and a measurement is taken
  only when the stamp is last frame's (`a_file_opened_into_a_pane_fills_it_at_once`).
- **The caret's row stays where it is on screen** (2026-09-30). A row
  above the caret's that grew — a paragraph turned a heading for a
  frame while the parser caught up, an image read, a line turned its
  source — pushed the caret down, off the pane's bottom when it was
  near it, for the frame kui took to measure it: the pane placed its
  rows from its top by last frame's heights. Now, while the caret stays
  on its line and the pane follows it, the pane is drawn around the
  caret's row where it was last frame (`markdown::Anchor`, its rect
  read back with `layout_of`): the rows above are a float in a box as
  tall as the row's place, attached by its bottom edge and cut at the
  pane's top (`FloatConfig::parent().inside(Start, End).clipped()`),
  so what grows above pushes up and out of sight, in the frame it
  grows; half a pane of rows more is laid out above, which a row that
  shrinks brings in. Not on a caret moved to another line (`j`, `<CR>`,
  which scroll by `top` as before), nor when the wheel took the view.
  A click's row ordinal counts from the first line drawn
  (`Kawoosh::drawn_top`), not `top`. The box is not `role=none`: kui
  does not reach a text under one from above (AR30), and a click
  through it found no row. Accepted: the jump itself, and the one-frame
  lag of the parser behind it (`a_row_above_the_caret_grows_upward`,
  `a_click_above_the_caret_lands_on_its_line`).
- **`- [-]`, an item set aside** (2026-10-16, from the todo, whose
  dropped items are `- [-] code folds…`). Not GFM's: tree-sitter-md's
  block grammar knows `[ ]` and `[xX]` alone and reads `[-]` as the
  paragraph's text, which the inline grammar makes a shortcut link.
  *Taken:* the structure query says it — a list item whose first
  paragraph's `inline` opens with `[-]` and a space or the line's end
  is `@block.task.dropped` (`Block::TaskDropped`, a `#match?` on the
  node's text) — and the row draws the `[-]` right after the item's
  marker as `nf-md-checkbox_blank_off_outline` (`U+F12ED`, a box struck
  through, `markdown::TASK_DROPPED`). *Beat:* patching the vendored
  grammar for a `task_list_marker_dropped` — a regenerated parser for
  a mark CommonMark and GitHub do not have, kept on every grammar
  update, where one query line says it with the grammar left standard;
  and a scan of each line for `[-]` after a bullet in the renderer,
  which would not know the item's other lines. Not `nf-md-minus_box_outline`,
  the source's own dash in a box: a checkbox draws that for "partly
  done", which a set-aside item is not.
  *The text:* the whole item's text dim, every line of it, the box too
  — the margin's colour, as a bullet's and a quote's bar — and not
  struck through: a set-aside item usually says why ("navigation
  covers it"), and a line through the reason reads worse than a dim
  one. A done item's text is unchanged (its box is the accent); a
  dropped one's is the one that recedes. A link or code span in it
  keeps its own mark over the dim.
  *Where it is a box:* `[-]` opening a `-` `*` `+` or numbered item's
  first paragraph, nested items too, each its own. Not `[-]` later in
  an item, not a continuation line opening with it (dim, as the
  item's, its brackets as text), not `[-]x`, not in a paragraph — there
  it is what the inline grammar says, a shortcut link's brackets
  folded. The caret's line is its source as any line's; under `none`
  the box shows its source with the caret on it, as `[ ]`'s.
  *No toggle:* there is no key or command that ticks a box — `rx` on
  the space does — so none cycles `[ ]` → `[x]` → `[-]`; `r-` sets an
  item aside, `r ` opens it again.
