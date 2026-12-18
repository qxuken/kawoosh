-- Version control (docs/design/vcs.md): the backends, and what the
-- editor asks of them. A backend is a table of functions
-- (`kawoosh.vcs.register(name, backend)`), and what it lacks it does
-- not have — a command whose backend has no `blame` says so. The
-- editor owns the diff: a backend only says what a buffer's *base* is
-- (`kawoosh.buf.base`), and the gutter's signs, `]h`, a reset and the
-- review come out of the engine the same for every backend.
--
-- Bundled: git, whole; fossil, for what it answers plainly.
--
--   kawoosh.vcs.register("jj", {
--     probe = function(dir, done) … end,            -- done(root) or done(nil)
--     head = function(root, done) … end,            -- done{ branch =, rev = }
--     base = function(root, path, rev, done) … end, -- done(text) or done(nil, why); rev nil = the index
--     status = function(root, done, opts) … end,    -- done{ { path =, state = }, … }; opts.under, opts.untracked
--     changed = function(root, from, to, done) … end,
--     merge_base = function(root, a, b, done) … end,
--     refs = function(root, done) … end,
--     blame = function(root, path, text, done) … end,
--     log = function(root, path, done) … end,
--     show = function(root, rev, done) … end,
--     worktrees = function(root, done) … end,
--     worktree_add = function(root, path, branch, done) … end,
--     watch = function(root) … end,                 -- the paths whose change means "ask again": a list,
--                                                   -- or { head = {…}, index = {…} } (Decision 13)
--     index_ids = function(root, paths, done) … end, -- done{ [path] = id }: each file's entry in the index
--     stage = function(root, path, patch, done) … end, -- the index patched: done(true) or done(false, why)
--     unstage_file = function(root, path, done) … end, -- restore one index entry, leaving the file alone
--   })

local fs = kawoosh.fs
local picker = kawoosh.picker

---What a version control system answers, by name (`kawoosh.vcs.register`): every field a function, each one optional — what a backend lacks it does not have, and a command that needs it says so. Paths are absolute; `root` is what `probe` answered.
---@class kawoosh.vcs.Backend
---@field probe? fun(dir: string, done: fun(root: string?)) whether this system owns `dir`: `done(root)`, or `done(nil)` for the next backend
---@field head? fun(root: string, done: fun(head: kawoosh.vcs.Head?)) the branch and revision checked out
---@field base? fun(root: string, path: string, rev: string?, done: fun(text: string?, why: string?)) a file's text at `rev` (`"HEAD"`, a revision), nil `rev` the index; `done(nil, why)` when it has none
---@field status? fun(root: string, done: fun(files: kawoosh.vcs.File[]?), opts?: kawoosh.vcs.StatusOpts) the changed, untracked and ignored files
---@field changed? fun(root: string, from: string, to: string?, done: fun(files: kawoosh.vcs.File[]?)) the files changed between two revisions, nil `to` the working tree
---@field merge_base? fun(root: string, a: string, b: string, done: fun(rev: string?)) where `a` and `b` parted
---@field refs? fun(root: string, done: fun(refs: string[]?)) the branches and tags, by short name
---@field blame? fun(root: string, path: string, text: string, done: fun(rows: kawoosh.vcs.BlameRow[]?, why: string?)) who last changed each line of `text`, the buffer's text as it is
---@field log? fun(root: string, path: string?, done: fun(commits: kawoosh.vcs.Commit[]?, why: string?)) the commits that touched `path` (a file or a directory), nil the whole project's, newest first
---@field show? fun(root: string, rev: string, done: fun(text: string?, why: string?)) a commit as a patch, its paths from `a/` and `b/`
---@field worktrees? fun(root: string, done: fun(list: kawoosh.vcs.Worktree[]?)) the worktrees of the repository
---@field worktree_add? fun(root: string, path: string, branch: string, done: fun(ok: boolean, why: string?)) a worktree made at `path` on `branch`, made from HEAD when there is none
---@field watch? fun(root: string): kawoosh.vcs.Watch the paths whose change means "ask again"
---@field index_ids? fun(root: string, paths: string[], done: fun(ids: table<string, string>?)) each file's entry in the index by the path asked with, `""` for none; nil when it could not ask
---@field stage? fun(root: string, path: string, patch: string, done: fun(ok: boolean, why: string?)) the index patched (a hunk staged or unstaged): `patch` is the hunks alone, no file header
---@field unstage_file? fun(root: string, path: string, done: fun(ok: boolean, why: string?)) restore one file's index entry, leaving the working tree alone

---What a backend's `head` answers.
---@class kawoosh.vcs.Head
---@field branch? string the branch checked out; nil detached
---@field rev? string the revision checked out, whole

