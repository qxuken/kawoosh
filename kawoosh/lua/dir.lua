-- The file manager, oil-shaped (mvp.md Decision 5b): a directory is a
-- buffer holding its listing as editable text. Rename a file by editing
-- its line, create one by adding a line (a trailing `/` makes a
-- directory), delete one by deleting its line; `:w` reads what the
-- lines have become, shows the changes in a confirm, and applies them
-- on `Apply`. Every modal editing feature — multicursors above all —
-- is a bulk file operation, which is the point.
--
-- Bundled: the extension API's acceptance test. `-` opens the directory
-- of the current file (or the cwd) with the caret on that file, and a
-- directory opened as a file (`:e DIR`, `kawoosh DIR`) is listed
-- (`kawoosh.on_open`); in a
-- listing, `-` goes up with the caret on the directory it left (above
-- a root on Windows, to the drives), `<CR>` opens the entry under the
-- caret, `<C-c>` goes back to the buffer the listing was opened from,
-- `<C-l>` reads the directory again (a listing with edits is
-- asked first), `<C-p>` opens a preview of the entry beside the
-- listing, and `ms` `mm` `ma` `me` (`mS` `mM` `mA` `mE` for the reverse)
-- list it again by size, mtime, name or type, yazi's keys under `m` —
-- the directory's order from then on, and the one a directory with
-- none of its own takes, past a restart (docs/design/dir.md D2);
-- `g.` shows or hides the dot files (`dir.hidden`); `gS` sizes the
-- directories, everything under each counted (`dir.sizes`; a listing
-- sorted by size does either way); `gz` opens the
-- directory jumps (zoxide's, `dirs.lua`), a pick listed in the same
-- listing; version control's
-- word on each entry colours its name (`dir.vcs_enabled`; the backends
-- are `kawoosh.vcs`'s, docs/design/vcs.md). A listing's
-- directory is on a watch: made, removed or renamed by anything, it is
-- read again where it is unless it has edits of its own. The preview
-- draws a picture as one (`kawoosh.image`). A
-- listing's edits are kept — leaving it and coming back finds them —
-- until `:w` applies them or `<C-l>` drops them. `:dir PATH` lists a
-- directory, or a file's directory with the caret on the file — `:dir
-- %` the current file's. A listing's buffer is reused as it moves to
-- the next directory, so browsing leaves no trail in `:ls`; one shown
-- in two panes is not renamed under the other, and `:dir!` asks for a
-- new buffer outright, so any number of listings can be open at once —
-- in panes, or in the background for `:b` — each with its own entries.
-- `:w` in any of them plans every listing's changes as one confirm.
-- `:dir chmod MODE` and `:dir chown OWNER` set the mode or the owner of
-- the entries under the carets or a visual selection, at once, `!`
-- under a directory too (docs/design/dir.md Decision 1).
--
-- Identity, not names. Every line a listing opens with is tracked
-- through the edit journal (by id), so an entry is its line however the
-- line is edited; a line typed in is tracked as it appears; and a line
-- cut or yanked in one listing and pasted in another is that entry too
-- — the register says which tracked line its text was
-- (`kawoosh.buf.register`), and the pasted line is given the entry's
-- identity — the listing it was yanked in gone on to another directory
-- meanwhile too, or closed: each tracked line carries its entry as its
-- payload (`{ dir, name, meta }`, NUL between), which the register keeps
-- through its buffer being filled anew. The plan is one rule over where each
-- entry's lines are: an entry still on a line of its own listing stays
-- (renamed when the line reads otherwise), and every other line of it
-- is a copy of it; an entry whose own line is gone is moved to the
-- first other line of it, and copied to the rest; one with no line
-- left anywhere is deleted. A
-- line no entry is behind is a new file — a name typed by hand pairs
-- with nothing. Two files of one name swapped between two listings are
-- two moves; a name on two lines of one listing, or two entries on one
-- line (`J`, which is refused in a listing), is a question the write
-- will not guess at.
--
-- The plan reads only what differs from the lines as tracked
-- (`kawoosh.buf.changes`: the lines that read otherwise, the lines
-- gone, the lines nothing is behind, the lines two are on) and the
-- lines pasted or typed in since, so a keystroke in a listing of forty
-- thousand entries costs what the keystroke changed.
--
-- What each entry is — a file's size, the mtime — is drawn past its
-- line (`kawoosh.buf.annotate`, a note on the tracked line, which goes
-- where the line goes), never in the buffer's text, so the listing
-- stays a list of names to edit. The notes are a column (`align`): they
-- start past the widest name as it is drawn, which no count of
-- characters is — a name in Cyrillic or Chinese is drawn in another
-- font than the mono one, at its own widths — or, where that leaves the
-- notes no room in the pane, where the widest note still fits, a longer
-- name wrapping before it (`rows::note_column_at`). A directory says
-- its size too where they are asked for (`gS`, or a sort by size): a
-- sizing walk of the listed directory (`kawoosh.du`, the disk-usage
-- pane's) on the io thread, each directory's total filled in as its subtree is done,
-- `…` until then, and a listing sorted by size listed again in its
-- order once the walk is done; as it is edited (`on_change`) the
-- lines say what the write would make of them: a renamed entry what it
-- was, a line no entry became `← new`, or `← copy from ../b/` and `←
-- move from ../b/` where it came from. A file renamed or moved while a
-- buffer has it open is that buffer's path from then on
-- (`kawoosh.buf.retarget`).
--
-- Paths go through `kawoosh.fs` — `expand`, `parent`, `basename`,
-- `join` — never through a pattern on `/`, so the plugin is the same
-- on every platform; a move to another disk is the engine's to make.
--
-- Messages go two ways: the answer to a command the user just gave
-- (`not a directory`) is `kawoosh.echo`, the command line's; what a
-- bulk operation did is `kawoosh.notify` under the source `dir` — a
-- corner line for the count, an error toast when some failed, every
-- failure in `:messages`.

kawoosh.setting("dir.hidden", { type = "boolean", doc = "whether listings show dot files (`g.`)" })
kawoosh.setting("dir.sizes", { type = "boolean", doc = "whether listings size their directories, everything under each counted (`gS`); one sorted by size does either way" })
kawoosh.setting("dir.vcs_enabled", { type = "boolean", doc = "whether listings are painted by version control" })

local fs = kawoosh.fs
---How a directory is listed: by `name`, `size`, `mtime` or `type` (the extension, then the name), directories first either way.
---@class kawoosh.dir.Sort
---@field key "name"|"size"|"mtime"|"type"
---@field reverse boolean

---The entry behind a tracked line of a listing: one on disk (`dir`, `name`, `meta`), the `../` line (`up`), or a line typed in (`new`).
---@class kawoosh.dir.Entry
---@field dir? string the directory it is in
---@field name? string its name as listed, a directory's with its `/`
---@field meta? string what the line's note says of it: size, mtime
---@field up? true the `../` line
---@field new? true a line no entry is behind: a file to create

---What a listing buffer holds (`kawoosh.dir.state`, by the buffer's name).
---@class kawoosh.dir.Listing
---@field dir string the directory listed
---@field ids table<integer, kawoosh.dir.Entry> each tracked line's entry, by id
---@field byname? table<string, integer> the listing's own entries' ids, by line text
---@field odd? table<integer, boolean> the ids tracked since the fill: lines pasted or typed in
---@field noted? table<integer, boolean> the ids whose note says more than what the entry is
---@field waits? table<integer, { path: string, modified?: integer }> the directories the sizing walk has yet to size, by id

---The file manager (`kawoosh.dir`), for a config to reach.
---@class kawoosh.dir
---@field state table<string, kawoosh.dir.Listing> each listing buffer's, by its name (`dir: PATH`)
---@field followed? integer the listing buffer the preview follows
---@field sorts table<string, kawoosh.dir.Sort|false> each directory's order as read from the store, `false` for none
---@field last_sort? kawoosh.dir.Sort|false the order chosen last anywhere; `false` for none
---@field walks table<string, { walk: integer, done: boolean }> each directory's sizing walk (`kawoosh.du.walk`'s number) while a listing of it sizes
---@field images table<string, boolean> the extensions the preview draws as a picture, lower case
---@field nav? integer the newest `dir.open` asked: an older one's read lands nowhere

-- `state[name]` is what the listing buffer `name` holds: its directory
-- and `ids` — for each tracked line of the buffer, by id, the entry
-- behind it: `{ dir, name, meta }`, the listing's own entries and every
-- line pasted in since (an entry of wherever it came from), `NEW` for a
-- line typed in; the `../` line is `{ up = true }`. See `state_of`.
-- `walks[d]` is the sizing walk of directory `d`, while a listing of
-- it sizes its directories: `{ walk =, done = }`.
local dir = { state = {}, followed = nil, sorts = {}, walks = {} }
-- The module, for a config to reach (`kawoosh.dir`).
kawoosh.dir = dir

-- The entry behind a line no entry is: a file to create.
local NEW = { new = true }

local PREFIX = "dir: "
local PREVIEW = "dir preview"
-- The listing above every root on Windows: the drives.
local DRIVES = "<drives>"
local ARROW = "\u{2190} "

-- A size for people: `512 B`, `1.5 KB`, `12 MB`.
local function human(n)
  if n < 1024 then return n .. " B" end
  local units = { "KB", "MB", "GB", "TB" }
  local v, i = n / 1024, 1
  while v >= 1024 and i < #units do v, i = v / 1024, i + 1 end
  return string.format(v < 10 and "%.1f %s" or "%.0f %s", v, units[i])
end

local function when(secs)
  return secs and os.date("%Y-%m-%d %H:%M", secs) or ""
end

-- The order a directory is listed in, by key — `name`, `size`,
-- `mtime`, `type` (the extension, then the name) — reversed or not,
-- directories first either way (docs/design/dir.md Decision 2): the
-- order chosen for the directory, else the order chosen last anywhere,
-- else by name. Both are kept past a restart in the plugin's store
-- (`kawoosh.store("dir")`: `sort:<dir>` and `sort`, spelled `size` or
-- `size!` for the reverse), and read from it once a session —
-- `dir.sorts[d]` the directory's, `false` for none; `dir.last_sort`
-- the last chosen — so a listing asks the disk nothing to sort.
local SORT_KEYS = { name = true, size = true, mtime = true, type = true }
local BY_NAME = { key = "name", reverse = false }
local kept = kawoosh.store("dir")

local function sort_read(key)
  local ok, s = pcall(kept.get, key)
  if not ok or type(s) ~= "string" then return false end
  local k, bang = s:match("^(%a+)(!?)$")
  if not k or not SORT_KEYS[k] then return false end
  return { key = k, reverse = bang == "!" }
end

local function sort_of(d)
  local s = dir.sorts[d]
  if s == nil then
    s = sort_read("sort:" .. d)
    dir.sorts[d] = s
  end
  if s then return s end
  if dir.last_sort == nil then dir.last_sort = sort_read("sort") end
  return dir.last_sort or BY_NAME
end

-- `sort` chosen for `d`: the directory's from now on, and the one a
-- directory with none of its own is listed in.
local function sort_chosen(d, sort)
  dir.sorts[d], dir.last_sort = sort, sort
  local spelled = sort.key .. (sort.reverse and "!" or "")
  pcall(kept.set, "sort:" .. d, spelled)
  pcall(kept.set, "sort", spelled)
end

local function ext_of(name)
  return name:match("^.+%.([^.]+)$") or ""
end

-- Each entry's key is taken once, not per comparison: forty thousand
-- names sort in a blink rather than a beat.
local function sorted(entries, sort)
  local key, rev = sort.key, sort.reverse
  for _, e in ipairs(entries) do
    if key == "size" then e.k = e.size or -1
    elseif key == "mtime" then e.k = e.modified or 0
    elseif key == "type" then e.k = ext_of(e.name):lower()
    else e.k = e.name:lower() end
  end
  table.sort(entries, function(a, b)
    if a.is_dir ~= b.is_dir then return a.is_dir end
    local x, y = a.k, b.k
    if x == y then x, y = a.name, b.name end
    if rev then return x > y end
    return x < y
  end)
  return entries
end

-- What an entry is, past its name: its size, right-aligned in a column
-- of its own, then the mtime.
local function meta_of(size, modified)
  local pad = math.max(9 - (utf8.len(size) or #size), 0)
  return string.rep(" ", pad) .. size .. "  " .. when(modified)
end

-- Whether a listing of `d` sizes its directories: asked for
-- (`dir.sizes`, `gS`), or sorted by size, where a directory's place is
-- its size.
local function sizing(d)
  return kawoosh.opt("dir.sizes") == true or sort_of(d).key == "size"
end

-- `d`'s sizing walk let go.
local function forget(d)
  local w = dir.walks[d]
  if w then kawoosh.du.forget(w.walk) end
  dir.walks[d] = nil
end

-- `d`'s sizing walk, started when there is none: one for however many
-- listings of it, kept while one is open — the listing read again by
-- its watch has its sizes at once — and walked again by `<C-l>` and
-- after a write.
local function walk_of(d)
  local w = dir.walks[d]
  if not w then
    w = { done = false }
    dir.walks[d] = w
    w.walk = kawoosh.du.walk(d, function(done) dir.sized(d, done) end)
  end
  return w
end

-- The listing's lines and, by line, what each entry is (`meta_of`);
-- and, by line, the directories whose size the walk has yet to say
-- (`waits`: the path and the mtime, for the note when it does).
local function shape(d, entries)
  -- Dot files left out while `dir.hidden` is false (`g.` flips it); a
  -- delete's entry put aside (`.~gone3~`) always, since it is gone the
  -- moment the write is applied and is only still being removed.
  local dots = kawoosh.opt("dir.hidden") ~= false
  local shown = {}
  for _, e in ipairs(entries) do
    if (dots or e.name:sub(1, 1) ~= ".") and not e.name:match("%.~gone%d+~$") then
      shown[#shown + 1] = e
    end
  end
  entries = shown
  -- A directory's size is its subtree's, as far as the walk has come;
  -- a link to one is not walked into, and says none.
  local w = sizing(d) and walk_of(d) or nil
  if w then
    for _, e in ipairs(entries) do
      if e.is_dir then
        e.size = not e.is_symlink and kawoosh.du.size(w.walk, fs.join(d, e.name)) or nil
        e.waits = not e.size and not e.is_symlink and not w.done
      end
    end
  end
  entries = sorted(entries, sort_of(d))
  local lines, meta, waits = { "../" }, {}, {}
  for i, e in ipairs(entries) do
    lines[i + 1] = e.is_dir and (e.name .. "/") or e.name
    local size
    if not e.is_dir then size = human(e.size)
    elseif not w then size = ""
    else size = e.size and human(e.size) or (e.waits and "…" or "") end
    meta[i + 1] = meta_of(size, e.modified)
    if e.waits then waits[i + 1] = { path = fs.join(d, e.name), modified = e.modified } end
  end
  return lines, meta, waits
end

-- Reads `d` on the io thread and hands `done(lines, meta, waits)` its
-- listing when it is read — or `done(nil, why)` — so nothing waits on
-- the disk: a slow share, forty thousand entries.
local function listing(d, done)
  fs.list(d, function(entries, err)
    if not entries then return done(nil, err) end
    done(shape(d, entries))
  end)
end

-- The state of a listing of `d` just filled with `lines`: its lines'
-- entries by id, which is their line — `open_scratch` tracks a buffer's
-- lines from 1 whenever it fills it — and by name (`byname`); `odd`,
-- the ids tracked since (lines pasted or typed in), which the plan
-- looks at whatever they read; `noted`, the ids whose note says more
-- than what the entry is; and `waits`, the ids of the directories the
-- sizing walk has yet to size (`shape`).
local function state_of(d, lines, meta, waits)
  local ids, byname = { { up = true } }, {}
  for i = 2, #lines do
    ids[i] = { dir = d, name = lines[i], meta = meta[i] or "" }
    byname[lines[i]] = i
  end
  return { dir = d, ids = ids, byname = byname, odd = {}, noted = {}, waits = waits or {} }
end

-- A listing's notes are a column: each from past the widest name.
local COLUMN = { align = true }

-- The directory the current buffer lists; nil elsewhere, and nil where
-- there is no buffer (the command line of a terminal pane).
local function listed()
  local ok, name = pcall(kawoosh.buf.name)
  return ok and name:match("^dir: (.*)$") or nil
end

-- The directory a buffer lists, by handle; nil for any other.
local function lists(h)
  local ok, name = pcall(kawoosh.buf.name, h)
  return ok and name:match("^dir: (.*)$") or nil
end

-- The listing the preview follows: the one the keyboard is in, else
-- the one it was in last, else any listing on show.
local function followed_listing()
  local h = kawoosh.buf.current()
  if h and lists(h) then dir.followed = h end
  if dir.followed and lists(dir.followed) then return dir.followed, lists(dir.followed) end
  for _, b in ipairs(kawoosh.buf.list()) do
    if lists(b) then return b, lists(b) end
  end
end

-- The entry's name on the line under the caret (its `/` off), nil on
-- `../` or an empty line.
local function under_caret(h)
  local c = kawoosh.buf.cursor(h)
  local line = kawoosh.buf.line(c.line, h) or ""
  local name = line:gsub("/$", "")
  if name == "" or name == ".." then return nil end
  return name
end

-- The line of `entry` in `lines` — a name, or a directory's name with
-- or without its `/`.
local function line_of(lines, entry)
  if not entry then return nil end
  for i, l in ipairs(lines) do
    if l == entry or l == entry .. "/" then return i end
  end
  return nil
end

-- The listing buffer of `d`, if one is open.
local function buffer_of(d)
  for _, h in ipairs(kawoosh.buf.list()) do
    if lists(h) == d then return h end
  end
end

-- The offset of line `ln` (from 1) in `lines`.
local function offset_of(lines, ln)
  local off = 0
  for i = 1, (ln or 1) - 1 do off = off + #lines[i] + 1 end
  return off
end

-- An entry as a tracked line's payload, and back: what the register
-- carries of a line yanked in a listing (`kawoosh.buf.register()`'s
-- `payloads`), the listing gone on to another directory or closed
-- since. The `../` line and a new one have none.
local function payload_of(who)
  if not who or who.up or who.new then return nil end
  return who.dir .. "\0" .. who.name .. "\0" .. (who.meta or "")
end
local function who_of(payload)
  if type(payload) ~= "string" then return nil end
  local d, name, meta = payload:match("^(.-)%z(.-)%z(.*)$")
  return d and { dir = d, name = name, meta = meta } or nil
end

-- A listing's payloads as `open_scratch` takes them, by line.
local function payloads_of(st)
  local out = {}
  for i, who in pairs(st.ids) do out[i] = payload_of(who) end
  return out
end

-- The entries the register `reg` holds: for each of its lines a
-- tracked line of a listing stands behind, `{ text, who }` — read
-- through the listing it was taken from while that is the same fill
-- (an entry the plan gave a line since is the line's), else from the
-- line's payload; nil when none is an entry.
local function entries_of(reg)
  if not reg.linewise then return nil end
  local src = reg.buffer and lists(reg.buffer)
  local sst = src and dir.state[PREFIX .. src]
  local held, k = {}, 0
  for t in (reg.text .. "\n"):gmatch("(.-)\n") do
    k = k + 1
    local id = reg.entries[k]
    local who = (id and sst and sst.ids[id]) or who_of(reg.payloads and reg.payloads[k])
    if who and not who.up and not who.new then held[#held + 1] = { text = t, who = who } end
  end
  return #held > 0 and held or nil
end

-- The drives, on Windows, as a listing above the roots: `C:\`, `D:\`,
-- each entered with `<CR>`; not for writing.
local function open_drives(fresh)
  local drives = fs.drives()
  local name = PREFIX .. DRIVES
  dir.state[name] = { dir = DRIVES, ids = {} }
  kawoosh.buf.open_scratch {
    name = name, text = table.concat(drives, "\n"), language = "dir",
    read_only = true, reuse = reuse,
  }
end

-- Opens `path` as a listing, the caret on `from` (an entry's name) when
-- given; a file's path lists its directory with the caret on the file.
-- A listing of it with edits is shown as it is — the edits are kept
-- until `:w` applies them or `<C-l>` drops them — else, or with
-- `reread`, it is read again. The listing the keyboard is in is reused
-- — renamed and refilled — unless it has edits or `fresh` asks for a
-- buffer of its own.
---@param path string a directory, or a file to list the directory of; `<drives>` the drives on Windows
---@param from? string the entry's name to put the caret on
---@param fresh? boolean a buffer of its own, not the listing reused
---@param reread? boolean read again, its edits dropped
---@param private? boolean omit the directory path from opening errors
---@return nil
function dir.open(path, from, fresh, reread, private)
  if path == DRIVES then return open_drives(fresh) end
  path = fs.expand(path)
  if fs.is_file(path) then
    from = fs.basename(path)
    path = fs.parent(path) or path
  end
  if not fs.is_dir(path) then
    kawoosh.echo(private and "private link unavailable" or ("not a directory: " .. path))
    return
  end
  local name = PREFIX .. path
  local open = buffer_of(path)
  if open and not reread and kawoosh.buf.modified(open) and dir.state[name] then
    kawoosh.buf.show(open)
    local lines = kawoosh.buf.lines(open)
    local ln = line_of(lines, from)
    if ln then kawoosh.buf.set_cursor(offset_of(lines, ln), open) end
    return
  end
  local reuse = (listed() and not fresh and not kawoosh.buf.modified()) and kawoosh.buf.current() or nil
  -- The last ask in this pane lands, even if another tab is focused
  -- when its listing arrives. Different panes can read independently.
  local pane = kawoosh.pane()
  -- A command issued from a launcher or terminal has a resident editor
  -- view as its command context. That buffer is not what this pane shows.
  local origin_buffer
  for _, p in ipairs(kawoosh.panes()) do
    if p.pane == pane then origin_buffer = p.buffer; break end
  end
  local reuse = (origin_buffer and listed() and not fresh and not kawoosh.buf.modified()) and origin_buffer or nil
  local origin_workspace = kawoosh.workspace()
  dir.nav = type(dir.nav) == "table" and dir.nav or {}
  local nav = (dir.nav[pane] or 0) + 1
  dir.nav[pane] = nav
  listing(path, function(lines, meta, waits)
    if dir.nav[pane] ~= nav then return end
    if not lines then return kawoosh.echo(private and "private link unavailable" or tostring(meta)) end
    -- The listing to reuse is still one, and not edited meanwhile.
    if reuse and (not lists(reuse) or kawoosh.buf.modified(reuse)) then reuse = nil end
    -- The buffer filled: the listing's own, if it is open, else the
    -- one reused.
    dir.state[name] = state_of(path, lines, meta, waits)
    kawoosh.buf.open_scratch {
      name = name,
      text = table.concat(lines, "\n"),
      language = "dir",
      on_write = dir.write,
      on_change = dir.changed,
      reuse = reuse,
      pane = origin_buffer and pane or nil,
      focus = origin_buffer == nil,
      if_buffer = origin_buffer,
      line = line_of(lines, from),
      payloads = payloads_of(dir.state[name]),
    }
    kawoosh.buf.annotate(meta, name, COLUMN)
    -- A directory attended, for the jumps (`dirs.lua`); a listing read
    -- again is not a visit.
    if not reread and kawoosh.dirs then kawoosh.dirs.visit(path, origin_workspace) end
    -- Not in the snapshot until the next frame: named to the watch.
    if dir.watch_sync then dir.watch_sync(path) end
    if dir.decorate then dir.decorate(name, path) end
  end)
end

-- Lists `d` again in its buffer `h` where it is — another pane, the
-- background — without touching the focused pane, the caret kept on
-- its entry.
---@param d string the directory
---@param h integer the listing buffer
---@return nil
local function relist(d, h)
  listing(d, function(lines, meta, waits)
    if not lines or lists(h) ~= d then return end
    local name = PREFIX .. d
    dir.state[name] = state_of(d, lines, meta, waits)
    kawoosh.buf.open_scratch {
      name = name, text = table.concat(lines, "\n"), language = "dir",
      on_write = dir.write, on_change = dir.changed, show = false,
      line = line_of(lines, under_caret(h)),
      payloads = payloads_of(dir.state[name]),
    }
    kawoosh.buf.annotate(meta, name, COLUMN)
    if dir.watch_sync then dir.watch_sync() end
    if dir.decorate then dir.decorate(name, d) end
  end)
end

dir.relist = relist

local function at(base, entry) return fs.join(base, (entry:gsub("/$", ""))) end

-- ----------------------------------------------------------- the plan

-- The entries the `"` register holds, when one yank or delete in a
-- listing filled it — read through that listing, or, filled anew or
-- closed since, from the lines' payloads: `take(text)` gives the entry of the
-- first of its lines reading `text` not given out yet — what a line
-- pasted in is.
local function register_entries()
  local reg = kawoosh.buf.register()
  if not reg then return nil end
  local held = entries_of(reg)
  if not held then return nil end
  local taken = {}
  return function(text)
    for i, l in ipairs(held) do
      if not taken[i] and l.text == text then
        taken[i] = true
        return l.who
      end
    end
  end
end

-- A listing, read: what differs from its lines as tracked
-- (`kawoosh.buf.changes`) and the odd lines, nothing else. A line
-- nothing is behind is tracked from now on and given the entry the
-- register says it is (`take`), else `NEW`. Then, for each line that
-- reads otherwise than when tracked and each odd one: the entry behind
-- it and what it reads (`seen`, or `creates` for a new line, each with
-- `id` and `ln`); the listing's own entries whose line is gone
-- (`gone`); and what the write cannot take — a name on two lines
-- (`twice`), two entries on one line (`joined`), the `../` line edited
-- — as `problems` and the ids to mark. `fresh` is the ids given an
-- entry just now, whose note is to be drawn.
local function read(L, take)
  local st, h = L.st, L.h
  local ch = kawoosh.buf.changes(h)
  L.seen, L.gone, L.creates, L.marks, L.fresh = {}, {}, {}, {}, {}
  local lns = {}
  for ln, text in pairs(ch.untracked) do
    if text ~= "" and text ~= "../" then lns[#lns + 1] = ln end
  end
  table.sort(lns)
  for _, ln in ipairs(lns) do
    local who = (take and take(ch.untracked[ln])) or NEW
    local id = kawoosh.buf.track(ln, h, payload_of(who))
    if id then
      st.ids[id] = who
      st.odd[id] = true
      L.fresh[id] = true
    end
  end
  local function problem(text) L.problems[#L.problems + 1] = text .. " in " .. L.dir end
  local names = {}
  local function look(id, to, ln)
    local who = st.ids[id]
    if not who then return end
    if who.up then
      if to ~= "../" then
        L.marks[id] = "was ../"
        problem("the `../` line edited")
      end
      return
    end
    local a = { who = who, to = to, id = id, ln = ln, L = L }
    if who.new then L.creates[#L.creates + 1] = a else L.seen[#L.seen + 1] = a end
    names[to] = names[to] or { ids = {}, lines = {} }
    table.insert(names[to].ids, id)
    names[to].lines[ln] = true
  end
  for id, to in pairs(ch.edited) do look(id, to, ch.lines[id]) end
  for id in pairs(st.odd) do
    if not ch.edited[id] then
      local to, ln = kawoosh.buf.tracked_line(id, h)
      if to then look(id, to, ln) else st.odd[id] = nil end
    end
  end
  local gone = {}
  for _, id in ipairs(ch.gone) do
    gone[id] = true
    local who = st.ids[id]
    if who and who.dir == L.dir and not who.up and not who.new then L.gone[#L.gone + 1] = who end
  end
  -- A name on two lines: among the lines read (two entries joined on
  -- one line are one line of it), and the listing's own line of that
  -- name where it still reads so.
  for name, n in pairs(names) do
    local home = st.byname[name]
    local lines = 0
    for _ in pairs(n.lines) do lines = lines + 1 end
    if home and not ch.edited[home] and not gone[home] then
      table.insert(n.ids, home)
      lines = lines + 1
    end
    if lines > 1 then
      for _, id in ipairs(n.ids) do L.marks[id] = "twice" end
      problem(name .. " twice")
    end
  end
  for _, ids in pairs(ch.shared) do
    for _, id in ipairs(ids) do L.marks[id] = "joined" end
    problem(#ids .. " entries on one line")
  end
end

-- Renames first, then moves, copies, creates, deletes.
local ORDER = { rename = 1, move = 2, copy = 3, create = 4, delete = 5 }

-- Every listing's plan: the ops per directory (`groups`), the moves and
-- copies between directories (`between`), what the write refuses
-- (`problems`), and the listings read (`listings`, each with its
-- `marks` and the meta its lines get back). One rule over where each
-- entry's lines are, its own listing first: on a line there, the entry
-- stays — renamed when the line reads otherwise — and its other lines
-- are copies; its own line gone, it moves to the first other line of it
-- and is copied to the rest; no line anywhere, it is deleted. A delete
-- and a create of one name in one listing — a line cut and undone
-- without the register's word, which the journal cannot tell from a
-- line typed where it was — is the entry as it was.
local function pending()
  local listings, edited, problems = {}, {}, {}
  local take = register_entries()
  for _, h in ipairs(kawoosh.buf.list()) do
    local d = lists(h)
    local st = d and dir.state[PREFIX .. d]
    if st and d ~= DRIVES then
      local L = { dir = d, h = h, st = st, problems = problems }
      read(L, take)
      listings[#listings + 1] = L
      if kawoosh.buf.modified(h) then edited[#edited + 1] = d end
    end
  end
  table.sort(listings, function(x, y) return x.dir < y.dir end)
  local function key(who) return who.dir .. "\n" .. who.name end
  local appear, gone = {}, {}
  for _, L in ipairs(listings) do
    for _, a in ipairs(L.seen) do
      local k = key(a.who)
      appear[k] = appear[k] or {}
      table.insert(appear[k], a)
    end
    for _, who in ipairs(L.gone) do gone[key(who)] = who end
  end
  local bydir, between = {}, {}
  local function ops_of(d)
    bydir[d] = bydir[d] or { dir = d, ops = {} }
    return bydir[d].ops
  end
  local keys = {}
  for k in pairs(appear) do keys[#keys + 1] = k end
  table.sort(keys)
  for _, k in ipairs(keys) do
    local list = appear[k]
    table.sort(list, function(x, y)
      local xh, yh = x.L.dir == x.who.dir, y.L.dir == y.who.dir
      if xh ~= yh then return xh end
      if x.L.dir ~= y.L.dir then return x.L.dir < y.L.dir end
      return x.ln < y.ln
    end)
    local who = list[1].who
    for i, a in ipairs(list) do
      local home = a.L.dir == who.dir
      local op = { name = who.name, to = a.to, id = a.id, meta = who.meta }
      if i == 1 and home then
        gone[k] = nil
        if a.to ~= who.name then
          op.kind = "rename"
          table.insert(ops_of(who.dir), op)
        end
      elseif home then
        op.kind = "copy"
        table.insert(ops_of(who.dir), op)
      else
        op.kind = (i == 1 and gone[k]) and "move" or "copy"
        if op.kind == "move" then gone[k] = nil end
        op.from, op.dir = who.dir, a.L.dir
        between[#between + 1] = op
      end
    end
  end
  for _, L in ipairs(listings) do
    local deleted = {}
    for _, who in ipairs(L.gone) do
      if gone[key(who)] then deleted[who.name] = who end
    end
    for _, c in ipairs(L.creates) do
      local who = deleted[c.to]
      if who then
        -- The entry as it was: the line is given it from now on.
        deleted[c.to] = nil
        gone[key(who)] = nil
        L.st.ids[c.id] = who
        L.fresh[c.id] = true
      else
        table.insert(ops_of(L.dir), { kind = "create", name = c.to, id = c.id })
      end
    end
  end
  for _, who in pairs(gone) do
    table.insert(ops_of(who.dir), { kind = "delete", name = who.name })
  end
  local groups = {}
  for _, g in pairs(bydir) do
    table.sort(g.ops, function(x, y)
      if ORDER[x.kind] ~= ORDER[y.kind] then return ORDER[x.kind] < ORDER[y.kind] end
      return x.name < y.name
    end)
    groups[#groups + 1] = g
  end
  table.sort(groups, function(x, y) return x.dir < y.dir end)
  table.sort(between, function(x, y)
    if ORDER[x.kind] ~= ORDER[y.kind] then return ORDER[x.kind] < ORDER[y.kind] end
    if x.name ~= y.name then return x.name < y.name end
    return x.from < y.from
  end)
  return groups, between, problems, edited, listings
end

-- An op as a line. One across listings names its directories by
-- `short`: a directory's name where it is the only one of that name
-- among the directories involved, else its path; and its new name
-- after, when it has one.
local function describe(op, short)
  if op.kind == "rename" then return "rename " .. op.name .. " → " .. op.to end
  if op.kind == "copy" and not op.from then return "copy " .. op.name .. " → " .. op.to end
  if op.kind == "move" or op.kind == "copy" then
    local f = short or function(d) return d end
    local renamed = op.to ~= op.name and op.to or ""
    return op.kind .. " " .. op.name .. ": " .. f(op.from) .. " → " .. f(op.dir) .. renamed
  end
  return op.kind .. " " .. op.name
end

-- `short` over `dirs`.
local function shortener(dirs)
  local names = {}
  for _, d in ipairs(dirs) do
    local n = fs.basename(d) or d
    names[n] = (names[n] or 0) + 1
  end
  return function(d)
    local n = fs.basename(d) or d
    return names[n] == 1 and (n .. "/") or d
  end
end

-- `to` as a path from `from`: `../b/`, `sub/`, `../`, or the whole.
local function relative(from, to)
  if to == from then return "./" end
  local under = fs.relative(to, from)
  if under then return under .. "/" end
  if fs.parent(from) == to then return "../" end
  if fs.parent(from) == fs.parent(to) then return "../" .. (fs.basename(to) or to) .. "/" end
  return to .. "/"
end

-- ---------------------------------------------------------- the write

-- Every directory touched listed again — and every listing with edits,
-- whose edits came to nothing too: the listing `here` in its pane, the
-- caret on `from`, the others where they are.
local function relist_all(touched, here, from)
  -- What was written changed the sizes: walked again.
  for d in pairs(touched) do forget(d) end
  if here then forget(here) end
  for _, h in ipairs(kawoosh.buf.list()) do
    local d = lists(h)
    if d and touched[d] and d ~= here then relist(d, h) end
  end
  if here then dir.open(here, from, false, true) end
end

-- Applies every group's ops and the ops between listings, as one
-- `kawoosh.fs.apply`: the engine keeps the order that loses no file
-- (every delete put aside first, then the copies, the renames and moves
-- in two steps, the creates; a delete that made way for what did not
-- come put back), on a thread of its own, so the window never waits on
-- the disk. The listings are read again once only the removals of what
-- was deleted are left, and a file renamed or moved has any buffer open
-- on it follow; the summary is said when the last removal is back.
-- `applied()`, when given, runs as the listings are read again.
local function apply(groups, between, edited, here, from, applied)
  local touched, changes, ops = {}, {}, {}
  local function add(op, change)
    changes[#changes + 1] = change
    ops[#changes] = op
  end
  for _, d in ipairs(edited) do touched[d] = true end
  for _, g in ipairs(groups) do touched[g.dir] = true end
  for _, op in ipairs(between) do
    touched[op.dir] = true
    if op.kind == "move" then touched[op.from] = true end
  end
  for _, g in ipairs(groups) do
    for _, op in ipairs(g.ops) do
      if op.kind == "delete" then add(op, { kind = "delete", path = at(g.dir, op.name) }) end
    end
  end
  for _, g in ipairs(groups) do
    for _, op in ipairs(g.ops) do
      if op.kind == "copy" then add(op, { kind = "copy", from = at(g.dir, op.name), to = at(g.dir, op.to) }) end
    end
  end
  for _, op in ipairs(between) do
    if op.kind == "copy" then add(op, { kind = "copy", from = at(op.from, op.name), to = at(op.dir, op.to) }) end
  end
  for _, g in ipairs(groups) do
    for _, op in ipairs(g.ops) do
      if op.kind == "rename" then add(op, { kind = "rename", from = at(g.dir, op.name), to = at(g.dir, op.to) }) end
    end
  end
  for _, op in ipairs(between) do
    if op.kind == "move" then add(op, { kind = "move", from = at(op.from, op.name), to = at(op.dir, op.to) }) end
  end
  for _, g in ipairs(groups) do
    for _, op in ipairs(g.ops) do
      if op.kind == "create" then
        add(op, { kind = "create", path = at(g.dir, op.name), dir = op.name:sub(-1) == "/" })
      end
    end
  end

  kawoosh.fs.apply(changes, {
    settled = function(outcomes)
      for i, c in ipairs(changes) do
        if (c.kind == "rename" or c.kind == "move") and outcomes[i] == true then
          kawoosh.buf.retarget(c.from, c.to)
        end
      end
      relist_all(touched, here, from)
      if applied then applied() end
      local dirs = 0
      for i, c in ipairs(changes) do
        if outcomes[i] == false and ops[i].name:sub(-1) == "/" then dirs = dirs + 1 end
      end
      if dirs > 0 then
        local left = 0
        for i in ipairs(changes) do if outcomes[i] == false then left = left + 1 end end
        kawoosh.notify("removing " .. left .. " in the background", { source = "dir", show = "log" })
      end
    end,
    done = function(outcomes)
      local failed = {}
      for i, op in ipairs(ops) do
        local o = outcomes[i]
        if o ~= true then
          -- Its first line: a reason is one line of the engine's.
          failed[#failed + 1] = describe(op) .. ": " .. (tostring(o):match("^[^\n]*"))
        end
      end
      relist_all(touched, nil, nil)
      if #failed > 0 then
        for _, f in ipairs(failed) do
          kawoosh.notify(f, { level = "error", source = "dir", show = "log" })
        end
        kawoosh.notify(#failed .. " of " .. #ops .. " failed: " .. failed[1],
          { level = "error", source = "dir" })
      else
        kawoosh.notify(#ops .. " change(s) applied", { source = "dir" })
      end
    end,
  })
end

-- The write: every listing's changes as one confirm — one listing's
-- as its lines, several listings' grouped under their directories, the
-- moves and copies between them last — applied on `Apply`. Returning
-- false keeps the buffer modified until then; with nothing to do the
-- listings with edits are read again and the write is done as it is.
---@return boolean done # false keeps the buffer modified until `Apply`
function dir.write()
  local here = listed()
  local st = dir.state[PREFIX .. (here or "")]
  if not st then
    kawoosh.echo("this listing was not opened here: :dir refresh! first")
    return false
  end
  local groups, between, problems, edited = pending()
  if #problems > 0 then
    kawoosh.notify(problems[1], { level = "error", source = "dir" })
    return false
  end
  local n = #between
  for _, g in ipairs(groups) do n = n + #g.ops end
  local from = under_caret()
  if n == 0 then
    local touched = {}
    for _, d in ipairs(edited) do touched[d] = true end
    relist_all(touched, here, from)
    kawoosh.echo("nothing to apply")
    return true
  end
  local desc, dirs = {}, {}
  local function touch(d)
    for _, x in ipairs(dirs) do if x == d then return end end
    dirs[#dirs + 1] = d
  end
  for _, g in ipairs(groups) do touch(g.dir) end
  for _, op in ipairs(between) do touch(op.from); touch(op.dir) end
  local title
  if #dirs == 1 and #between == 0 then
    title = n .. " change(s) in " .. dirs[1] .. "?"
    for _, op in ipairs(groups[1].ops) do desc[#desc + 1] = describe(op) end
  else
    title = n .. " change(s) in " .. #dirs .. " directories?"
    for _, g in ipairs(groups) do
      desc[#desc + 1] = g.dir .. ":"
      for _, op in ipairs(g.ops) do desc[#desc + 1] = "  " .. describe(op) end
    end
    if #between > 0 then
      local short = shortener(dirs)
      desc[#desc + 1] = "between them:"
      for _, op in ipairs(between) do desc[#desc + 1] = "  " .. describe(op, short) end
    end
  end
  kawoosh.confirm {
    title = title,
    lines = desc,
    actions = {
      { label = "Apply", run = function() apply(groups, between, edited, here, from) end },
      { label = "Cancel" },
    },
  }
  return false
end

-- dir.remove(paths, done): the deletes of `paths` as the write plans
-- them — one confirm listing them by directory, applied on `Apply` in
-- the write's order, every listing of their directories read again and
-- the count said under `dir` — what a pane over the tree deletes
-- through (the disk-usage pane, `du.lua`). `done()` runs once they are
-- applied; `Cancel` runs nothing.
---@param paths string[] absolute
---@param done? fun() once they are applied
---@return nil
function dir.remove(paths, done)
  local bydir, groups = {}, {}
  for _, p in ipairs(paths) do
    local d, name = fs.parent(p), fs.basename(p)
    if d and name then
      if not bydir[d] then
        bydir[d] = { dir = d, ops = {} }
        groups[#groups + 1] = bydir[d]
      end
      local st = fs.stat(p)
      table.insert(bydir[d].ops, { kind = "delete", name = name .. ((st and st.is_dir) and "/" or "") })
    end
  end
  if #groups == 0 then return end
  table.sort(groups, function(x, y) return x.dir < y.dir end)
  local desc, title = {}, nil
  if #groups == 1 then
    title = "delete " .. #groups[1].ops .. " in " .. groups[1].dir .. "?"
    for _, op in ipairs(groups[1].ops) do desc[#desc + 1] = describe(op) end
  else
    title = "delete " .. #paths .. " in " .. #groups .. " directories?"
    for _, g in ipairs(groups) do
      desc[#desc + 1] = g.dir .. ":"
      for _, op in ipairs(g.ops) do desc[#desc + 1] = "  " .. describe(op) end
    end
  end
  kawoosh.confirm {
    title = title,
    lines = desc,
    actions = {
      { label = "Delete", run = function()
          apply(groups, {}, {}, nil, nil, done)
        end },
      { label = "Cancel" },
    },
  }
end

-- ---------------------------------------------------- the annotations

-- Every listing's notes, as its text is now: on each line whose story
-- changed, what the write would make of it after the entry's meta — a
-- renamed entry `← was a.txt`, a line no entry became `← new`, a pasted
-- one `← copy from ../b/` / `← move from ../b/` (its name after, when
-- it changed), and what the write refuses: `← twice`, `← joined`, a
-- mark being the line's whole story — and the meta alone again on a
-- line whose story is over, or that was just given its entry. Told by
-- `on_change`, so the listing says what it means as it is edited; only
-- the lines whose note changes are touched.
---@return nil
function dir.changed()
  local groups, between, _, _, listings = pending()
  local stories = {}
  local function tell(d, id, text)
    stories[d] = stories[d] or {}
    stories[d][id] = text
  end
  for _, g in ipairs(groups) do
    for _, op in ipairs(g.ops) do
      if op.kind == "rename" then tell(g.dir, op.id, "was " .. op.name)
      elseif op.kind == "create" then tell(g.dir, op.id, "new")
      elseif op.kind == "copy" then tell(g.dir, op.id, "copy of " .. op.name) end
    end
  end
  for _, op in ipairs(between) do
    local from = relative(op.dir, op.from) .. (op.to ~= op.name and op.name or "")
    tell(op.dir, op.id, op.kind .. " from " .. from)
  end
  for _, L in ipairs(listings) do
    local st = L.st
    local story = stories[L.dir] or {}
    for id, mark in pairs(L.marks) do story[id] = mark end
    -- What the entry is; nothing for a line that is none, whose story
    -- starts where the column does.
    local function base(id)
      local who = st.ids[id]
      return who and who.meta or ""
    end
    local notes = {}
    for id in pairs(st.noted) do if not story[id] then notes[id] = base(id) end end
    for id in pairs(L.fresh) do if not story[id] then notes[id] = base(id) end end
    for id, text in pairs(story) do notes[id] = base(id) .. "  " .. ARROW .. text end
    st.noted = {}
    for id in pairs(story) do st.noted[id] = true end
    if next(notes) then kawoosh.buf.annotate(notes, L.h, COLUMN) end
  end
end

-- ------------------------------------------------------ directory sizes

-- `d`'s sizing walk has news (`walk_of`): each listing of `d` notes the
-- directories sized since — the entry's meta, so a line cut and pasted
-- elsewhere says it too — and, the walk done, one sorted by size is
-- listed again in its order, unless it has edits. Until then the
-- listing keeps its order under the caret; a directory the walk could
-- not read says no size. A walk no listing wants any more is let go.
---@param d string the directory walked
---@param done boolean the walk is over
---@return nil
function dir.sized(d, done)
  local w = dir.walks[d]
  if not w then return end
  w.done = done
  local wanted = false
  for _, h in ipairs(kawoosh.buf.list()) do
    local st = lists(h) == d and dir.state[PREFIX .. d]
    if st then
      wanted = true
      local notes, story = {}, false
      for id, e in pairs(st.waits) do
        local size = kawoosh.du.size(w.walk, e.path)
        if size or done then
          st.waits[id] = nil
          local who = st.ids[id]
          who.meta = meta_of(size and human(size) or "", e.modified)
          if st.noted[id] then story = true else notes[id] = who.meta end
        end
      end
      if next(notes) then kawoosh.buf.annotate(notes, h, COLUMN) end
      if done and sort_of(d).key == "size" and not kawoosh.buf.modified(h) then
        dir.relist(d, h)
      elseif story then
        dir.changed()
      end
    end
  end
  if not wanted or not sizing(d) then forget(d) end
end

-- --------------------------------------------------------- navigation

-- Up one level: from a listing to its parent with the caret on the
-- directory left; from a file to its directory with the caret on the
-- file; from what stands for a file (a vault's scratch) to that file's;
-- from anything else to the cwd.
local function up(fresh)
  local here = listed()
  if here == DRIVES then return kawoosh.echo("at the top") end
  if here then
    local parent = fs.parent(here)
    if not parent then
      -- Above a root: the drives, where there are drives.
      if #fs.drives() > 0 then return dir.open(DRIVES, nil, fresh) end
      return kawoosh.echo("at the root")
    end
    return dir.open(parent, fs.basename(here), fresh)
  end
  local ok, path = pcall(kawoosh.buf.file)
  if ok and path then
    return dir.open(fs.parent(path) or fs.cwd(), fs.basename(path), fresh)
  end
  dir.open(fs.cwd(), nil, fresh)
end

-- `:dir [PATH]`: the argument is a path, so it arrives resolved (`~`,
-- `..`, `%`) and the command line completes it; `:dir?` says which
-- directory is listed; `:dir!` lists in a new buffer, leaving the
-- listing the keyboard is in as it is.
kawoosh.command("dir", function(ctx)
  if ctx.query then
    return kawoosh.echo(listed() and (PREFIX .. listed()) or "no listing here")
  end
  if ctx.args[1] then return dir.open(ctx.args[1], nil, ctx.bang) end
  up(ctx.bang)
end, {
  args = { "path" },
  bang = "list in a new buffer, keeping this listing",
  query = "say which directory is listed",
  doc = "list DIR (or a file's directory), or the current file's, as a buffer",
})

-- `<CR>` in a listing opens the entry under the caret. The command is
-- gated on the listing; `<CR>` elsewhere is the binding below it,
-- `goto location` on a `when` of its own, which the engine falls
-- through to when this one cannot run. A listing left for a file goes
-- — `-` from the file lists the directory again, the caret on it —
-- unless its edits hold it (a plan not yet written) or another pane
-- still shows it.
kawoosh.command("dir enter", function()
  local d = listed()
  local line = kawoosh.buf.line(kawoosh.buf.cursor().line)
  if not line or line == "" then return end
  if line == "../" then return up() end
  if d == DRIVES then return dir.open(line) end
  local target = fs.join(d, (line:gsub("/$", "")))
  if line:sub(-1) == "/" then return dir.open(target) end
  local h = kawoosh.buf.current()
  kawoosh.open(target)
  if h and not kawoosh.buf.modified(h) then
    kawoosh.buf.close(h, { if_hidden = true })
  end
end, {
  when = { "language:dir" },
  doc = "open the entry under the caret",
})

-- `:dir close`, or <C-c> (oil's): the pane back to the buffer it showed
-- before the listing — the file `-` came from — and the listing goes,
-- as `<CR>` on a file leaves it: unless its edits hold it or another
-- pane still shows it.
kawoosh.command("dir close", function()
  local h = kawoosh.buf.current()
  kawoosh.buf.back()
  if h and not kawoosh.buf.modified(h) then
    kawoosh.buf.close(h, { if_hidden = true })
  end
end, {
  when = { "language:dir" },
  doc = "go back to the buffer the listing was opened from",
})

-- `<leader>y*` in a listing: the path of the entry under the caret —
-- the listed directory's on `../` — in the form the engine's `path
-- copy` names (`kawoosh.fs.form`), onto the clipboard and into the
-- register. The same keys as a file's, gated on the listing.
local COPIES = {
  { "p", "relative" }, { "P", "absolute" }, { "d", "dir" },
  { "D", "dir absolute" }, { "n", "name" }, { "N", "stem" },
}
for _, c in ipairs(COPIES) do
  local form = c[2]
  kawoosh.command("dir copy " .. form, function()
    local d = listed()
    if not d or d == DRIVES then return end
    local name = under_caret()
    local path = name and fs.join(d, name) or d
    local text, why = fs.form(path, form)
    if not text then return kawoosh.echo(why) end
    kawoosh.copy(text)
    kawoosh.echo("copied " .. text)
  end, {
    when = { "language:dir" },
    doc = "copy the entry's path (" .. form .. ")",
  })
end

-- `:dir reveal`, or `gX`: the entry under the caret shown in the OS's
-- file manager (Finder, Explorer, the desktop's), selected among the
-- listed directory's entries; on `../`, or in a listing with none, the
-- listed directory's own entries (`kawoosh.reveal`). A line renamed or
-- typed in and not written yet is nothing there to show, said; a
-- listing on a host has no file manager here, said too.
kawoosh.command("dir reveal", function()
  local d = listed()
  if not d then return end
  if d == DRIVES then
    local drive = kawoosh.buf.line(kawoosh.buf.cursor().line)
    if drive and drive ~= "" then kawoosh.reveal(drive, { inside = true }) end
    return
  end
  local name = under_caret()
  if name then return kawoosh.reveal(fs.join(d, name)) end
  kawoosh.reveal(d, { inside = true })
end, {
  when = { "language:dir" },
  doc = "show the entry under the caret in the OS's file manager (Finder, Explorer)",
})

-- `:dir cd`, or `~`: the working directory follows the listing,
-- so a terminal opened next starts here. A subcommand of `:dir`, so it
-- completes there; `when` names the listing, so anywhere else the
-- engine answers `dir cd needs language:dir` and nothing runs.
kawoosh.command("dir cd", function()
  fs.chdir(listed())
end, {
  when = { "language:dir" },
  doc = "make the listed directory the working directory",
})

-- The directory `here` read again, the caret kept on its entry; with
-- edits, asked first — what they would have done shown — unless
-- `force`.
local function refresh(here, force, from)
  local h = buffer_of(here)
  if h and kawoosh.buf.modified(h) and not force then
    local groups, between = pending()
    local lines = {}
    for _, g in ipairs(groups) do
      if g.dir == here then
        for _, op in ipairs(g.ops) do lines[#lines + 1] = describe(op) end
      end
    end
    for _, op in ipairs(between) do
      if op.dir == here or op.from == here then lines[#lines + 1] = describe(op, shortener { op.from, op.dir }) end
    end
    return kawoosh.confirm {
      title = "Drop the edits to " .. here .. "?",
      lines = lines,
      actions = {
        { label = "Drop", run = function() refresh(here, true, from) end },
        { label = "Keep" },
      },
      default = 2,
    }
  end
  dir.open(here, from, false, true)
end

-- `:dir refresh`, or <C-l>: the directory read again, the caret kept
-- on its entry, its directories sized again where they are sized. A
-- listing with edits asks before dropping them; `!` drops them without
-- asking.
kawoosh.command("dir refresh", function(ctx)
  forget(listed())
  refresh(listed(), ctx.bang, under_caret())
end, {
  when = { "language:dir" },
  bang = "drop the listing's edits without asking",
  doc = "read the listed directory again",
})

-- `:dir sort name|size|mtime|type`, `!` for the reverse — yazi's keys
-- under `m`, `ma` `ms` `mm` `me` and the capitals for the reverse: the
-- listing read again in that order, remembered for the directory and
-- as the order a directory with none of its own takes (`sort_of`). A
-- listing with edits is asked first, as `<C-l>` asks.
for key in pairs(SORT_KEYS) do
  kawoosh.command("dir sort " .. key, function(ctx)
    local here = listed()
    sort_chosen(here, { key = key, reverse = ctx.bang == true })
    refresh(here, false, under_caret())
  end, {
    when = { "language:dir" },
    bang = "the reverse: largest, newest, or z first",
    doc = "list again by " .. key,
  })
end

-- `J` in a listing: refused. A line is one entry; two on a line is
-- nothing the write could do, and it says so rather than plan it.
kawoosh.command("dir join", function()
  kawoosh.echo("a line is one entry: no joining in a listing")
end, {
  when = { "language:dir" },
  doc = "refuse to join lines in a listing",
})

-- ------------------------------------------------------------ preview

-- What the preview shows of one path, kept for as long as the file is
-- the same (its size and mtime): a directory's names — read on the io
-- thread, `reading…` until they come, the pane drawn again when they
-- do — a text file's first lines, or a word on why not.
local cache = {}
-- The entry under the caret's stat, `{ path =, ok =, st = }`, kept until
-- the caret leaves it or its watch sees it move (written, made, gone):
-- a stat each frame is a read the host keeps no generation of, and the
-- pane was never replayed (lua-boundary.md Decision 10).
local statted = nil
local function stat_of(path)
  if statted and statted.path == path then return statted.ok, statted.st end
  local ok, st = pcall(fs.stat, path)
  statted = { path = path, ok = ok, st = st }
  kawoosh.fs.watch("dir preview", { path }, function() statted = nil end)
  return ok, st
end
local PREVIEW_MAX = 512 * 1024
local PREVIEW_LINES = 400

-- The files the preview draws as a picture (`kawoosh.image`, what the
-- engine decodes), by extension.
dir.images = { png = true, apng = true, jpg = true, jpeg = true, gif = true, webp = true, bmp = true,
  svg = true, svgz = true }

---@param path string
---@return boolean
function dir.is_image(path)
  local ext = path:match("%.([%w]+)$")
  return ext ~= nil and dir.images[ext:lower()] == true
end

local function preview_of(path, st)
  local key = tostring(st.size) .. ":" .. tostring(st.modified)
  local c = cache[path]
  if c and c.key == key then return c end
  c = { key = key, lines = {} }
  cache = { [path] = c }
  if st.is_dir then
    c.note = "reading…"
    fs.list(path, function(entries, err)
      if cache[path] ~= c then return end
      c.note = nil
      if not entries then
        c.note = tostring(err)
        return
      end
      for _, e in ipairs(entries) do
        c.lines[#c.lines + 1] = e.is_dir and (e.name .. "/") or e.name
      end
      if #c.lines == 0 then c.note = "empty" end
    end)
  elseif dir.is_image(path) then
    c.image = true
  elseif st.size > PREVIEW_MAX then
    c.note = "too big to preview (" .. human(st.size) .. ")"
  else
    local ok, text = pcall(fs.read, path)
    if not ok then
      c.note = "not text"
    elseif text:find("\0", 1, true) then
      c.note = "binary"
    else
      -- What a mask rule hides in the file stays hidden here.
      text = kawoosh.secrets.mask_text(text, path)
      for line in (text .. "\n"):gmatch("(.-)\n") do
        c.lines[#c.lines + 1] = (line:gsub("\t", "    "))
        if #c.lines >= PREVIEW_LINES then break end
      end
    end
  end
  return c
end

-- The preview pane: the entry under the listing's caret — its path,
-- what it is, and its head — read from the listing the keyboard is in
-- (or was in last), so `j` and `k` in the listing move it, and moving
-- to another listing's pane moves it there.
kawoosh.view(PREVIEW, function(ctx)
  local t = ctx.env.theme
  -- The editor's smaller chrome text (its length token), 12 px at the
  -- default font.
  local size = ctx.metrics.small
  local mono = { family = "$editor", size = size }
  local root = column { pad = 8, gap = 2, clip = true }
  local function say(s, color)
    root[#root + 1] = text(s, { size = size, color = color or t.muted, wrap = "word" })
  end
  local h, d = followed_listing()
  if not h then
    say("no listing")
    return root
  end
  local name = under_caret(h)
  if not name then
    say(d, t.fg)
    return root
  end
  local path = fs.join(d, name)
  local ok, st = stat_of(path)
  say(path, t.fg)
  if not ok then
    say("not on disk yet")
    return root
  end
  local facts = st.is_dir and "directory" or human(st.size)
  if st.is_symlink then facts = facts .. ", a link" end
  if st.modified then facts = facts .. "  " .. when(st.modified) end
  say(facts)
  -- Its mode as `ls -l` draws it and its owner, where the disk says
  -- them: what `:dir chmod` and `:dir chown` change.
  if st.perms then
    local u, g = st.user or st.uid, st.group or st.gid
    say(st.perms .. (u and ("  " .. tostring(u) .. ":" .. tostring(g or "")) or ""))
  end
  local c = preview_of(path, st)
  if c.note then say(c.note) end
  -- A picture: fitted to the pane, never larger than it is.
  if c.image then
    local img, why = kawoosh.image(path)
    if not img then
      say(why or "reading…")
      return root
    end
    say(img.width .. " × " .. img.height)
    local room_w = math.max((ctx.width or 400) - 16, 16)
    local room_h = math.max((ctx.height or 300) - 3 * (size + 8) - 8, 16)
    local scale = math.min(1, room_w / img.width, room_h / img.height)
    root[#root + 1] = image {
      id = img.id, fit = "contain",
      width = math.max(1, math.floor(img.width * scale)),
      height = math.max(1, math.floor(img.height * scale)),
    }
    return root
  end
  local row_h = size + 4
  local rows = (ctx.height or 0) > 0 and math.floor((ctx.height - 3 * (size + 8)) / row_h) or 40
  for i = 1, math.min(#c.lines, math.max(rows, 0)) do
    local l = c.lines[i]
    if l == "" then
      root[#root + 1] = row { height = row_h }
    else
      root[#root + 1] = text(l, mono)
    end
  end
  return root
end, function(ev)
  if ev.kind == "key" and (ev.key == "q" or ev.key == "<Esc>" or ev.key == "<C-p>") then
    kawoosh.view_close(PREVIEW)
    return true
  end
end)

-- `:dir preview`, or <C-p>: the preview pane beside the listing, and
-- away again; the keyboard stays in the listing.
kawoosh.command("dir preview", function()
  kawoosh.view_toggle(PREVIEW, { focus = false })
end, {
  when = { "language:dir" },
  doc = "show the entry under the caret in a pane beside, or hide it",
})

-- A directory opened as a file — `:e DIR`, `kawoosh DIR` on the command
-- line — is listed.
kawoosh.on_open(function(path, private)
  if fs.is_dir(path) then
    dir.open(path, nil, nil, nil, private)
    return true
  end
end)

-- A listing a session brings back, empty, is read again where it is.
kawoosh.on_restore(function(name, h)
  local d = name:match("^dir: (.*)$")
  if d and d ~= DRIVES and fs.is_dir(d) then relist(d, h) end
end)

-- ------------------------------------------------------ version control

-- What version control says of a listing's entries, painted on their
-- names: ignored faint, untracked and added green, modified in the
-- command colour, a conflict red (`kawoosh.buf.paint`, set "vcs"). The
-- backend is `kawoosh.vcs`'s (docs/design/vcs.md Decision 4): whichever
-- owns the listed directory answers `status` for what is under it, and
-- another system is `kawoosh.vcs.register`'s to add — the listing has
-- no providers of its own. `dir.vcs_enabled = false` in the settings
-- leaves the listings plain.

-- Which state wins where a directory holds several.
local RANK = { conflict = 5, modified = 4, added = 3, untracked = 2, ignored = 1 }

-- The states by entry name of directory `d`, from a backend's files
-- (`{ path =, state = }`, absolute): a file under an entry's directory
-- gives the entry its state, the strongest winning; a file deleted
-- makes its directory modified. Ignored is the one state that does not
-- climb: a directory holding ignored files (`*_templ.go`, a
-- `node_modules/` deep inside) is not ignored itself — only an entry
-- git names (`data/`) is.
---@param d string the directory listed
---@param files kawoosh.vcs.File[] a backend's, absolute
---@return table<string, kawoosh.vcs.State> states by entry name, a directory's without its `/`
function dir.states_of(d, files)
  local states = {}
  for _, f in ipairs(files) do
    -- By components, in the platform's separators: `C:\p` is under
    -- `C:\`, not a prefix's text.
    local under = fs.relative(f.path, d)
    if under and under ~= "." then
      local entry, rest = under:match("^([^/\\]+)(.*)$")
      local state = f.state == "deleted" and "modified" or f.state
      if state == "ignored" and rest:match("[^/\\]") then state = nil end
      if entry and RANK[state] then
        local was = states[entry]
        if not was or RANK[state] > RANK[was] then states[entry] = state end
      end
    end
  end
  return states
end

local decoration_watches = {}
-- Asks the backend that owns `d` about listing `name` and paints its
-- lines, read as they are when the answer comes (edited meanwhile or
-- not).
---@param name string the listing buffer's name
---@param d string the directory it lists
---@return nil
function dir.decorate(name, d)
  if kawoosh.opt("dir.vcs_enabled") == false or not kawoosh.vcs then return end
  kawoosh.vcs.listing_status(d, function(files)
      if not files then return end
      local states = dir.states_of(d, files)
      local h
      for _, x in ipairs(kawoosh.buf.list()) do
        if kawoosh.buf.name(x) == name then h = x end
      end
      if not h then return end
      -- A directory's mtime alone misses writes to existing files and
      -- ignore rules above it. Watch the entries and the paths the
      -- backend reported as well; filesystem work stays on the watcher.
      local paths, seen = {}, {}
      local function watch(p)
        if p and not seen[p] then seen[p] = true; paths[#paths + 1] = p end
      end
      watch(d)
      for _, line in ipairs(kawoosh.buf.lines(h)) do watch(fs.join(d, line:gsub("/$", ""))) end
      for _, f in ipairs(files) do watch(f.path); watch(fs.parent(f.path)) end
      local at = d
      while at do
        watch(fs.join(at, ".gitignore"))
        watch(fs.join(at, ".git"))
        watch(fs.join(at, ".git", "info", "exclude"))
        watch(fs.join(at, ".git", "config"))
        local parent = fs.parent(at)
        if parent == at then break end
        at = parent
      end
      local key = table.concat(paths, "\0")
      if decoration_watches[d] ~= key then
        decoration_watches[d] = key
        kawoosh.fs.watch("dir vcs:" .. d, paths, function()
          kawoosh.vcs.listing_changed(d, true)
        end)
      end
      local spans, at = {}, 0
      for _, line in ipairs(kawoosh.buf.lines(h)) do
        local entry = line:gsub("/$", "")
        local state = states[entry]
        if state then spans[#spans + 1] = { at, at + #line, state } end
        at = at + #line + 1
      end
      kawoosh.buf.paint("vcs", spans, h)
  end)
end

-- ------------------------------------------------ hidden files, watch

-- Every listing open, by handle, and the directory it lists.
local function open_listings()
  local out = {}
  for _, h in ipairs(kawoosh.buf.list()) do
    local d = lists(h)
    if d and d ~= DRIVES then out[#out + 1] = { h = h, dir = d } end
  end
  return out
end

-- The directories the open listings show, on a watch: one that changes
-- on disk — an entry made, removed, renamed by anything — is read again
-- where it is, unless the listing has edits of its own (its plan comes
-- first; `<C-l>` asks).
local tree_watch_roots
---@param also? string a directory watched too: one whose listing is not in the snapshot yet
---@return nil
function dir.watch_sync(also)
  local dirs, seen = {}, {}
  if also then
    seen[also] = true
    dirs[1] = also
  end
  for _, l in ipairs(open_listings()) do
    if not seen[l.dir] then
      seen[l.dir] = true
      dirs[#dirs + 1] = l.dir
    end
  end
  -- A sizing walk of a directory no listing shows, or none sizes, is
  -- let go here: every listing opened or read again comes this way.
  for d in pairs(dir.walks) do
    if not seen[d] or not sizing(d) then forget(d) end
  end
  for d in pairs(decoration_watches) do
    if not seen[d] then
      kawoosh.fs.watch("dir vcs:" .. d, nil)
      decoration_watches[d] = nil
    end
  end
  local local_dirs = {}
  if kawoosh.opt("dir.vcs_enabled") ~= false then
    for _, d in ipairs(dirs) do
      if not d:match("^[%w_%.%-][%w_%.%-]+:[/~]") then local_dirs[#local_dirs + 1] = d end
    end
  end
  table.sort(local_dirs)
  local trees = table.concat(local_dirs, "\0")
  if trees ~= tree_watch_roots then
    tree_watch_roots = trees
    kawoosh.fs.watch_tree("dir vcs tree", #local_dirs > 0 and local_dirs or nil, function(changed)
      for _, l in ipairs(open_listings()) do
        local relevant = false
        for _, path in ipairs(changed) do
          local down, up = fs.relative(path, l.dir), fs.relative(l.dir, path)
          if (down and down:sub(1, 2) ~= "..") or (up and up:sub(1, 2) ~= "..") then relevant = true; break end
        end
        if relevant then
          kawoosh.vcs.listing_changed(l.dir)
          dir.decorate(PREFIX .. l.dir, l.dir)
        end
      end
    end)
  end
  if #dirs == 0 then return kawoosh.fs.watch("dir", nil) end
  kawoosh.fs.watch("dir", dirs, function(changed)
    local moved = {}
    for _, d in ipairs(changed) do moved[d] = true end
    for _, l in ipairs(open_listings()) do
      if moved[l.dir] and not kawoosh.buf.modified(l.h) then relist(l.dir, l.h) end
    end
  end)
end

-- ------------------------------------------------- modes and owners

-- The entries a command on entries acts on (docs/design/dir.md
-- Decision 1): the one behind the line under each caret — several
-- carets, several entries — or behind every line a visual selection
-- covers. The entry the line tracks, not the text it reads: a line
-- renamed and not written yet is still the file on disk, and one
-- pasted from another listing is that listing's entry. `../` is no
-- entry; a line nothing on disk is behind yet (typed in, `NEW`) is
-- counted in `fresh`. Visual mode is left, as a command on a selection
-- leaves it.
local function chosen(h)
  local st = dir.state[PREFIX .. (lists(h) or "")]
  if not st then return {}, 0 end
  local lines = kawoosh.buf.lines(h)
  local starts, off = {}, 0
  for i, l in ipairs(lines) do
    starts[i] = off
    off = off + #l + 1
  end
  -- The line (from 1) holding byte `off`.
  local function line_at(off)
    local lo, hi = 1, #starts
    while lo < hi do
      local mid = (lo + hi + 1) // 2
      if starts[mid] <= off then lo = mid else hi = mid - 1 end
    end
    return lo
  end
  local visual = kawoosh.mode() == "visual"
  local want, order = {}, {}
  for _, s in ipairs(kawoosh.buf.selections(h)) do
    local a, z = s.head, s.head
    if visual then a, z = math.min(s.anchor, s.head), math.max(s.anchor, s.head) end
    for ln = line_at(a), line_at(z) do
      if not want[ln] then
        want[ln] = true
        order[#order + 1] = ln
      end
    end
  end
  if visual then kawoosh.cmd("normal") end
  table.sort(order)
  local id_at = {}
  for id, ln in pairs(kawoosh.buf.tracked_lines(h)) do
    if ln then id_at[ln] = id end
  end
  local paths, seen, fresh = {}, {}, 0
  for _, ln in ipairs(order) do
    local who = id_at[ln] and st.ids[id_at[ln]]
    local text = lines[ln] or ""
    if who and who.up or text == "../" or text == "" then
      -- `../`, or a line of nothing: no entry.
    elseif not who or who.new then
      fresh = fresh + 1
    else
      local p = at(who.dir, who.name)
      if not seen[p] then
        seen[p] = true
        paths[#paths + 1] = p
      end
    end
  end
  return paths, fresh
end

local WORDS = {
  chmod = { what = "a mode: 755, u+x, go-w, a=r", label = "mode" },
  chown = { what = "an owner: OWNER, OWNER:GROUP, :GROUP", label = "owner" },
}

-- How a path stands after a change, for the one-entry answer: its
-- mode as `ls -l` draws it, or its owner and group by name.
local function standing(which, path)
  local ok, st = pcall(fs.stat, path)
  if not ok or not st then return nil end
  if which == "chmod" then
    return st.perms and string.format("%s (%o)", st.perms, st.mode) or nil
  end
  local u, g = st.user or st.uid, st.group or st.gid
  return u and (tostring(u) .. ":" .. tostring(g or "")) or nil
end

-- What a change did, said under `dir` as a write's outcome is: the
-- path's new standing for one entry, a count for more; each failure in
-- `:messages`, the first in an error toast, the rest of the entries
-- changed all the same. Every listing of a directory touched has its
-- version control's word asked again (`+x` is a change to git), and
-- the preview's stat is read again.
local function said(which, spec, paths, report, fresh, recursive)
  statted = nil
  local skipped = fresh > 0 and (" · " .. fresh .. " new line(s) skipped: not on disk until :w") or ""
  for _, f in ipairs(report.failed) do
    kawoosh.notify(which .. " " .. spec .. ": " .. f.why, { level = "error", source = "dir", show = "log" })
  end
  if #report.failed > 0 then
    kawoosh.notify(#report.failed .. " of " .. (report.done + #report.failed) .. " failed: "
      .. report.failed[1].why .. skipped, { level = "error", source = "dir" })
  elseif #paths == 1 and not recursive then
    local now = standing(which, paths[1])
    kawoosh.notify((fs.basename(paths[1]) or paths[1]) .. ": " .. (now or (spec .. " set")) .. skipped,
      { source = "dir" })
  else
    kawoosh.notify(which .. " " .. spec .. ": " .. report.done .. " changed" .. skipped, { source = "dir" })
  end
  local dirs = {}
  for _, p in ipairs(paths) do
    local d = fs.parent(p)
    if d then dirs[d] = true end
  end
  for _, l in ipairs(open_listings()) do
    if dirs[l.dir] and dir.decorate then dir.decorate(PREFIX .. l.dir, l.dir) end
  end
end

-- `:dir chmod MODE` and `:dir chown OWNER[:GROUP]`: the mode or the
-- owner set on the entries under the carets or the visual selection
-- (`chosen`), on the io thread (`kawoosh.fs.chmod`, `fs.chown`) —
-- here, on a host over SFTP (an owner by number there) or through a
-- host's shell. The link is followed, as `chmod(1)` follows it. `!`
-- changes everything under a directory too, a link met there left
-- alone: never without asking for it, since a mode for a tree is a
-- mode for files that were never on screen, and a recursive change has
-- no undo.
for which, w in pairs(WORDS) do
  kawoosh.command("dir " .. which, function(ctx)
    local h, d = kawoosh.buf.current(), listed()
    if not d or d == DRIVES then return end
    local spec = table.concat(ctx.args, " ")
    if spec == "" then return kawoosh.echo(which .. ": " .. w.what) end
    local paths, fresh = chosen(h)
    if #paths == 0 then
      return kawoosh.echo(fresh > 0 and "not on disk until :w: write the new line first" or "no entry here")
    end
    local recursive = ctx.bang == true
    local ok, why = fs[which](paths, spec, { recursive = recursive }, function(report)
      said(which, spec, paths, report, fresh, recursive)
    end)
    if not ok then kawoosh.echo(which .. ": " .. tostring(why)) end
  end, {
    args = { "text" },
    when = { "language:dir" },
    bang = "everything under a directory too, links left alone",
    doc = which == "chmod"
      and "set the mode (755, u+x, go-w) of the entries under the carets or the selection"
      or "set the owner (OWNER, OWNER:GROUP, :GROUP) of the entries under the carets or the selection",
  })
end

-- `:dir copy file`, or `<leader>yf`: the entries under the carets or
-- the visual selection (`chosen`) onto the clipboard as the files
-- themselves, to paste into Finder, Explorer, a mail or a chat
-- (`kawoosh.copy_files`, kui F247), their paths into the register; on
-- `../`, the listed directory.
kawoosh.command("dir copy file", function()
  local h, d = kawoosh.buf.current(), listed()
  if not d or d == DRIVES then return end
  local paths, fresh = chosen(h)
  if #paths == 0 and fresh > 0 then return kawoosh.echo("not on disk until :w: write the new line first") end
  kawoosh.copy_files(#paths > 0 and paths or { d })
end, {
  when = { "language:dir" },
  doc = "copy the entries under the carets or the selection as files, to paste into the file manager or a mail",
})

-- `g.` (oil's): dot files shown or not, every unedited listing read
-- again.
kawoosh.command("dir hidden", function()
  local show = kawoosh.opt("dir.hidden") == false
  kawoosh.opt("dir.hidden", show)
  for _, l in ipairs(open_listings()) do
    if not kawoosh.buf.modified(l.h) then relist(l.dir, l.h) end
  end
  kawoosh.echo(show and "hidden files shown" or "hidden files hidden")
end, { doc = "show or hide the dot files in the listings (`dir.hidden`, `g.`)" })

-- `gS`: the directories sized or not (`dir.sizes`), every unedited
-- listing read again. A listing sorted by size sizes them either way.
kawoosh.command("dir sizes", function()
  local on = kawoosh.opt("dir.sizes") ~= true
  kawoosh.opt("dir.sizes", on)
  for _, l in ipairs(open_listings()) do
    if not kawoosh.buf.modified(l.h) then relist(l.dir, l.h) end
  end
  if #open_listings() == 0 then dir.watch_sync() end
  kawoosh.echo(on and "directories sized" or "directories not sized")
end, { doc = "size the directories in the listings, everything under each counted, or stop (`dir.sizes`, `gS`)" })

-- The listing's keys are its own (docs/design/local-maps.md): found in a
-- `dir` buffer and nowhere else, over the editor's on the same keys —
-- `<CR>` is `goto location` everywhere but here, `m` marks everywhere
-- but here, where `ma` `ms` `mm` `me` sort.
local LISTING = { language = "dir" }
kawoosh.map("n", "g.", "dir hidden", LISTING)
kawoosh.map("n", "gS", "dir sizes", LISTING)
kawoosh.map("n", "<CR>", "dir enter", LISTING)
-- A double click on a line is `<CR>` on it.
kawoosh.map("n", "<2-LeftMouse>", "dir enter", LISTING)
-- oil's `~`: the listed directory as the working one — its one key,
-- since it runs in a listing only (keymap-regroup.md: no leader where
-- a key without one does it; `_`, the working directory's listing, is
-- the engine's beside `-`).
kawoosh.map("n", "~", "dir cd", LISTING)
-- `gz`: the directory jumps (`dirs.lua`, zoxide's), a pick listed here.
-- Not yazi's bare `z`, which would take `zz` `zs` `ze` from a listing.
kawoosh.map("n", "gz", "picker dirs", LISTING)
-- `gX`: the entry handed to the OS's file manager, as `gx` hands a link
-- to the OS — `gx` itself stays the link opener here.
kawoosh.map("n", "gX", "dir reveal", LISTING)
for _, c in ipairs(COPIES) do
  kawoosh.map("n", "<leader>y" .. c[1], "dir copy " .. c[2], LISTING)
end
kawoosh.map("n", "<leader>yf", "dir copy file", LISTING)
kawoosh.map("v", "<leader>yf", "dir copy file", LISTING)
kawoosh.map("n", "<C-l>", "dir refresh", LISTING)
kawoosh.map("n", "<C-c>", "dir close", LISTING)
kawoosh.map("n", "<C-p>", "dir preview", LISTING)
kawoosh.map("n", "J", "dir join", LISTING)
kawoosh.map("v", "J", "dir join", LISTING)
-- `m` marks elsewhere, and is the sort prefix in a listing.
for key, letter in pairs { name = "a", size = "s", mtime = "m", type = "e" } do
  kawoosh.map("n", "m" .. letter, "dir sort " .. key, LISTING)
  kawoosh.map("n", "m" .. letter:upper(), "dir sort " .. key .. "!", LISTING)
end