---A file a backend's `status` or `changed` names.
---@class kawoosh.vcs.File
---@field path string absolute
---@field state kawoosh.vcs.State
---@field staged? boolean something of it is staged (git's X)
---@field unstaged? boolean something of it is changed since the index (git's Y)

---What a file is to version control.
---@alias kawoosh.vcs.State
---| "modified"
---| "added"
---| "deleted"
---| "untracked"
---| "conflict"
---| "ignored"

---What a backend's `status` may be asked.
---@class kawoosh.vcs.StatusOpts
---@field under? string only what is under this directory (a listing's)
---@field untracked? "normal"|"all" an untracked directory as one entry, or every file in it (the default)

---A run of lines a backend's `blame` gives to one revision.
---@class kawoosh.vcs.BlameRow
---@field line integer the first line, from 1
---@field count integer how many lines
---@field rev string the revision; all zeros for lines not committed
---@field author? string
---@field time? integer when, in seconds since the epoch
---@field summary? string the commit's first line

---A commit as a backend's `log` gives it.
---@class kawoosh.vcs.Commit
---@field rev string the revision, whole
---@field short? string its short spelling; the first eight characters of `rev` when nil
---@field author? string
---@field time? integer when, in seconds since the epoch
---@field summary string the commit's first line

---A worktree as a backend's `worktrees` gives it.
---@class kawoosh.vcs.Worktree
---@field path string
---@field branch? string nil detached

---What a backend's `watch` answers: a list of paths whose change is the repository moved, or the head's and the index's apart — the index's alone moving is only the index written (docs/design/vcs.md Decision 13).
---@alias kawoosh.vcs.Watch string[]|{ head?: string[], index?: string[] }

---A directory's backend, as `vcs.root` and `vcs.of` answer it.
---@class kawoosh.vcs.Root
---@field name string the backend's name (`"git"`)
---@field root string the repository's root
---@field backend kawoosh.vcs.Backend
---@field watched? boolean the root's watch is set

---A file of a review, as `vcs.layout` lays it out.
---@class kawoosh.vcs.ReviewFile
---@field rel string its path from the root, the header's
---@field hunks kawoosh.buf.Hunk[] as `kawoosh.diff` makes them
---@field lines integer the new text's line count
---@field path? string the file, shown from its buffer
---@field name? string or the scratch buffer holding the new text
---@field about? string the file a scratch is of, whose mask rules apply
---@field old_shown? string[] the old text's lines as a list shows them, masked

---Version control (`kawoosh.vcs`): the backends, and what the editor asks of them.
---@class kawoosh.vcs
---@field backends table<string, kawoosh.vcs.Backend> by name: `vcs.register(name, backend)`

local vcs = { backends = {} }
kawoosh.vcs = vcs

kawoosh.setting("vcs.enabled", { type = "boolean", doc = "version control read for the buffers: the gutter's signs, the branch; on unless false" })
kawoosh.setting("vcs.backends", { type = "list", doc = "the backends asked which owns a directory, in order (`{ \"git\", \"fossil\" }`)" })
kawoosh.setting("vcs.base", { type = { "index", "head" }, doc = "what the gutter's hunks are against: the index (staged), or HEAD" })
kawoosh.setting("vcs.main", { type = "string", doc = "the branch `vcs diff main` (`<leader>hm`) reads the working tree against (`main`)" })
kawoosh.setting("vcs.worktrees", { type = "string", doc = "where `vcs worktree add NAME` makes a worktree, under the root (`.worktrees`)" })

local function enabled() return kawoosh.opt("vcs.enabled") ~= false end
local function order()
  local o = kawoosh.opt("vcs.backends")
  if type(o) ~= "table" or #o == 0 then o = { "git", "fossil" } end
  return o
end
local function main_branch()
  local m = kawoosh.opt("vcs.main")
  return type(m) == "string" and m ~= "" and m or "main"
end

-- ------------------------------------------------------------ helpers

local function lines_of(text)
  local out = {}
  for l in (text .. "\n"):gmatch("([^\n]*)\n") do out[#out + 1] = l end
  if out[#out] == "" and text:sub(-1) == "\n" then out[#out] = nil end
  if #out == 1 and out[1] == "" and text == "" then out = {} end
  return out
end

-- A text of the file at `path` that is not its buffer's text now — a
-- base, a revision — as a list shows its lines: what the file's mask
-- rules hide drawn as `••••••••`, every line kept, so a hunk's line
-- numbers still index it (docs/design/secrets.md Decision 9).
local function shown_lines_of(text, path)
  if not path then return lines_of(text) end
  return lines_of(kawoosh.secrets.mask_text(text, path))
end

-- The lines a hunk took away, as a list shows them: from `shown` (the
-- old text's lines through `shown_lines_of`) when it is there, else
-- the hunk's lines masked together by the rules of the file at `path`
-- as a part of its text — one that may start inside a value a rule
-- masks over lines (a `.env`'s quoted value opened above the hunk).
local function old_shown(h, shown, path)
  local part
  if not shown and path and #h.old > 0 then
    part = lines_of(kawoosh.secrets.mask_text(table.concat(h.old, "\n") .. "\n", path, { part = true }))
  end
  local out = {}
  for k, l in ipairs(h.old) do
    out[k] = shown and shown[h.old_line + k - 1] or (part and part[k]) or l
  end
  return out
end

-- vcs.shown_patch(text, root): a patch a backend printed (`git show`,
-- `fossil diff`), its paths from `root`, as a list shows it: each file's section masked by the rules of the file its headers
-- name (`diff --git`, `diff --cc`, `Index:`, then `+++`, or `---` for a
-- file deleted). A section's sides are read whole — its old side the
-- context and `-` lines of all its hunks in order, its new side the
-- context and `+` — so a block (a `pem` key) is found across its lines;
-- each line takes its side's masked line, a context line whichever side
-- masked it. A hunk's lines are counted by its `@@` header, so a line
-- taken away that reads `--- …` is the hunk's, not a header; a merge's
-- combined diff (`@@@`, a column per parent) counts the same way. What
-- is no hunk's (the message, the stat, the headers) is kept.
---@param text string the patch as printed
---@param root string the directory its paths are from
---@param texts? { old: table<string, string>, new: table<string, string> } each side's file whole, by its path from `root`
---@return string
function vcs.shown_patch(text, root, texts)
  local lines = lines_of(text)
  -- The section's files: every path its headers name, old and new — a
  -- renamed `prod.env` is masked by its rules as by the new name's.
  local paths, prefixed = {}, false
  -- The section's `---` and `+++` files, which `texts` has whole.
  local old_name, new_name
  local body, old, new = {}, {}, {}
  -- Where each hunk's lines start in `old` and `new`.
  local old_at, new_at = {}, {}
  -- `text` masked by the rules of every file the section names, or by
  -- the rules that apply anywhere when it names none; `opts` theirs.
  local function mask(text, opts)
    if #paths == 0 then return kawoosh.secrets.mask_text(text, nil, opts) end
    for _, p in ipairs(paths) do text = kawoosh.secrets.mask_text(text, fs.join(root, p), opts) end
    return text
  end
  local function flush()
    if #body == 0 then
      old_at, new_at = {}, {}
      return
    end
    -- A side read whole, so a block is found across its hunks; and each
    -- hunk read as a part of the file, which may start inside a value
    -- opened above it (a `.env`'s quoted one): a line the whole side
    -- left as it is takes what its hunk's part says.
    local function masked(side, at)
      if #side == 0 then return {} end
      local whole = lines_of(mask(table.concat(side, "\n") .. "\n"))
      for h, from in ipairs(at) do
        local to = (at[h + 1] or (#side + 1)) - 1
        if to >= from then
          local part = lines_of(mask(table.concat(side, "\n", from, to) .. "\n", { part = true }))
          for k = from, to do
            if whole[k] == side[k] then whole[k] = part[k - from + 1] or whole[k] end
          end
        end
      end
      return whole
    end
    local o, n = masked(old, old_at), masked(new, new_at)
    -- A side whose file is at hand whole is masked by its line in it,
    -- as the file's pane would (a hunk inside a value opened above it);
    -- a line that is not the file's there keeps the side's own.
    local function whole(by, name)
      local w = texts and name and texts[by] and texts[by][name]
      if not w then return nil end
      return { raw = lines_of(w), shown = lines_of(kawoosh.secrets.mask_text(w, fs.join(root, name))) }
    end
    local wo, wn = whole("old", old_name), whole("new", new_name)
    local function at(w, no, raw)
      if w and no and w.raw[no] == raw then return w.shown[no] end
    end
    for _, b in ipairs(body) do
      local raw = lines[b.at]:sub(b.cols + 1)
      local m = at(wn, b.newno, raw) or at(wo, b.oldno, raw)
      if not m then
        m = b.new and n[b.new] or nil
        if b.old and (m == nil or m == raw) then m = o[b.old] or m end
      end
      -- A line its side lost (never: `mask_text` keeps every line) is
      -- masked alone rather than drawn as printed.
      lines[b.at] = lines[b.at]:sub(1, b.cols) .. (m or mask(raw))
    end
    body, old, new = {}, {}, {}
    old_at, new_at = {}, {}
  end
  -- A path git C-quoted (`"we\"ird.env"`: a `"`, a `\`, a control
  -- character in it, whatever `core.quotePath`) as it is spelled.
  local escapes = { n = "\n", t = "\t", r = "\r", a = "\a", b = "\b", f = "\f", v = "\v" }
  local function unquoted(p)
    local q = p:match('^"(.*)"$')
    if not q then return p end
    local out, i = {}, 1
    while i <= #q do
      local c = q:sub(i, i)
      if c == "\\" then
        local oct = q:match("^%d%d%d", i + 1)
        if oct then
          out[#out + 1] = string.char(tonumber(oct, 8))
          i = i + 4
        else
          local e = q:sub(i + 1, i + 1)
          out[#out + 1] = escapes[e] or e
          i = i + 2
        end
      else
        out[#out + 1] = c
        i = i + 1
      end
    end
    return table.concat(out)
  end
  -- A header's path: unquoted, git's `a/`/`b/` taken off (`strip`
  -- false for `rename from`, which has none), fossil's as it is; a tab
  -- and what follows (a date) is no part of it.
  local function named(p, strip)
    p = unquoted((p:gsub("\t.*$", "")))
    if prefixed and strip ~= false then p = p:gsub("^[ab]/", "") end
    return p
  end
  local function add(p, strip)
    if not p or p == "/dev/null" then return end
    p = named(p, strip)
    for _, q in ipairs(paths) do if q == p then return end end
    paths[#paths + 1] = p
  end
  local i = 1
  while i <= #lines do
    local l = lines[i]
    local ats, counts = l:match("^(@@+) ([^@]+) @@+")
    if ats then
      -- `@@ -a,b +c,d @@`: one count per parent, the new side's last.
      local cols = #ats - 1
      local left = {}
      for c in counts:gmatch("[-+]%d+,?(%d*)") do left[#left + 1] = c == "" and 1 or tonumber(c) end
      if #left ~= cols + 1 then
        i = i + 1
      else
        local function any() for _, c in ipairs(left) do if c > 0 then return true end end end
        old_at[#old_at + 1], new_at[#new_at + 1] = #old + 1, #new + 1
        -- Where the hunk starts in each side's file, a two-way diff's.
        local oln = cols == 1 and tonumber(counts:match("^%-(%d+)")) or nil
        local nln = cols == 1 and tonumber(counts:match("%+(%d+)")) or nil
        i = i + 1
        while i <= #lines and any() do
          local b = lines[i]
          if b:sub(1, 1) == "\\" then
            i = i + 1
          else
            local marks = b:sub(1, cols)
            local in_old, in_new = marks:find("[^+]") ~= nil, not marks:find("-", 1, true)
            for p = 1, cols do
              if marks:sub(p, p) ~= "+" then left[p] = left[p] - 1 end
            end
            if in_new then left[cols + 1] = left[cols + 1] - 1 end
            local raw = b:sub(cols + 1)
            local entry = { at = i, cols = cols }
            if in_old then
              old[#old + 1] = raw; entry.old = #old
              if oln then entry.oldno = oln; oln = oln + 1 end
            end
            if in_new then
              new[#new + 1] = raw; entry.new = #new
              if nln then entry.newno = nln; nln = nln + 1 end
            end
            body[#body + 1] = entry
            i = i + 1
          end
        end
      end
    else
      local git_path = l:match("^diff %-%-git %S+ (.+)$")
      local cc_path = l:match("^diff %-%-cc (.+)$") or l:match("^diff %-%-combined (.+)$")
      local index_path = l:match("^Index: (.+)$")
      local moved = l:match("^rename from (.+)$") or l:match("^rename to (.+)$")
        or l:match("^copy from (.+)$") or l:match("^copy to (.+)$")
      if git_path or cc_path or index_path then
        flush()
        paths = {}
        old_name, new_name = nil, nil
        -- git's headers carry `a/` and `b/` (`git.show` asks for them),
        -- a combined diff's `---` `+++` too; fossil's none.
        prefixed = (git_path or cc_path) ~= nil
        if git_path then add(git_path) else add(cc_path or index_path, false) end
      elseif moved then
        add(moved, false)
      elseif l:match("^%-%-%- ") and lines[i + 1] and lines[i + 1]:match("^%+%+%+ ") then
        add(l:sub(5))
        add(lines[i + 1]:sub(5))
        local o, n = l:sub(5), lines[i + 1]:sub(5)
        old_name = o ~= "/dev/null" and named(o) or nil
        new_name = n ~= "/dev/null" and named(n) or nil
        i = i + 1
      end
      i = i + 1
    end
  end
  flush()
  return table.concat(lines, "\n") .. (text:sub(-1) == "\n" and "\n" or "")
end

local function line_count(text)
  if text == "" then return 0 end
  local n = select(2, text:gsub("\n", ""))
  if text:sub(-1) ~= "\n" then n = n + 1 end
  return n
end

local function trim(s) return (s:gsub("^%s+", ""):gsub("%s+$", "")) end

-- `3d`, `2w`, `5mo`, `2y`, `now`: how long ago `time` was.
---@param time integer|string? seconds since the epoch
---@return string
function vcs.ago(time)
  local d = os.time() - (tonumber(time) or 0)
  if d < 60 then return "now" end
  if d < 3600 then return math.floor(d / 60) .. "m" end
  if d < 86400 then return math.floor(d / 3600) .. "h" end
  if d < 86400 * 14 then return math.floor(d / 86400) .. "d" end
  if d < 86400 * 60 then return math.floor(d / (86400 * 7)) .. "w" end
  if d < 86400 * 365 then return math.floor(d / (86400 * 30)) .. "mo" end
  return math.floor(d / (86400 * 365)) .. "y"
end

-- The program and its arguments run in `cwd`, `done(text, code, err)`
-- with stdout whole and stderr's lines — where a program says why it
-- failed.
local function run(argv, cwd, done, stdin)
  local err = {}
  kawoosh.spawn(argv, {
    quiet = true,
    cwd = cwd,
    stdin = stdin,
    on_stderr = function(lines)
      for _, l in ipairs(lines) do err[#err + 1] = l end
    end,
    on_done = function(text, code) done(text, code, table.concat(err, "\n")) end,
  })
end

-- Why a program failed, for the message line: its `error:` and
-- `fatal:` lines when it wrote any — git's, not its advice under them —
-- else what it wrote on stderr, else on stdout, else `fallback`.
local function failure(err, out, fallback)
  local said, all = {}, {}
  for line in ((err or "") .. "\n"):gmatch("([^\n]*)\n") do
    local l = trim(line)
    if l ~= "" then
      all[#all + 1] = l
      if l:match("^error:") or l:match("^fatal:") then said[#said + 1] = l end
    end
  end
  if #said > 0 then return table.concat(said, "; ") end
  if #all > 0 then return table.concat(all, "; ") end
  out = trim(out or "")
  return out ~= "" and out or fallback
end

-- Paths in `\`: the platform's own separator, as `fs.join` writes it.
local windows = fs.join("a", "b") == "a\\b"

-- Whether `path` is under directory `root` — on Windows as its file
-- system names them, `/` or `\`, in any case: a root git spelled from
-- the disk holds a buffer's path typed in capitals.
local function is_under(path, root)
  if windows then
    path, root = path:gsub("/", "\\"):lower(), root:gsub("/", "\\"):lower()
  end
  local sep = windows and "\\" or "/"
  if root:sub(-1) ~= sep then root = root .. sep end
  return path:sub(1, #root) == root
end

local function has_buffer(h)
  return h ~= nil and pcall(kawoosh.buf.name, h)
end

-- Every buffer with a file, a review's too: the files its excerpts are
-- of (`borrowed`, not listed) have a base for their signs, `]h` and
-- `hunk stage` as an open file does.
local function file_buffers()
  return kawoosh.buf.list { borrowed = true }
end

-- The buffer holding `path`, if one does.
local function buffer_of(path)
  for _, h in ipairs(file_buffers()) do
    if kawoosh.buf.path(h) == path then return h end
  end
end

-- ------------------------------------------------------------ registry

-- vcs.register(name, backend): a backend by name; the same name
-- replaces one.
---@param name string
---@param backend kawoosh.vcs.Backend
---@return nil
function vcs.register(name, backend)
  vcs.backends[name] = backend
end

-- Which backend owns a directory, once probed: by directory, `false`
-- for none; the probes in flight with who waits on them.
local roots, probing = {}, {}
-- What each root's `head` last said, by root.
local heads = {}
-- The buffers whose base is current, by handle: not asked again on
-- every focus, only when the repository moved.
local fetched = {}
-- A base fetched for a review, waiting for the file's buffer to exist.
local pending_bases = {}
-- The buffers with the blame column on.
local blamed = {}

-- The backends by root, as settled for any directory under it.
local by_root = {}

-- Listing status is kept while it is read again. A refill can paint its
-- previous answer immediately; concurrent refills share one backend ask.
-- Only the newest generation may publish, including when a watch fires
-- during the ask. This is separate from a backend's ordinary status API.
local listing_status = {}

---@param dir string the directory whose colours are requested
---@param done fun(files: kawoosh.vcs.File[]) receives the cached and then refreshed files
---@return nil
function vcs.listing_status(dir, done)
  local c = listing_status[dir]
  if not c then
    local count, remove = 0, nil
    for d, old in pairs(listing_status) do
      count = count + 1
      if not old.busy and (not remove or old.used < listing_status[remove].used) then remove = d end
    end
    if count >= 64 and remove then listing_status[remove] = nil end
    c = { generation = 0 }
    listing_status[dir] = c
  end
  c.used = os.clock()
  c.done = done
  if c.files then done(c.files) end
  if c.busy then return end
  if c.reprobe then roots[dir] = nil; c.reprobe = nil end
  c.busy = true
  local generation = c.generation
  vcs.root(dir, function(r)
    local function answer(files)
      c.busy = false
      if generation ~= c.generation then return vcs.listing_status(dir, c.done) end
      -- A failed read leaves the previous answer visible.
      if files then
        c.files = files
        c.done(files)
      end
    end
    if not r or not r.backend.status then return answer({}) end
    c.root = r.root
    local ok = pcall(r.backend.status, r.root, answer, { under = dir, untracked = "normal" })
    if not ok then answer(nil) end
  end)
end

-- Keep the old answer, but reject an in-flight answer from before the
-- change. `probe` is for repository/ignore markers: a repository may
-- have appeared or disappeared since the directory was first visited.
---@param dir string the directory whose status changed
---@param probe? boolean reprobe repository ownership and administrative paths
---@return nil
function vcs.listing_changed(dir, probe)
  local c = listing_status[dir]
  if not c then return end
  c.generation = c.generation + 1
  if probe then c.reprobe = true end
  if c.done then vcs.listing_status(dir, c.done) end
end

local function listings_moved(root)
  for dir, c in pairs(listing_status) do
    if c.root == root then vcs.listing_changed(dir, true) end
  end
end

local function settle(dir, v)
  roots[dir] = v
  if v then by_root[v.root] = v end
  local waiting = probing[dir] or {}
  probing[dir] = nil
  if v and v.backend.watch and not v.watched then
    v.watched = true
    local ok, paths = pcall(v.backend.watch, v.root)
    if ok and type(paths) == "table" then
      -- `{ head =, index = }`: the index's paths alone moving is the
      -- index moved (Decision 13); a plain list is the repository.
      local all, index = {}, {}
      for _, p in ipairs(paths) do all[#all + 1] = p end
      for _, p in ipairs(paths.head or {}) do all[#all + 1] = p end
      for _, p in ipairs(paths.index or {}) do
        all[#all + 1] = p
        index[p] = true
      end
      if #all > 0 then
        fs.watch("vcs:" .. v.root, all, function(changed)
          for _, p in ipairs(changed or {}) do
            if not index[p] then return vcs.moved(v.root) end
          end
          vcs.index_moved(v.root)
        end)
      end
    end
  end
  for _, cb in ipairs(waiting) do
    local ok, err = pcall(cb, v or nil)
    if not ok then kawoosh.echo("vcs: " .. tostring(err)) end
  end
end

-- vcs.root(dir, done): `done(r)` with `{ name =, root =, backend = }`
-- for the backend that owns `dir`, or `done(nil)` — the backends
-- asked in `vcs.backends`' order, once per directory.
---@param dir string
---@param done fun(r: kawoosh.vcs.Root?)
---@return nil
function vcs.root(dir, done)
  local hit = roots[dir]
  if hit ~= nil then return done(hit or nil) end
  if probing[dir] then
    probing[dir][#probing[dir] + 1] = done
    return
  end
  probing[dir] = { done }
  local names, i = order(), 0
  local function try()
    i = i + 1
    local name = names[i]
    if not name then return settle(dir, false) end
    local b = vcs.backends[name]
    if not b or not b.probe then return try() end
    local ok, err = pcall(b.probe, dir, function(root)
      if root then
        settle(dir, { name = name, root = root, backend = b })
      else
        try()
      end
    end)
    if not ok then
      kawoosh.echo("vcs " .. name .. ": " .. tostring(err))
      try()
    end
  end
  try()
end

-- vcs.of(dir): the backend and root of `dir` as probed already —
-- `{ name =, root =, backend = }` — or nil (asked, if not yet).
---@param dir string
---@return kawoosh.vcs.Root?
function vcs.of(dir)
  local hit = roots[dir]
  if hit == nil then vcs.root(dir, function() end) end
  return hit or nil
end

-- vcs.head(root, done): `done(head)` with the backend's `{ branch =,
-- rev = }` for `root`, as last read.
-- A head that could not be read stays unread (`false`) until the
-- repository moves: asked again at every frame, a failure was a spawn a
-- frame (a host's root spelled as a local path: 500 in three seconds).
-- Asked while a read is under way, the asker waits for that read; the
-- repository moving meanwhile (`again`) reads once more before they
-- are answered, the read under way perhaps from before the move.
local heads_waiting, heads_again = {}, {}
local function read_head(r, done, again)
  local waiting = heads_waiting[r.root]
  if waiting then
    waiting[#waiting + 1] = done
    if again then heads_again[r.root] = true end
    return
  end
  heads_waiting[r.root] = { done }
  local function ask()
    heads_again[r.root] = nil
    r.backend.head(r.root, function(head)
      if heads_again[r.root] then return ask() end
      heads[r.root] = head or false
      local all = heads_waiting[r.root] or {}
      heads_waiting[r.root] = nil
      for _, cb in ipairs(all) do cb(head) end
    end)
  end
  ask()
end

-- vcs.head(r, done): `done(head)` with the head of `r` (a root as
-- `vcs.root` answers it), as last read — see `read_head` above.
---@param r kawoosh.vcs.Root
---@param done fun(head: kawoosh.vcs.Head?)
---@return nil
function vcs.head(r, done)
  local h = heads[r.root]
  if h ~= nil and not heads_waiting[r.root] then return done(h or nil) end
  if not r.backend.head then return done(nil) end
  read_head(r, done)
end

-- What each buffer's file was in the index when last looked at (the
-- backend's `index_ids`), by handle; and the roots whose index is being
-- looked at, `"again"` when it moved meanwhile.
local index_ids, index_checking = {}, {}

-- vcs.moved(root): the repository at `root` changed (a commit, a
-- checkout): its head is read again — the one read before kept on the
-- line until the new one comes, rather than the branch blinking out —
-- and every buffer under it with a base is given its base again.
---@param root string
---@return nil
function vcs.moved(root)
  listings_moved(root)
  local r = by_root[root]
  if r and r.backend.head then
    read_head(r, function() end, true)
  else
    heads[root] = nil
  end
  for _, h in ipairs(file_buffers()) do
    local p = kawoosh.buf.path(h)
    if p and is_under(p, root) then
      fetched[h] = nil
      if kawoosh.buf.base_label(h) or h == kawoosh.buf.current() then vcs.refresh(h) end
      if blamed[h] then vcs.blame_on(h) end
    end
  end
end

-- vcs.index_moved(root): only the index at `root` was written — a
-- `git add`, or `git status` refreshing its stat data, which lazygit
-- does as often as it draws (Decision 13). The head stands; a base
-- against HEAD (`vcs.base = "head"`) stands; a base against the index
-- is read again only for the files whose entry moved, asked of the
-- backend in one go (`index_ids`) — without that, every one, as
-- `vcs.moved` does. One look at a time per root: moved while one is
-- under way, it looks once more after.
---@param root string
---@return nil
function vcs.index_moved(root)
  listings_moved(root)
  if kawoosh.opt("vcs.base") == "head" or not enabled() then return end
  if index_checking[root] then
    index_checking[root] = "again"
    return
  end
  local under, paths = {}, {}
  for _, h in ipairs(file_buffers()) do
    local p = kawoosh.buf.path(h)
    if p and is_under(p, root) then
      if kawoosh.buf.base_label(h) or h == kawoosh.buf.current() then
        under[#under + 1] = { h = h, path = p }
        paths[#paths + 1] = p
      else
        fetched[h] = nil
      end
    end
  end
  if #under == 0 then return end
  local r = by_root[root]
  local function refresh_all()
    for _, u in ipairs(under) do vcs.refresh(u.h) end
  end
  if not (r and r.backend.index_ids) then return refresh_all() end
  index_checking[root] = true
  local ok = pcall(r.backend.index_ids, root, paths, function(ids)
    local again = index_checking[root] == "again"
    index_checking[root] = nil
    if not ids then
      refresh_all()
    else
      for _, u in ipairs(under) do
        -- None for a path the backend could not ask about: read again.
        local id = ids[u.path]
        if (id == nil or index_ids[u.h] ~= id) and has_buffer(u.h) then
          index_ids[u.h] = id
          vcs.refresh(u.h)
        end
      end
    end
    if again then vcs.index_moved(root) end
  end)
  if not ok then
    index_checking[root] = nil
    refresh_all()
  end
end

-- The directory the focused buffer's file is in, else the working one.
local function here()
  local h = kawoosh.buf.current()
  local p = h and kawoosh.buf.path(h)
  return p and fs.parent(p) or fs.cwd()
end

-- `done(r)` with the root of the focused buffer's directory, or the
-- working directory's; a message when there is none.
local function with_root(done)
  vcs.root(here(), function(r)
    if not r then return kawoosh.echo("no version control here") end
    done(r)
  end)
end

-- Whether backend `r` can do `what`; says so when it cannot.
local function can(r, what)
  if r.backend[what] then return true end
  kawoosh.echo(r.name .. " here has no " .. what)
  return false
end

-- ------------------------------------------------------------ bases

-- vcs.refresh(buffer): the buffer's base given by its backend — the
-- file as the index (or HEAD, `vcs.base`) has it — or taken away.
-- Under the index, when the backend can stage, HEAD's text comes with
-- it as the base's own (Decision 12): what differs between the two is
-- staged. A file HEAD has not got reads as empty there — all of it
-- staged.
-- `holder()` is the buffer the base goes to once the backend answers:
-- the one asked for, or — for a review's file not open — the one the
-- review made for it since.
-- The newest ask for each path's base, by number: an answer to an older
-- one is not put over it. The index written twice while staging asks
-- twice, and the two answers come back in either order — the older
-- one last left the gutter a step behind.
local asked = {}

local function fetch_base(path, holder)
  if not enabled() then return end
  local mine = (asked[path] or 0) + 1
  asked[path] = mine
  vcs.root(fs.parent(path), function(r)
    if not r or not r.backend.base then return end
    local rev = kawoosh.opt("vcs.base") == "head" and "HEAD" or nil
    local staging = rev == nil and r.backend.stage ~= nil
    local text, head, left = nil, nil, staging and 2 or 1
    local function give()
      left = left - 1
      if left > 0 or asked[path] ~= mine then return end
      local h = holder()
      if not has_buffer(h) or kawoosh.buf.path(h) ~= path then return end
      fetched[h] = true
      if text then
        kawoosh.buf.base(text, rev or "index", h, staging and { head = head or "" } or nil)
      else
        kawoosh.buf.base(false, nil, h)
      end
    end
    r.backend.base(r.root, path, rev, function(t)
      text = t
      give()
    end)
    if staging then
      r.backend.base(r.root, path, "HEAD", function(t)
        head = t
        give()
      end)
    end
  end)
end

-- vcs.refresh(buffer): the buffer's base asked of its backend again
-- — see `fetch_base` above.
---@param h integer the buffer
---@return nil
function vcs.refresh(h)
  if not enabled() or not has_buffer(h) then return end
  local path = kawoosh.buf.path(h)
  if not path then return end
  fetched[h] = true
  fetch_base(path, function() return h end)
end

-- A base a review fetched, put on the file's buffer once there is one.
local function apply_pending()
  if next(pending_bases) == nil then return end
  for _, h in ipairs(file_buffers()) do
    local p = kawoosh.buf.path(h)
    local b = p and pending_bases[p]
    if b then
      kawoosh.buf.base(b.text, b.label, h)
      fetched[h] = true
      pending_bases[p] = nil
    end
  end
end

kawoosh.on_focus(function(h)
  apply_pending()
  if not fetched[h] then vcs.refresh(h) end
end)
kawoosh.on_write(function(_, h)
  vcs.refresh(h)
  if blamed[h] then vcs.blame_on(h) end
end)
kawoosh.on_settings(function()
  if not enabled() then
    for h in pairs(fetched) do
      if has_buffer(h) then kawoosh.buf.base(false, nil, h) end
    end
    fetched = {}
  end
end)

-- `hunk stage` and `hunk unstage` (Decision 12): the editor made the
-- patch against the buffer's base; the backend's `stage` applies it to
-- the index, and the base is read again — the hunk gone from the
-- gutter, or back in it. A base that is not the index (`vcs.base =
-- "head"`, a review's merge base) is no index to patch.
kawoosh.on_stage(function(path, patch, o)
  local verb = o.unstage and "unstage" or "stage"
  if o.label ~= "index" then
    return kawoosh.echo(verb .. ": this buffer is read against " .. tostring(o.label)
      .. ", not the index (`:vcs refresh` reads it against the index again)")
  end
  vcs.root(fs.parent(path), function(r)
    if not r then return kawoosh.echo("no version control here") end
    if not can(r, "stage") then return end
    r.backend.stage(r.root, path, patch, function(ok, why)
      if not ok then
        return kawoosh.echo(verb .. ": " .. ((why and why ~= "") and tostring(why) or "failed"))
      end
      kawoosh.echo(o.count .. " hunk" .. (o.count == 1 and "" or "s") .. " " .. verb .. "d")
      vcs.refresh(o.buffer)
    end)
  end)
end)

-- ------------------------------------------------------------ the status line

-- ` main +3 ~1 −2`: the branch of the focused buffer's repository, and
-- the buffer's hunks counted.
kawoosh.status("vcs", function()
  if not enabled() then return nil end
  local r = vcs.of(here())
  if not r then return nil end
  local head = heads[r.root]
  if head == nil then vcs.head(r, function() end) end
  local parts = {}
  if head then
    parts[#parts + 1] = { text = " " .. (head.branch or (head.rev or ""):sub(1, 8)), color = "dim" }
  end
  local h = kawoosh.buf.current()
  local n = h and kawoosh.buf.hunk_counts(h)
  if n then
    if n.added > 0 then parts[#parts + 1] = { text = " +" .. n.added, color = "ok" } end
    if n.modified > 0 then parts[#parts + 1] = { text = " ~" .. n.modified, color = "warning" } end
    if n.deleted > 0 then parts[#parts + 1] = { text = " −" .. n.deleted, color = "danger" } end
  end
  return #parts > 0 and parts or nil
end, { place = "statusline", order = 5 })

-- ------------------------------------------------------------ the review

-- Floored: a setting of 2.5 is two lines, not an error where the
-- parts take whole lines.
local function context() return math.max(math.floor(tonumber(kawoosh.opt("places.context")) or 2), 0) end

-- The parts of a review (docs/design/vcs.md Decision 6): a header per
-- file, then each hunk — the base's lines it took out as a gap in the
-- `deleted` colour, its new lines with the context around them, runs
-- that meet made one, `⋯` between those that do not. A file is
-- `{ rel =, hunks =, lines =, path = | name = }`.
---@param files kawoosh.vcs.ReviewFile[]
---@return kawoosh.MultiPart[] parts # `kawoosh.multibuffer`'s
function vcs.layout(files)
  local c = context()
  local parts = {}
  local function src(f, from, to)
    if f.name then return { name = f.name, from = from, to = to } end
    return { path = f.path, from = from, to = to }
  end
  for fi, f in ipairs(files) do
    local add, del = 0, 0
    for _, h in ipairs(f.hunks) do
      add = add + (h.end_line - h.line)
      del = del + #h.old
    end
    parts[#parts + 1] = (fi > 1 and "\n" or "") .. f.rel .. "  +" .. add .. " −" .. del .. "\n"
    local runs = {}
    for _, h in ipairs(f.hunks) do
      local a = math.max(1, h.line - c)
      local z = math.min(f.lines, h.end_line - 1 + c)
      local last = runs[#runs]
      if last and a <= last.to + 1 then
        last.to = math.max(last.to, z)
        last.hunks[#last.hunks + 1] = h
      else
        runs[#runs + 1] = { from = a, to = z, hunks = { h } }
      end
    end
    for ri, r in ipairs(runs) do
      if ri > 1 then parts[#parts + 1] = "⋯\n" end
      local at = r.from
      for _, h in ipairs(r.hunks) do
        -- The excerpt is cut only where a gap goes: an addition has
        -- nothing to show but its lines, which the run shows anyway.
        if #h.old > 0 then
          if h.line > at and h.line - 1 <= f.lines then parts[#parts + 1] = src(f, at, h.line - 1) end
          -- The base's lines are a gap, the caller's text: masked
          -- here, as the excerpts are by their buffers' masks.
          local old = old_shown(h, f.old_shown, f.about or f.path)
          parts[#parts + 1] = { text = table.concat(old, "\n") .. "\n", color = "deleted" }
          at = math.max(at, h.line)
        end
      end
      if at <= r.to then parts[#parts + 1] = src(f, at, r.to) end
    end
  end
  return parts
end

local REVIEWS = {}

-- `unopened`: the review's files no buffer held, given their bases
-- once the review has made buffers for them.
local function open_review(name, files, what, unopened)
  table.sort(files, function(a, b) return a.rel < b.rel end)
  local kept = {}
  for _, f in ipairs(files) do
    if #f.hunks > 0 then kept[#kept + 1] = f end
  end
  if #kept == 0 then return kawoosh.echo("nothing changed against " .. what) end
  local add, del = 0, 0
  for _, f in ipairs(kept) do
    for _, h in ipairs(f.hunks) do
      add = add + (h.end_line - h.line)
      del = del + #h.old
    end
  end
  -- Beside the pane it was asked from, as a list is (lists.md
  -- Decision 3): `q` closes it back to the file.
  kawoosh.multibuffer(name, vcs.layout(kept), { line = 2, beside = true })
  if not REVIEWS[name] then
    REVIEWS[name] = true
    kawoosh.map("n", "q", "close", { buffer = name })
  end
  apply_pending()
  -- Asked after the review is made: the answer lands in its buffer.
  for _, path in ipairs(unopened or {}) do
    fetch_base(path, function() return buffer_of(path) end)
  end
  kawoosh.echo(#kept .. " file" .. (#kept == 1 and "" or "s") .. " against " .. what .. ": +" .. add .. " −" .. del
    .. " — <CR> opens one, ]h walks the hunks, q closes")
end

-- The working tree read against `rev` (nil: the index or HEAD, as
-- `vcs.base` says) for `files` (`{ path =, state = }`): each file's
-- base fetched, the text the buffer's when one is modified, else the
-- file's, and the review opened.
local function worktree_review(r, files, rev, what, name)
  local out, left, unopened = {}, #files, {}
  if left == 0 then return kawoosh.echo("nothing changed against " .. what) end
  local label = rev or (kawoosh.opt("vcs.base") == "head" and "HEAD" or "index")
  local function one(f)
    local function finish(base)
      base = base or ""
      local h = buffer_of(f.path)
      local text
      if h and kawoosh.buf.modified(h) then
        text = kawoosh.buf.text(h)
      elseif fs.is_file(f.path) then
        text = fs.read(f.path) or ""
      else
        text = ""
      end
      local rel = fs.relative(f.path, r.root) or f.path
      out[#out + 1] = { rel = rel, path = f.path, hunks = kawoosh.diff(base, text), lines = line_count(text),
                        old_shown = shown_lines_of(base, f.path) }
      if not rev then
        -- The buffer's own base, which `vcs.refresh` gives with what
        -- is staged under it; a file not open gets it in the buffer
        -- the review makes for it, so `]h` and `hunk stage` work there
        -- (Decision 12).
        if h then
          vcs.refresh(h)
        elseif fs.is_file(f.path) then
          unopened[#unopened + 1] = f.path
        end
      elseif h then
        kawoosh.buf.base(base, label, h)
        fetched[h] = true
      elseif fs.is_file(f.path) then
        pending_bases[f.path] = { text = base, label = label }
      end
      left = left - 1
      if left == 0 then open_review(name, out, what, unopened) end
    end
    if f.state == "untracked" then return finish("") end
    r.backend.base(r.root, f.path, rev, function(text) finish(text) end)
  end
  for _, f in ipairs(files) do one(f) end
end

-- Two revisions read against each other: `to`'s text of each changed
-- file in a read-only scratch (`vcs:REV:path`, coloured as the file
-- is), `from`'s its base.
local function revision_review(r, files, from, to, name)
  local out, left = {}, #files
  local what = from .. ".." .. to
  if left == 0 then return kawoosh.echo("nothing changed between " .. what) end
  for _, f in ipairs(files) do
    r.backend.base(r.root, f.path, from, function(old)
      r.backend.base(r.root, f.path, to, function(new)
        old, new = old or "", new or ""
        local rel = fs.relative(f.path, r.root) or f.path
        local scratch = "vcs:" .. to .. ":" .. rel
        kawoosh.buf.open_scratch { name = scratch, text = new, read_only = true, about = f.path, show = false }
        kawoosh.buf.base(old, from, scratch)
        out[#out + 1] = { rel = rel, name = scratch, about = f.path, hunks = kawoosh.diff(old, new),
                          lines = line_count(new), old_shown = shown_lines_of(old, f.path) }
        left = left - 1
        if left == 0 then open_review(name, out, what) end
      end)
    end)
  end
end

-- vcs.review(from, to): `vcs diff`'s work — bare, the working tree
-- against the base; `from` alone, the working tree against where
-- `from` and HEAD parted (the user's "this branch against main");
-- both, two revisions.
---@param from? string a revision; nil the working tree against the base
---@param to? string a second revision
---@return nil
function vcs.review(from, to)
  with_root(function(r)
    if from == nil then
      if not can(r, "status") or not can(r, "base") then return end
      r.backend.status(r.root, function(files)
        local changed = {}
        for _, f in ipairs(files or {}) do
          if f.state ~= "ignored" then changed[#changed + 1] = f end
        end
        worktree_review(r, changed, nil, kawoosh.opt("vcs.base") == "head" and "HEAD" or "the index", "*vcs diff*")
      end)
    elseif to == nil then
      if not can(r, "merge_base") or not can(r, "changed") or not can(r, "base") then return end
      r.backend.merge_base(r.root, from, "HEAD", function(mb)
        if not mb then return kawoosh.echo("no merge base of " .. from .. " and HEAD") end
        r.backend.changed(r.root, mb, nil, function(files)
          worktree_review(r, files or {}, mb, from, "*vcs diff " .. from .. "*")
        end)
      end)
    else
      if not can(r, "changed") or not can(r, "base") then return end
      r.backend.changed(r.root, from, to, function(files)
        revision_review(r, files or {}, from, to, "*vcs diff " .. from .. ".." .. to .. "*")
      end)
    end
  end)
end

-- ------------------------------------------------------------ blame

local function blame_label(row)
  if row.rev:match("^0+$") or row.author == "Not Committed Yet" then return "not committed" end
  local who = row.author or "?"
  -- Lua's length and substring count bytes; cut only between UTF-8 characters.
  if utf8.len(who) > 14 then who = who:sub(1, utf8.offset(who, 14) - 1) .. "…" end
  return who .. " · " .. vcs.ago(row.time)
end

-- vcs.blame_on(buffer): the column on, from the backend's blame of the
-- buffer's text as it is.
---@param h integer the buffer
---@return nil
function vcs.blame_on(h)
  local path = kawoosh.buf.path(h)
  if not path then return kawoosh.echo("not a file") end
  vcs.root(fs.parent(path), function(r)
    if not r then return kawoosh.echo("no version control here") end
    if not can(r, "blame") then return end
    blamed[h] = true
    r.backend.blame(r.root, path, kawoosh.buf.text(h), function(rows, why)
      if not blamed[h] or not has_buffer(h) then return end
      if not rows then
        blamed[h] = nil
        return kawoosh.echo("blame: " .. tostring(why or "nothing"))
      end
      local out = {}
      for _, row in ipairs(rows) do
        out[#out + 1] = { line = row.line, count = row.count, label = blame_label(row), rev = row.rev,
                          summary = row.summary or "" }
      end
      kawoosh.buf.blame(out, h)
    end)
  end)
end

-- vcs.blame_off(buffer): the column off.
---@param h integer the buffer
---@return nil
function vcs.blame_off(h)
  blamed[h] = nil
  kawoosh.buf.blame(false, h)
end

-- ------------------------------------------------------------ show, log

local SHOWN = {}

-- The `*show REV*` buffer of `text`, `r`'s commit `rev` as `git show`
-- printed it, its spanning files' sides `texts`.
---@param rev string
---@param text string
---@param r table
---@param texts table
---@return nil
local function show_text(rev, text, r, texts)
  local name = "*show " .. rev:sub(1, 10) .. "*"
  -- In a split beside, unless it is on show already: `q` closes it
  -- back to where the keys were.
  local open = false
  for _, h in ipairs(kawoosh.buf.list()) do
    if kawoosh.buf.name(h) == name then open = true end
  end
  -- `run`, not `cmd`: a shell command through `cmd` lands after
  -- the scratch is shown, and would split the scratch's pane.
  if not open then kawoosh.run("vsplit") end
  -- As a list shows it: a commit that touched a `.env` draws its
  -- values masked (docs/design/secrets.md Decision 9).
  kawoosh.buf.open_scratch { name = name, text = vcs.shown_patch(text, r.root, texts), read_only = true, language = "diff" }
  if not SHOWN[name] then
    SHOWN[name] = true
    kawoosh.map("n", "q", "close", { buffer = name })
    kawoosh.map("n", "<CR>", "vcs show open", { buffer = name })
  end
end

-- vcs.show(rev): the commit as a `*show REV*` diff buffer.
---@param rev string
---@return nil
function vcs.show(rev)
  with_root(function(r)
    if not can(r, "show") then return end
    r.backend.show(r.root, rev, function(text, why)
      if not text then return kawoosh.echo("show " .. rev .. ": " .. tostring(why or "nothing")) end
      -- Each file a rule of its own masks over lines in (a `.env`), read
      -- whole on both sides, so a hunk inside a value opened above it is
      -- masked by its place in the file (secrets.md); the rest, and a
      -- side the backend cannot give, as the patch has them.
      local wanted = {}
      if r.backend.base then
        for _, l in ipairs(lines_of(text)) do
          local side, p = l:match("^([-+])[-+][-+] [ab]/(.+)$")
          if p and not p:find("\t", 1, true) and kawoosh.secrets.spans_lines(fs.join(r.root, p)) then
            wanted[#wanted + 1] = { side = side == "-" and "old" or "new", path = p }
          end
        end
      end
      local texts, pending = { old = {}, new = {} }, #wanted
      local function opened()
        show_text(rev, text, r, texts)
      end
      if pending == 0 then return opened() end
      for _, w in ipairs(wanted) do
        r.backend.base(r.root, fs.join(r.root, w.path), w.side == "old" and rev .. "^" or rev, function(t)
          texts[w.side][w.path] = t
          pending = pending - 1
          if pending == 0 then opened() end
        end)
      end
    end)
  end)
end

-- `<CR>` in a `*show*` buffer: the file of the hunk under the caret,
-- at the line a `+` or a context line has in it.
local function show_open()
  local h = kawoosh.buf.current()
  local at = kawoosh.buf.cursor().line
  local lines = kawoosh.buf.lines(h)
  local path, start, offset
  for i = at, 1, -1 do
    local l = lines[i]
    local new = l:match("^@@ %-%d+,?%d* %+(%d+)")
    if new and not start then
      start = tonumber(new)
      offset = 0
      for j = i + 1, at do
        if lines[j]:sub(1, 1) ~= "-" then offset = offset + 1 end
      end
    end
    local p = l:match("^%+%+%+ b/(.*)$") or l:match("^%+%+%+ (.*)$")
    if p and start then
      path = p
      break
    end
  end
  if not path then return kawoosh.echo("not in a hunk") end
  local r = vcs.of(here())
  local abs = fs.join(r and r.root or fs.cwd(), path)
  if not fs.is_file(abs) then return kawoosh.echo(path .. ": not here") end
  kawoosh.open(abs, { line = math.max(1, start + offset - 1) })
end

-- ------------------------------------------------------------ pickers

local STATE_LETTER = { modified = "M", added = "A", deleted = "D", untracked = "?", conflict = "U", ignored = "!" }

-- The changed files, each previewed as its diff.
picker.source("vcs status", {
  title = "changed files",
  legend = { { "<A-u>", "unstage file" } },
  keys = { ["<A-u>"] = function(item, state)
    if not item then return kawoosh.echo("no file selected") end
    local r = item.root
    if not can(r, "unstage_file") then return end
    if item.state == "conflict" then return kawoosh.echo("unstage: unresolved conflict") end
    if not item.staged then return kawoosh.echo("nothing staged for this file") end
    r.backend.unstage_file(r.root, item.path, function(ok, why)
      if not ok then return kawoosh.echo("unstage: " .. (why or "failed")) end
      vcs.index_moved(r.root)
      state.ctx.diffs = {}
      local current = picker.state()
      if current and current.source == "vcs status" then picker.reload() end
      kawoosh.echo("unstaged " .. item.text:sub(4))
    end)
  end },
  load = function(ctx, done)
    -- The diffs read while this picker is open, by path: a reload
    -- (the one a diff read asks for) makes the items again, and a diff
    -- kept on its item was asked for again, for ever.
    ctx.diffs = ctx.diffs or {}
    vcs.root(here(), function(r)
      if not r then return done(nil, "no version control here") end
      if not r.backend.status then return done(nil, r.name .. " here has no status") end
      r.backend.status(r.root, function(files)
        local items = {}
        for _, f in ipairs(files or {}) do
          if f.state ~= "ignored" then
            -- Staged or not, where the backend says (git's X and Y).
            local sub = f.staged and (f.unstaged and "partly staged" or "staged") or nil
            items[#items + 1] = { text = (STATE_LETTER[f.state] or " ") .. "  " .. (fs.relative(f.path, r.root) or f.path),
                                  sub = sub, path = f.path, state = f.state, staged = f.staged, root = r,
                                  diffs = ctx.diffs }
          end
        end
        table.sort(items, function(a, b) return a.text:sub(4) < b.text:sub(4) end)
        done(items)
      end)
    end)
  end,
  preview = function(item)
    local diffs = item.diffs or {}
    local key = item.path .. (item.staged and " staged" or "")
    if diffs[key] then return diffs[key] end
    local r = item.root
    -- `old` against `new` as `@@` sections onto `out`, each side's
    -- lines as a list shows them (`old_lines`, `new_lines`): the
    -- hunks are the texts', the lines drawn masked.
    local function sections(out, old, new_text, old_lines, new_lines)
      for _, hk in ipairs(kawoosh.diff(old, new_text)) do
        out[#out + 1] = "@@ -" .. hk.old_line .. "," .. (hk.old_end - hk.old_line) .. " +" .. hk.line .. "," .. (hk.end_line - hk.line) .. " @@"
        for _, l in ipairs(old_shown(hk, old_lines, item.path)) do out[#out + 1] = "-" .. l end
        for i = hk.line, hk.end_line - 1 do out[#out + 1] = "+" .. (new_lines[i] or "") end
      end
    end
    -- What is staged (HEAD against the index) first when there is
    -- any, then what is not (the index against the file).
    local function build(base, head)
      local text = fs.is_file(item.path) and (fs.read(item.path) or "") or ""
      local h = buffer_of(item.path)
      if h and kawoosh.buf.modified(h) then text = kawoosh.buf.text(h) end
      -- The file's lines now as its pane draws them when it is open
      -- (a mask a plugin gave, a rule asked for), else by its rules.
      local now = h and kawoosh.buf.shown_lines(1, math.maxinteger, h) or shown_lines_of(text, item.path)
      local based = shown_lines_of(base, item.path)
      local out = {}
      if head then
        out[#out + 1] = "--- HEAD"
        out[#out + 1] = "+++ index (staged)"
        sections(out, head, base, shown_lines_of(head, item.path), based)
        out[#out + 1] = "--- index"
        out[#out + 1] = "+++ working tree"
      end
      sections(out, base, text, based, now)
      diffs[key] = { title = item.text:sub(4), lines = out, path = "changes.diff" }
      picker.reload()
    end
    if item.state == "untracked" or not r.backend.base then
      build("")
    elseif item.staged then
      r.backend.base(r.root, item.path, nil, function(base)
        r.backend.base(r.root, item.path, "HEAD", function(head) build(base or "", head or "") end)
      end)
    else
      r.backend.base(r.root, item.path, nil, function(base) build(base or "") end)
    end
    return { title = item.text:sub(4), lines = { "reading…" } }
  end,
  pick = function(item, how) kawoosh.open(item.path, { split = how }) end,
})

-- The commits, a file's or the project's.
local log_path
picker.source("vcs log", {
  splits = false,
  title = "history",
  load = function(_, done)
    vcs.root(here(), function(r)
      if not r then return done(nil, "no version control here") end
      if not r.backend.log then return done(nil, r.name .. " here has no log") end
      r.backend.log(r.root, log_path, function(rows, why)
        if not rows then return done(nil, why) end
        local items = {}
        for _, c in ipairs(rows) do
          items[#items + 1] = {
            text = (c.short or c.rev:sub(1, 8)) .. "  " .. c.summary,
            sub = vcs.ago(c.time) .. "  " .. (c.author or ""),
            rev = c.rev, author = c.author, time = c.time, summary = c.summary,
          }
        end
        done(items)
      end)
    end)
  end,
  preview = function(item)
    return {
      title = item.rev,
      lines = { (item.author or "") .. "  " .. os.date("%Y-%m-%d %H:%M", tonumber(item.time) or 0), "", item.summary },
    }
  end,
  pick = function(item) vcs.show(item.rev) end,
})

-- The branches and tags: one picked, the working tree is reviewed
-- against where it and HEAD parted.
picker.source("vcs refs", {
  splits = false,
  title = "diff against",
  load = function(_, done)
    vcs.root(here(), function(r)
      if not r then return done(nil, "no version control here") end
      if not r.backend.refs then return done(nil, r.name .. " here has no refs") end
      r.backend.refs(r.root, function(refs)
        local items = {}
        for _, ref in ipairs(refs or {}) do items[#items + 1] = { text = ref, ref = ref } end
        done(items)
      end)
    end)
  end,
  pick = function(item) vcs.review(item.ref) end,
})

-- The worktrees: one picked is a tab on it.
local function open_tab_on(path)
  kawoosh.open(path, { split = "tab" })
  fs.chdir(path)
end

picker.source("vcs worktrees", {
  splits = "tab",
  title = "worktrees",
  load = function(_, done)
    vcs.root(here(), function(r)
      if not r then return done(nil, "no version control here") end
      if not r.backend.worktrees then return done(nil, r.name .. " here has no worktrees") end
      r.backend.worktrees(r.root, function(list)
        local items = {}
        for _, w in ipairs(list or {}) do
          items[#items + 1] = { text = (w.branch or "(detached)") .. "  " .. fs.short(w.path), path = w.path }
        end
        done(items)
      end)
    end)
  end,
  pick = function(item) open_tab_on(item.path) end,
})

-- ------------------------------------------------------------ commands

kawoosh.command("vcs", function()
  vcs.root(here(), function(r)
    if not r then return kawoosh.echo("no version control here") end
    vcs.head(r, function(head)
      local who = r.name .. " at " .. fs.short(r.root)
      if head then who = who .. ", on " .. (head.branch or (head.rev or ""):sub(1, 10)) end
      local caps = {}
      for _, k in ipairs { "base", "status", "changed", "merge_base", "refs", "blame", "log", "show", "worktrees", "worktree_add", "stage", "unstage_file" } do
        if r.backend[k] then caps[#caps + 1] = k end
      end
      kawoosh.echo(who .. " — " .. table.concat(caps, " "))
    end)
  end)
end, { doc = "which backend owns this directory, the branch, and what it can do" })

kawoosh.command("vcs refresh", function()
  roots, heads, fetched = {}, {}, {}
  local h = kawoosh.buf.current()
  if h then vcs.refresh(h) end
end, { doc = "the backends asked again: the roots, the branch, the buffer's base" })

kawoosh.command("vcs diff", function(ctx)
  vcs.review(ctx.args[1], ctx.args[2])
end, { args = { "text", "text" }, doc = "the working tree against the base as a review; `vcs diff BRANCH` against where BRANCH and HEAD parted; `vcs diff A B` two revisions" })

-- Not `vcs diff main`: a three-word name would take `vcs diff main
-- feature` whole and drop `feature`.
kawoosh.command("vcs main", function()
  vcs.review(main_branch())
end, { doc = "the working tree against where `vcs.main` and HEAD parted: what this branch did" })

kawoosh.command("vcs status", function() picker.open("vcs status") end,
  { doc = "the changed files, each previewed as its diff" })

kawoosh.command("vcs blame", function()
  local h = kawoosh.buf.current()
  if not h then return end
  if blamed[h] then vcs.blame_off(h) else vcs.blame_on(h) end
end, { when = { "file" }, doc = "the blame column beside the lines, on or off" })

kawoosh.command("vcs show", function(ctx)
  local rev = ctx.args[1]
  if not rev then
    local h = kawoosh.buf.current()
    local row = h and blamed[h] and kawoosh.buf.blame_at(kawoosh.buf.cursor().line, h)
    if row and not row.rev:match("^0+$") then
      rev = row.rev
    else
      return kawoosh.echo("vcs show REV, or the caret on a blamed line")
    end
  end
  vcs.show(rev)
end, { args = { "text" }, doc = "a commit as a diff buffer: REV, or the one the caret's line is blamed on" })

kawoosh.command("vcs show open", show_open, { doc = "the file of the hunk under the caret of a `*show*` buffer, at its line" })

kawoosh.command("vcs log", function(ctx)
  local what = ctx.args[1]
  if what == "all" then
    log_path = nil
  elseif what then
    log_path = fs.expand and fs.expand(what) or what
  else
    local h = kawoosh.buf.current()
    log_path = h and kawoosh.buf.path(h) or nil
  end
  picker.open("vcs log")
end, { args = { "text" }, doc = "the commits that touched the file (`all`: the project's; or a PATH), the picked one shown" })

kawoosh.command("vcs refs", function() picker.open("vcs refs") end,
  { doc = "a branch or tag picked, the working tree reviewed against where it and HEAD parted" })

kawoosh.command("vcs worktrees", function() picker.open("vcs worktrees") end,
  { doc = "the worktrees; the picked one opens as a tab" })

kawoosh.command("vcs worktree add", function(ctx)
  local name, branch = ctx.args[1], ctx.args[2]
  if not name then return kawoosh.cmdline("vcs worktree add ") end
  with_root(function(r)
    if not can(r, "worktree_add") then return end
    local under = kawoosh.opt("vcs.worktrees")
    if type(under) ~= "string" or under == "" then under = ".worktrees" end
    local path = fs.join(fs.join(r.root, under), name)
    r.backend.worktree_add(r.root, path, branch or name, function(ok, why)
      if not ok then return kawoosh.echo("worktree add: " .. tostring(why or "failed")) end
      roots = {}
      open_tab_on(path)
      kawoosh.echo("worktree " .. name .. " at " .. fs.short(path))
    end)
  end)
end, { args = { "text", "text" }, doc = "a worktree NAME under `vcs.worktrees`, on branch NAME (made from HEAD) or BRANCH, opened as a tab" })

for _, m in ipairs {
  { "<leader>hd", "vcs diff" },
  { "<leader>hm", "vcs main" },
  { "<leader>hD", "vcs refs" },
  { "<leader>hf", "vcs status" },
  { "<leader>hb", "vcs blame" },
  { "<leader>hs", "vcs show" },
  { "<leader>hl", "vcs log" },
  { "<leader>hL", "vcs log all" },
  { "<leader>hw", "vcs worktrees" },
  { "<leader>hW", "vcs worktree add" },
} do
  kawoosh.map("n", m[1], m[2])
end

-- ------------------------------------------------------------ git

local function git_lines(text)
  local out = {}
  for l in text:gmatch("([^\n]*)\n") do out[#out + 1] = l end
  local tail = text:match("([^\n]+)$")
  if tail then out[#out + 1] = tail end
  return out
end

local STATES = { ["??"] = "untracked", ["!!"] = "ignored" }
local function git_state(xy)
  if STATES[xy] then return STATES[xy] end
  if xy:find("U") or xy == "AA" or xy == "DD" then return "conflict" end
  if xy:find("A") then return "added" end
  if xy:find("D") then return "deleted" end
  return "modified"
end

-- Each root's git directory (a worktree's is elsewhere), from the probe.
local gitdirs = {}
local git_ignores = {}

---@type kawoosh.vcs.Backend
local git = {}

---@param dir string
---@param done fun(root: string?)
---@return nil
function git.probe(dir, done)
  -- Not installed: owns nothing, and no spawn to fail in the message
  -- line. `nil` (the PATH still being asked for) tries anyway.
  if fs.on_path("git") == false then return done(nil) end
  run({ "git", "rev-parse", "--show-toplevel", "--git-dir" }, dir, function(text, code)
    if code ~= 0 then return done(nil) end
    local ls = git_lines(text)
    local root, gitdir = ls[1], ls[2]
    if not root or root == "" then return done(nil) end
    -- Git writes `/` on every platform (`C:/p` on Windows); the paths
    -- kawoosh holds are the platform's. A git directory relative to
    -- `dir` is joined on, an absolute one kept.
    -- On a host git prints the host's path: spelled on its domain
    -- (`box:/p`), else `expand` made it a local one (`C:\p` on
    -- Windows) where no process could start.
    local domain = dir:match("^([%w_%.%-][%w_%.%-]+):[/~]")
    if domain and root:sub(1, 1) == "/" then
      root = domain .. ":" .. root
    else
      root = fs.expand(root)
    end
    if gitdir then gitdir = fs.join(dir, gitdir) end
    gitdirs[root] = gitdir
    -- core.excludesFile may name any file outside the repository. Its
    -- contents changing matters just as much as an ancestor .gitignore.
    run({ "git", "config", "--path", "--get", "core.excludesFile" }, root, function(out)
      local paths = {}
      local excluded = trim(out or "")
      if excluded ~= "" then
        if domain and excluded:sub(1, 1) == "/" then excluded = domain .. ":" .. excluded end
        paths[#paths + 1] = fs.join(root, excluded)
      end
      if not domain then
        local home = fs.home()
        if home then
          paths[#paths + 1] = fs.join(home, ".gitconfig")
          local config = os.getenv("XDG_CONFIG_HOME") or fs.join(home, ".config")
          paths[#paths + 1] = fs.join(config, "git", "config")
          paths[#paths + 1] = fs.join(config, "git", "ignore")
        end
      end
      git_ignores[root] = paths
      done(root)
    end)
  end)
end

---@param root string
---@return kawoosh.vcs.Watch
function git.watch(root)
  local g = gitdirs[root]
  if not g then return {} end
  local head = { fs.join(g, "HEAD"), fs.join(g, "logs", "HEAD"), fs.join(g, "config"), fs.join(g, "info", "exclude") }
  for _, path in ipairs(git_ignores[root] or {}) do head[#head + 1] = path end
  return { head = head,
           index = { fs.join(g, "index") } }
end

-- Each file's entry in the index — its mode, blob and stage, every
-- stage of a conflict — by the path asked with, `""` for none: one
-- `ls-files` for them all, from the root. A path not under the root as
-- git spells it (a link, `/tmp` against `/private/tmp`) is left out,
-- and so read again each time.
---@param root string
---@param paths string[]
---@param done fun(ids: table<string, string>?)
---@return nil
function git.index_ids(root, paths, done)
  -- Literal: a `[` or `*` in a name is that file, not a pattern.
  local argv = { "git", "--literal-pathspecs", "-c", "core.quotePath=false", "ls-files", "-s", "-z", "--" }
  local words, by_rel = #argv, {}
  for _, p in ipairs(paths) do
    local rel = fs.relative(p, root)
    if rel and rel ~= "." then
      rel = rel:gsub("\\", "/")
      by_rel[rel] = p
      argv[#argv + 1] = rel
    end
  end
  if #argv == words then return done({}) end
  run(argv, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local ids = {}
    for _, p in pairs(by_rel) do ids[p] = "" end
    for entry in text:gmatch("([^\0]+)") do
      local id, rel = entry:match("^(%d+ %x+ %d)\t(.+)$")
      local p = rel and by_rel[rel]
      if p then ids[p] = ids[p] .. id .. ";" end
    end
    done(ids)
  end)
end

---@param root string
---@param done fun(head: kawoosh.vcs.Head?)
---@return nil
function git.head(root, done)
  run({ "git", "rev-parse", "--abbrev-ref", "HEAD", "HEAD" }, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local ls = git_lines(text)
    done({ branch = ls[1] ~= "HEAD" and ls[1] or nil, rev = ls[2] })
  end)
end

---@param root string
---@param path string
---@param rev string? nil the index
---@param done fun(text: string?, why: string?)
---@return nil
function git.base(root, path, rev, done)
  run({ "git", "show", (rev or "") .. ":./" .. fs.basename(path) }, fs.parent(path), function(text, code)
    if code ~= 0 then return done(nil, "not in " .. (rev or "the index")) end
    done(text)
  end)
end

-- `opts.under`: only what is under that directory (a listing's);
-- `opts.untracked`: `normal` (an untracked directory as one entry) or
-- `all` (every file, the default). Ignored files come too, as
-- `ignored`, for a listing to paint faint: `traditional`, so a
-- directory holding nothing but ignored files (`.claude/` with only
-- its `worktrees/` excluded) is named as the one entry it is.
---@param root string
---@param done fun(files: kawoosh.vcs.File[]?)
---@param opts? kawoosh.vcs.StatusOpts
---@return nil
function git.status(root, done, opts)
  opts = opts or {}
  local argv = { "git", "--no-optional-locks", "--literal-pathspecs", "status", "--porcelain=v1", "-z", "--ignored=traditional",
                 "--untracked-files=" .. (opts.untracked or "all"), "--no-renames" }
  if opts.under then
    argv[#argv + 1] = "--"
    argv[#argv + 1] = opts.under
  end
  run(argv, root,
    function(text, code)
      if code ~= 0 then return done(nil) end
      local files = {}
      -- NUL records preserve the exact name even with quotes or tabs.
      for l in text:gmatch("([^\0]+)") do
        local xy, path = l:match("^(..) (.+)$")
        if xy then
          -- X is the index against HEAD, Y the working tree against
          -- the index: staged, and changed since.
          local x, y = xy:sub(1, 1), xy:sub(2, 2)
          files[#files + 1] = { path = fs.join(root, path), state = git_state(xy),
                                staged = not (" ?!"):find(x, 1, true), unstaged = not (" ?!"):find(y, 1, true) }
        end
      end
      -- Git never lists its own folder, ignored or not; it is as good as.
      files[#files + 1] = { path = fs.join(root, ".git"), state = "ignored" }
      done(files)
    end)
end

-- Restore the entire index entry, including mode changes, additions
-- and deletions. A path-limited reset also works before the first commit.
---@param root string
---@param path string
---@param done fun(ok: boolean, why: string?)
function git.unstage_file(root, path, done)
  local rel = fs.relative(path, root)
  if not rel or rel == "." then return done(false, "expected a file in the repository") end
  if windows and not root:match("^[%w_%.%-][%w_%.%-]+:[/~]") then rel = rel:gsub("\\", "/") end
  -- The picker can stay open across a merge. Refuse a new conflict or
  -- a path that has become a directory of other staged files.
  run({ "git", "--literal-pathspecs", "--no-optional-locks", "status", "--porcelain=v1",
        "-z", "--no-renames", "--untracked-files=no", "--", rel }, root, function(out, code, err)
    if code ~= 0 then return done(false, failure(err, out, "git status failed")) end
    local xy, name = out:match("^(..) (.+)%z$")
    if name ~= rel or xy:sub(1, 1) == " " then return done(false, "staged file changed, check status again") end
    if git_state(xy) == "conflict" then return done(false, "unresolved conflict") end
    run({ "git", "--literal-pathspecs", "reset", "-q", "--", rel }, root, function(text, c, e)
      if c ~= 0 then return done(false, failure(e, text, "git reset failed")) end
      done(true)
    end)
  end)
end

-- The patch's sections under a header naming the file from the root,
-- applied to the index alone (`--cached`, no file touched), in the root
-- — from a directory under it `git apply` passes over a path outside
-- that directory and says nothing. The name from the root is git's:
-- the file's directory asked for its prefix (`sub/`, as the disk
-- spells it, whatever the buffer's path says — `C:\REPO\SUB` typed,
-- a link, macOS's `/tmp` for `/private/tmp`), the file's name after it.
-- Never a guess: a name cut from the buffer's path against a root
-- spelled otherwise was the file's bare name, which is another file's
-- at the root. `--whitespace=nowarn`: a user's `apply.whitespace =
-- error` would refuse a line's trailing blank the working tree has
-- already.
---@param root string
---@param path string
---@param patch string
---@param done fun(ok: boolean, why: string?)
---@return nil
function git.stage(root, path, patch, done)
  run({ "git", "rev-parse", "--show-prefix" }, fs.parent(path), function(prefix, c1, e1)
    if c1 ~= 0 then return done(false, failure(e1, prefix, "not in the repository")) end
    local rel = prefix:gsub("[\r\n]+$", "") .. fs.basename(path)
    local header = "diff --git a/" .. rel .. " b/" .. rel .. "\n--- a/" .. rel .. "\n+++ b/" .. rel .. "\n"
    run({ "git", "apply", "--cached", "--whitespace=nowarn", "-" }, root, function(text, code, err)
      if code ~= 0 then return done(false, failure(err, text, "git apply failed")) end
      done(true)
    end, header .. patch)
  end)
end

---@param root string
---@param from string
---@param to string?
---@param done fun(files: kawoosh.vcs.File[]?)
---@return nil
function git.changed(root, from, to, done)
  local argv = { "git", "-c", "core.quotePath=false", "diff", "--name-status", "--no-renames", from }
  if to then argv[#argv + 1] = to end
  run(argv, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local files = {}
    for _, l in ipairs(git_lines(text)) do
      local s, path = l:match("^(%S+)\t(.+)$")
      if s then
        local state = s:sub(1, 1) == "A" and "added" or s:sub(1, 1) == "D" and "deleted" or s:sub(1, 1) == "U" and "conflict" or "modified"
        files[#files + 1] = { path = fs.join(root, path), state = state }
      end
    end
    done(files)
  end)
end

---@param root string
---@param a string
---@param b string
---@param done fun(rev: string?)
---@return nil
function git.merge_base(root, a, b, done)
  run({ "git", "merge-base", a, b }, root, function(text, code)
    if code ~= 0 then return done(nil) end
    done(trim(text))
  end)
end

---@param root string
---@param done fun(refs: string[]?)
---@return nil
function git.refs(root, done)
  run({ "git", "for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes", "refs/tags" }, root,
    function(text, code)
      if code ~= 0 then return done(nil) end
      done(git_lines(text))
    end)
end

---@param root string
---@param path string
---@param text string
---@param done fun(rows: kawoosh.vcs.BlameRow[]?, why: string?)
---@return nil
function git.blame(root, path, text, done)
  run({ "git", "blame", "--porcelain", "--contents", "-", "--", fs.basename(path) }, fs.parent(path),
    function(out, code, err)
      if code ~= 0 then return done(nil, failure(err, nil, "git blame failed")) end
      local authors, times, summaries = {}, {}, {}
      local rows, sha, final = {}, nil, nil
      for _, l in ipairs(git_lines(out)) do
        local s, _, f = l:match("^(%x+) (%d+) (%d+)")
        if s and #s >= 40 then
          sha, final = s, tonumber(f)
        elseif l:sub(1, 1) == "\t" then
          local last = rows[#rows]
          if last and last.rev == sha and last.line + last.count == final then
            last.count = last.count + 1
          else
            rows[#rows + 1] = { line = final, count = 1, rev = sha }
          end
        else
          local k, v = l:match("^(%S+) (.*)$")
          if k == "author" then authors[sha] = v
          elseif k == "author-time" then times[sha] = tonumber(v)
          elseif k == "summary" then summaries[sha] = v end
        end
      end
      for _, r in ipairs(rows) do
        r.author, r.time, r.summary = authors[r.rev], times[r.rev], summaries[r.rev]
      end
      done(rows)
    end, text)
end

-- A file's log asked from its directory, by its name there: an absolute
-- path spelled otherwise than the root (`C:\REPO\SUB\b.txt`) matches
-- nothing from the root, and git says nothing of it.
---@param root string
---@param path string?
---@param done fun(commits: kawoosh.vcs.Commit[]?, why: string?)
---@return nil
function git.log(root, path, done)
  local argv = { "git", "log", "--format=%H\31%h\31%an\31%at\31%s", "-n", "300" }
  local cwd = root
  if path then
    argv[#argv + 1] = "--"
    if fs.is_dir(path) then
      cwd = path
      argv[#argv + 1] = "."
    else
      cwd = fs.parent(path)
      argv[#argv + 1] = ":(literal)" .. fs.basename(path)
    end
  end
  run(argv, cwd, function(text, code, err)
    if code ~= 0 then return done(nil, failure(err, nil, "git log failed")) end
    local rows = {}
    for _, l in ipairs(git_lines(text)) do
      local rev, short, author, time, summary = l:match("^([^\31]*)\31([^\31]*)\31([^\31]*)\31([^\31]*)\31(.*)$")
      if rev then rows[#rows + 1] = { rev = rev, short = short, author = author, time = tonumber(time), summary = summary } end
    end
    done(rows)
  end)
end

-- The files named as they are spelled and from `a/` and `b/` whatever
-- the user's `diff.noprefix`: the masks find a file's rules by its
-- `+++ b/PATH` (`vcs.shown_patch`), and `<CR>` its file.
---@param root string
---@param rev string
---@param done fun(text: string?, why: string?)
---@return nil
function git.show(root, rev, done)
  -- No colour, no external differ, no textconv whatever the user's
  -- config: a line that starts with an escape matches no header, and
  -- the patch would be drawn as printed (secrets.md Decision 9).
  run({ "git", "-c", "core.quotePath=false", "show", "--no-color", "--no-ext-diff",
        "--no-textconv", "--stat", "--patch", "--format=medium",
        "--src-prefix=a/", "--dst-prefix=b/", rev, "--" }, root, function(text, code, err)
    if code ~= 0 then return done(nil, failure(err, text, "git show failed")) end
    done(text)
  end)
end

---@param root string
---@param done fun(list: kawoosh.vcs.Worktree[]?)
---@return nil
function git.worktrees(root, done)
  run({ "git", "worktree", "list", "--porcelain" }, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local list, cur = {}, nil
    for _, l in ipairs(git_lines(text)) do
      local p = l:match("^worktree (.+)$")
      if p then
        cur = { path = p }
        list[#list + 1] = cur
      elseif cur then
        local b = l:match("^branch refs/heads/(.+)$")
        if b then cur.branch = b end
      end
    end
    done(list)
  end)
end

---@param root string
---@param path string
---@param branch string
---@param done fun(ok: boolean, why: string?)
---@return nil
function git.worktree_add(root, path, branch, done)
  git.refs(root, function(refs)
    local exists = false
    for _, r in ipairs(refs or {}) do
      if r == branch then exists = true end
    end
    local argv = exists and { "git", "worktree", "add", path, branch } or { "git", "worktree", "add", "-b", branch, path }
    run(argv, root, function(text, code, err)
      if code ~= 0 then return done(false, failure(err, text, "git worktree add failed")) end
      -- The worktrees' directory kept out of `git status`: a line in
      -- the repository's own exclude file, not the project's
      -- `.gitignore`.
      local under = kawoosh.opt("vcs.worktrees")
      if type(under) ~= "string" or under == "" then under = ".worktrees" end
      run({ "git", "rev-parse", "--git-common-dir" }, root, function(common, c2)
        if c2 == 0 then
          common = trim(common)
          if common:sub(1, 1) ~= "/" then common = fs.join(root, common) end
          local exclude = fs.join(fs.join(common, "info"), "exclude")
          local have = fs.is_file(exclude) and (fs.read(exclude) or "") or ""
          local line = "/" .. under .. "/"
          if not have:find(line, 1, true) then
            pcall(fs.create, fs.join(common, "info"), true)
            pcall(fs.write, exclude, have .. (have ~= "" and have:sub(-1) ~= "\n" and "\n" or "") .. line .. "\n")
          end
        end
        done(true)
      end)
    end)
  end)
end

vcs.register("git", git)

-- ------------------------------------------------------------ fossil

-- What fossil answers plainly: the root, the branch, a file's
-- checked-in text, the changes, a blame, the timeline, a check-in's
-- diff. No merge base, no worktrees: `vcs diff main` says so. No
-- `stage`: fossil has no index, a commit takes the files as they are
-- (`fossil commit FILE` for some of them).
---@type kawoosh.vcs.Backend
local fossil = {}

---@param dir string
---@param done fun(root: string?)
---@return nil
function fossil.probe(dir, done)
  if fs.on_path("fossil") == false then return done(nil) end
  run({ "fossil", "info" }, dir, function(text, code)
    if code ~= 0 then return done(nil) end
    local root = text:match("local%-root:%s*(%S+)")
    if not root then return done(nil) end
    done((root:gsub("/$", "")))
  end)
end

---@param root string
---@param done fun(head: kawoosh.vcs.Head?)
---@return nil
function fossil.head(root, done)
  run({ "fossil", "info" }, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local rev = text:match("checkout:%s*(%x+)")
    run({ "fossil", "branch", "current" }, root, function(branch, c2)
      done({ branch = c2 == 0 and trim(branch) ~= "" and trim(branch) or nil, rev = rev })
    end)
  end)
end

---@param root string
---@param path string
---@param rev string? nil or `"HEAD"` the checkout
---@param done fun(text: string?, why: string?)
---@return nil
function fossil.base(root, path, rev, done)
  local argv = { "fossil", "cat" }
  if rev and rev ~= "HEAD" then
    argv[#argv + 1] = "-r"
    argv[#argv + 1] = rev
  end
  argv[#argv + 1] = fs.basename(path)
  run(argv, fs.parent(path), function(text, code)
    if code ~= 0 then return done(nil, "not checked in") end
    done(text)
  end)
end

local FOSSIL_STATES = { EDITED = "modified", ADDED = "added", DELETED = "deleted", CONFLICT = "conflict",
                        EXTRA = "untracked", MISSING = "deleted", RENAMED = "modified", UPDATED_BY_MERGE = "modified" }

-- `--differ`: the changes and the extra (untracked) files together —
-- `--extra` alone is `fossil extras`; `--classify`: each line headed
-- by its kind.
---@param root string
---@param done fun(files: kawoosh.vcs.File[]?)
---@return nil
function fossil.status(root, done)
  run({ "fossil", "changes", "--differ", "--classify" }, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local files = {}
    for _, l in ipairs(git_lines(text)) do
      local word, path = l:match("^(%u[%u_]*)%s+(.+)$")
      if word and FOSSIL_STATES[word] then
        files[#files + 1] = { path = fs.join(root, path), state = FOSSIL_STATES[word] }
      end
    end
    -- Fossil's own files, the checkout's database (`_FOSSIL_` on
    -- Windows), are as good as ignored; a name not there paints nothing.
    for _, own in ipairs { ".fslckout", "_FOSSIL_" } do
      files[#files + 1] = { path = fs.join(root, own), state = "ignored" }
    end
    done(files)
  end)
end

---@param root string
---@param from string
---@param to string?
---@param done fun(files: kawoosh.vcs.File[]?)
---@return nil
function fossil.changed(root, from, to, done)
  local argv = { "fossil", "diff", "--brief", "--from", from }
  if to then
    argv[#argv + 1] = "--to"
    argv[#argv + 1] = to
  end
  run(argv, root, function(text, code)
    if code ~= 0 then return done(nil) end
    local files = {}
    for _, l in ipairs(git_lines(text)) do
      local word, path = l:match("^(%u+)%s+(.+)$")
      if word and path then
        files[#files + 1] = { path = fs.join(root, path), state = word == "ADDED" and "added" or word == "DELETED" and "deleted" or "modified" }
      end
    end
    done(files)
  end)
end

---@param root string
---@param path string
---@param _ string the text, unread: fossil blames the file as checked out
---@param done fun(rows: kawoosh.vcs.BlameRow[]?, why: string?)
---@return nil
function fossil.blame(root, path, _, done)
  run({ "fossil", "blame", fs.basename(path) }, fs.parent(path), function(text, code, err)
    if code ~= 0 then return done(nil, failure(err, nil, "fossil blame failed")) end
    local rows = {}
    local n = 0
    for _, l in ipairs(git_lines(text)) do
      n = n + 1
      local rev, date, who = l:match("^(%x+)%s+(%d%d%d%d%-%d%d%-%d%d)%s+(%S+):")
      if not rev then rev, date, who = "0", "", "" end
      local last = rows[#rows]
      if last and last.rev == rev then
        last.count = last.count + 1
      else
        local y, m, d = date:match("(%d+)%-(%d+)%-(%d+)")
        rows[#rows + 1] = { line = n, count = 1, rev = rev, author = who, summary = "",
                            time = y and os.time { year = tonumber(y), month = tonumber(m), day = tonumber(d), hour = 12 } or 0 }
      end
    end
    done(rows)
  end)
end

---@param root string
---@param path string?
---@param done fun(commits: kawoosh.vcs.Commit[]?, why: string?)
---@return nil
function fossil.log(root, path, done)
  local argv = { "fossil", "timeline", "-n", "200", "-t", "ci", "-F", "%H\31%d\31%a\31%c" }
  if path then
    argv[#argv + 1] = "-p"
    argv[#argv + 1] = fs.relative(path, root) or path
  end
  run(argv, root, function(text, code, err)
    if code ~= 0 then return done(nil, failure(err, nil, "fossil timeline failed")) end
    local rows = {}
    for _, l in ipairs(git_lines(text)) do
      local rev, date, author, summary = l:match("^([^\31]*)\31([^\31]*)\31([^\31]*)\31(.*)$")
      if rev and rev ~= "" then
        local y, m, d, hh, mm, ss = date:match("(%d+)%-(%d+)%-(%d+)[ T](%d+):(%d+):?(%d*)")
        local time = y and os.time { year = tonumber(y), month = tonumber(m), day = tonumber(d),
                                     hour = tonumber(hh), min = tonumber(mm), sec = tonumber(ss) or 0 } or 0
        rows[#rows + 1] = { rev = rev, short = rev:sub(1, 10), author = author, time = time, summary = (summary:gsub("%s+$", "")) }
      end
    end
    done(rows)
  end)
end

---@param root string
---@param rev string
---@param done fun(text: string?, why: string?)
---@return nil
function fossil.show(root, rev, done)
  run({ "fossil", "diff", "--checkin", rev }, root, function(text, code, err)
    if code ~= 0 then return done(nil, failure(err, text, "fossil diff failed")) end
    done(text)
  end)
end

vcs.register("fossil", fossil)

-- The buffers open when the plugin loads (a session's) get their bases.
for _, h in ipairs(kawoosh.buf.list()) do
  if kawoosh.buf.path(h) then vcs.refresh(h) end
end
