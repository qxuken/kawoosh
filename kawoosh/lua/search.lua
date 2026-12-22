-- The project search (docs/design/search.md Decisions 7–9, 11): one
-- pane, a column of its own — the bar on top (the pattern, the files to
-- include and exclude as comma lists, `src/*.[ts,tsx], tests/`,
-- `*__test__*, *__jest__*`, the flags) and the results under it, a
-- multibuffer: each file's matches with a few lines around them, live,
-- so an edit there is in the file at once and `:w` writes the files it
-- shows. The bar is the results buffer's header (`kawoosh.buf.header`).
--
-- A search is a pipeline of stages. The first searches the project
-- (the tab's working directory; `:search here` the file's); each after
-- it takes the stage before's answer — `in` searches the files it
-- found, `keep` keeps its matched lines that also match, `drop` those
-- that do not — and its include and exclude narrow the files it passes
-- on. The trail under the fields is the stages, once there are two —
-- the cursor's the one the fields edit; editing one and `<CR>` runs it
-- and every one after.
-- A kind of stage is data: `kawoosh.search_ui.kind(name, { title =,
-- run = fn(prev, stage, done, ctx) })`, the bundled three written so.
--
-- `:search project [PATTERN]` (`:grep`, `<leader>ss`, ⌘⇧F) opens the
-- bar, `:search here` from the file's directory (`<leader>sS`). In the
-- bar: `<CR>` runs, `<Tab>` `<S-Tab>` go between the fields, `<A-r>`
-- `<A-c>` `<A-w>` `<A-g>` flip regex, case, whole word and ignored
-- files (an include naming an ignored path from the root —
-- `node_modules/foo` — searches it with `ignored` off, search.md
-- Decision 14), `<A-a>` adds a stage after the cursor's (not ⌥N nor ⌥I:
-- macOS's dead keys eat the key after them), `<A-k>` cycles its kind, `<A-x>` takes it out, `<A-h>` `<A-l>` move between stages,
-- `<C-j>` (or `<Esc>` in normal mode) puts the keyboard in the results
-- and `<C-c>` closes the panel. In the results `<CR>` (`g<Space>`, every
-- caret's) opens the file at the caret in the pane the search was asked
-- for from, the panel staying; `<C-v>` in a column of its own beside;
-- `n` walks the matches (the editor's search is set to the pattern).
-- The replace field is the search's (Decision 12): `<A-CR>` in the bar
-- replaces every match the results show, `<A-CR>` in the results the
-- one at the caret, each one change that `u` there takes back.

local fs = kawoosh.fs

kawoosh.setting("search.context", { type = "integer", doc = "lines shown above and below each match in the search's results" })

local VIEW = "search"
local RESULTS = "*search*"
local restored = {}
-- In `<Tab>`'s order. The replacement is the search's, not a stage's:
-- the stages keep the rest (`STAGED`).
local FIELDS = { "find", "replace", "include", "exclude" }
local STAGED = { "find", "include", "exclude" }
local PANE_FACT = "lua:" .. VIEW
-- The panes' one scale (`kawoosh.metrics`), read each frame: the
-- fields, their labels and the stages at its text size, the toggles
-- and the count a step under, the keys two — as the other panes'.
local SIZE, SMALL, NOTE = 13, 12, 11
local ROW_H = SIZE + 6
local function sizes(m)
  SIZE, SMALL, NOTE = m.text, m.small, m.note
  ROW_H = SIZE + 6
end

---A stage of the search's pipeline: its kind, its fields, its flags,
---and once run its answer.
---@class kawoosh.search_ui.Stage
---@field kind string a kind's name: `search`, `in`, `keep`, `drop`, a plugin's
---@field find string the pattern
---@field include string globs, a comma list
---@field exclude string globs, a comma list
---@field regex boolean
---@field case "smart"|"sensitive"
---@field word boolean
---@field ignored boolean ignored and hidden files searched too (an include that names an ignored path searches that one without it)
---@field answer? kawoosh.search_ui.Answer once run
---@field query? table the replacement pattern and filters used for this answer
---@field err? string why it failed
---@field origin? kawoosh.search_ui.PageTarget page an example came from

---A stage's answer, as `kawoosh.search` gives one: the files and their
---matched lines.
---@class kawoosh.search_ui.Answer
---@field files { path: string, rel: string, lines: { line: integer, text: string, cols: integer[][] }[] }[] `line` from 1; `cols` each match's `{ from, to }`, bytes from 1, `to` its last
---@field matches integer
---@field limited? boolean stopped: there were more
---@field capped? boolean the walk stopped at its files' cap: some were not read
---@field walked? integer the files the walk listed to search

---What a kind of stage's `run` is given besides the stage.
---@class kawoosh.search_ui.RunCtx
---@field root string where the search started

---A kind of stage (`search.kind(name, def)`).
---@class kawoosh.search_ui.Kind
---@field title? string its chip's word, its name by default
---@field run fun(prev: kawoosh.search_ui.Answer?, stage: kawoosh.search_ui.Stage, done: fun(answer: kawoosh.search_ui.Answer?, why?: string), ctx: kawoosh.search_ui.RunCtx): integer? `prev` the stage before's answer (nil for the first); answers a `kawoosh.search` token a newer run cancels

---The project search's bar: its stages, the kinds a stage can be, and
---what it is doing.
---@class kawoosh.search_ui
---@field stages kawoosh.search_ui.Stage[] the pipeline, the first the project's search
---@field cur integer the stage the fields edit, from 1
---@field kinds table<string, kawoosh.search_ui.Kind> by name
---@field order string[] the kinds' names, as registered
---@field gen integer bumped by each run, so a late answer is dropped
---@field root? string where the search starts
---@field token? integer the `kawoosh.search` running
---@field running? integer the stage running
---@field live? boolean the bar has drawn since the fields were set
---@field back? table the walk back through earlier searches (`search.earlier`)
---@field replaced? boolean a replace made the count stale
---@field submitted? table the stage inputs and root of the last run
---@field shown? table what a replace takes: the pattern the results show
---@field max_walk? integer the most files a search walks, nil for the engine's 200 000
local shared = { kinds = {}, order = {} }
local states, current, current_id = {}, { stages = {}, cur = 1, gen = 0 }, nil
setmetatable(current, { __index = shared })
-- Keep the public module stable: its methods and registered kinds are
-- shared, while queries, flags, results and field contents belong to a tab.
local search = setmetatable({}, {
  __index = function(_, key)
    if shared[key] ~= nil then return shared[key] end
    return current[key]
  end,
  __newindex = function(_, key, value)
    if type(value) == "function" or key == "max_walk" then shared[key] = value
    else current[key] = value end
  end,
})
-- The module, for a config or a plugin (`kawoosh.search_ui.kind`).
kawoosh.search_ui = search

local function new_stage(kind)
  return { kind = kind, find = "", include = "", exclude = "", regex = false, case = "smart",
           word = false, ignored = false }
end
search.stages = { new_stage("search") }

-- search.kind(name, { title =, run = fn(prev, stage, done, ctx) }): a
-- kind of stage. `prev` is the answer of the stage before (nil for the
-- first), `done(answer)` or `done(nil, why)` hands this one's on —
-- `{ files = { { path =, rel =, lines = { { line =, text =, cols = } } } },
-- matches = }`, as `kawoosh.search` answers — and `ctx.root` is where
-- the search started. `run` may return a `kawoosh.search` token, which
-- a newer run cancels.
---@param name string
---@param def kawoosh.search_ui.Kind
---@return nil
function search.kind(name, def)
  if not search.kinds[name] then search.order[#search.order + 1] = name end
  search.kinds[name] = def
end

local function count_of(files)
  local n = 0
  for _, f in ipairs(files) do
    for _, l in ipairs(f.lines) do n = n + #l.cols end
  end
  return n
end

local function paths_of(prev)
  local out = {}
  for i, f in ipairs(prev.files) do out[i] = f.path end
  return out
end

-- `search.max_walk`: the most files a search walks, nil for the
-- engine's 200 000 (Decision 14).
local function query_of(st, ctx, files)
  return { pattern = st.find, regex = st.regex, case = st.case, word = st.word, include = st.include,
           exclude = st.exclude, ignored = st.ignored, root = ctx.root, files = files,
           max_walk = search.max_walk }
end

-- Which of the answer's files the stage's globs want, by index.
local function wanted(prev, st)
  local rels = {}
  for i, f in ipairs(prev.files) do rels[i] = f.rel end
  return kawoosh.search_wants({ include = st.include, exclude = st.exclude }, rels)
end

-- A stage with no pattern passes the answer on, narrowed to the files
-- its globs want.
local function pass(prev, st, done)
  local want, why = wanted(prev, st)
  if not want then return done(nil, why) end
  local files = {}
  for i, f in ipairs(prev.files) do
    if want[i] then files[#files + 1] = f end
  end
  done({ files = files, matches = count_of(files) })
end

search.kind("search", {
  title = "search",
  run = function(_, st, done, ctx)
    local token, why = kawoosh.search(query_of(st, ctx), done)
    if not token then done(nil, why) end
    return token
  end,
})

search.kind("in", {
  title = "in",
  run = function(prev, st, done, ctx)
    if st.find == "" then return pass(prev, st, done) end
    if #prev.files == 0 then return done({ files = {}, matches = 0 }) end
    local token, why = kawoosh.search(query_of(st, ctx, paths_of(prev)), done)
    if not token then done(nil, why) end
    return token
  end,
})

-- `keep` and `drop`: the answer's matched lines, by whether the
-- stage's pattern matches them too.
local function by_lines(keep)
  return function(prev, st, done, ctx)
    if st.find == "" then return pass(prev, st, done) end
    local want, bad = wanted(prev, st)
    if not want then return done(nil, bad) end
    local token, why = kawoosh.search(query_of(st, ctx, paths_of(prev)), function(found, err)
      if not found then return done(nil, err) end
      local hit = {}
      for _, f in ipairs(found.files) do
        local s = {}
        for _, l in ipairs(f.lines) do s[l.line] = true end
        hit[f.path] = s
      end
      local files = {}
      for i, f in ipairs(prev.files) do
        -- A capped scan returns complete hits per file. An absent file
        -- may never have been read, so drop cannot assume zero matches.
        if want[i] and (not found.limited or hit[f.path]) then
          local s = hit[f.path] or {}
          local lines = {}
          for _, l in ipairs(f.lines) do
            if (s[l.line] == true) == keep then lines[#lines + 1] = l end
          end
          if #lines > 0 then files[#files + 1] = { path = f.path, rel = f.rel, lines = lines } end
        end
      end
      done({ files = files, matches = count_of(files), limited = found.limited })
    end)
    if not token then done(nil, why) end
    return token
  end
end
search.kind("keep", { title = "keep", run = by_lines(true) })
search.kind("drop", { title = "drop", run = by_lines(false) })

-- ------------------------------------------------------------ the fields

local function fact(f) return "field:lua:" .. VIEW .. "/" .. f end

-- The field with the keys, if any.
local function focused_field()
  for _, f in ipairs(FIELDS) do
    local st = kawoosh._field("lua:" .. VIEW .. "/" .. f)
    if st and st.focused then return f end
  end
end

-- The fields into the cursor's stage, and back. A field set is a
-- message the editor takes after the command, so until the bar has
-- drawn since (`live`), the fields still read what they had and the
-- stage is what they will read.
local privacy = { find = "private", include = "private_include", exclude = "private_exclude" }
local function save_fields()
  if not search.live then return end
  local st = search.stages[search.cur]
  for _, f in ipairs(STAGED) do
    local field = kawoosh._field("lua:" .. VIEW .. "/" .. f)
    if field then
      st[f] = field.text
      st[privacy[f]] = field.private or nil
    end
  end
end
local function load_fields()
  local st = search.stages[search.cur]
  for _, f in ipairs(STAGED) do
    kawoosh.field_set(VIEW, f, st[f], st[privacy[f]] == true)
  end
  search.live = false
end

-- ------------------------------------------------------------ running

local KEPT = { "kind", "private", "private_include", "private_exclude", "find", "include", "exclude", "regex", "case", "word", "ignored" }

local function kept(stages)
  local out = {}
  for i, st in ipairs(stages) do
    local k = {}
    for _, f in ipairs(KEPT) do k[f] = st[f] end
    out[i] = k
  end
  return out
end

-- A later stage can only reuse an answer for the same inputs. The
-- replacement field belongs to the panel and never affects a search.
local function first_changed(inputs_only)
  local inputs = search.submitted
  if not inputs or inputs.root ~= search.root then return 1 end
  for i, st in ipairs(search.stages) do
    local old = inputs[i]
    if not old or (not inputs_only and not st.answer) then return i end
    for _, f in ipairs(KEPT) do
      if st[f] ~= old[f] then return i end
    end
  end
  if #inputs > #search.stages then return #search.stages end
end

-- Capture the query as each stage starts. Its fields can change while
-- the worker runs or while paging through the answer. A line filter
-- extends the previous query without changing the earlier stage's answer.
local function replacement_query(st, prev)
  if st.find == "" then return prev end
  if st.kind == "search" or st.kind == "in" then
    return { pattern = st.find, private = st.private, regex = st.regex, word = st.word, case = st.case, lines = {} }
  end
  if not prev or (st.kind ~= "keep" and st.kind ~= "drop") then return prev end
  local lines = { table.unpack(prev.lines) }
  lines[#lines + 1] = { pattern = st.find, regex = st.regex, word = st.word, case = st.case, keep = st.kind == "keep" }
  return { pattern = prev.pattern, private = prev.private, regex = prev.regex, word = prev.word, case = prev.case, lines = lines }
end

-- The buffer named `name`, if one is open.
local function named(name)
  for _, h in ipairs(kawoosh.buf.list()) do
    if kawoosh.buf.name(h) == name then return h end
  end
end

-- A name can be reused after :bd. Only the buffer that received the
-- results may supply live excerpts or accept a delayed worker answer.
local function results_buffer(state)
  local h = named(state.results or RESULTS)
  if not state.panel_id or h == state.panel_id then return h end
end

local function result_name(id)
  local base = id == 0 and "*search*" or ("*search:" .. id .. "*")
  local name, n = base, 1
  while named(name) do
    name = "*search:" .. id .. "-" .. n .. "*"
    n = n + 1
  end
  return name
end

-- The results into the panel (Decision 11): `*search*` where a pane
-- shows it, else in a column of its own, the bar over it.
local function panel(parts, opts)
  opts.place = "column"
  -- A session brings the panel back (`on_restore` below).
  opts.restore = true
  kawoosh.multibuffer(RESULTS, parts, opts)
  -- As tall as it draws: the keys' legend wraps in a narrow pane.
  kawoosh.buf.header({ view = VIEW, field = "find" }, RESULTS)
end

-- The answer into the results: each file under a header with its
-- count, its matched lines with `search.context` around them, runs of
-- lines that meet made one, a `⋯` between those that do not.
local function refresh_hint(reason)
  -- Enter opens the source in the results and submits only in the bar.
  local action = focused_field() and "Enter" or ":search run"
  return (reason or "Filters changed") .. " · " .. action .. " to refresh"
end
local PAGE_FILES = 16
-- Unopened pages have no live excerpts. Before widening an edit to
-- include those files, check for changes in other panes too.
local function open_versions()
  local out = {}
  for _, h in ipairs(kawoosh.buf.list({ borrowed = true })) do
    local path = kawoosh.buf.path(h)
    if path then out[path] = { id = h, version = kawoosh.buf.version(h), dirty = kawoosh.buf.modified(h) } end
  end
  return out
end

-- Translate a local file back to the spelling of this search root.
local function search_path(state, canonical)
  local root = state.submitted.root
  if not canonical or not root then return end
  if state.real_root == nil then state.real_root = fs.canonical(root) or false end
  local rel = state.real_root and fs.relative(canonical, state.real_root)
  if rel then return fs.join(root, rel) end
end

-- A save can outlive its buffer. Remember it until the next root search,
-- even in a background tab or while that search is still collecting hits.
kawoosh.on_write(function(path)
  local canonical
  local function written(state)
    local versions = state.versions
    if not versions or not state.submitted then return end
    if versions[path] ~= nil then
      local tracked = versions[path] == false or versions[path].tracked
      versions[path] = { dirty = true, tracked = tracked }
      if tracked then return end
    end
    -- Only a missed write needs alias resolution. Resolve the saved
    -- path once, then translate it back to each search's spelling.
    if state.running == 1 then versions[path] = { dirty = true } end
    if canonical == nil then canonical = fs.canonical(path) or false end
    local alias = search_path(state, canonical)
    if alias and (state.running == 1 or versions[alias] ~= nil) then versions[alias] = { dirty = true } end
  end
  if not current_id then written(current) end
  for _, state in pairs(states) do written(state) end
end)

-- A modified buffer under another spelling would be absent from the
-- live excerpts. Resolve only unsaved buffers, never all result paths.
local function modified_alias(answer, now)
  local paths
  for path, buffer in pairs(now) do
    if buffer.dirty then
      if not paths then
        paths = {}
        for _, file in ipairs(answer.files) do paths[file.path] = true end
      end
      if not paths[path] and paths[search_path(current, fs.canonical(path))] then return true end
    end
  end
end

local function sources_changed(answer, page, now)
  now = now or open_versions()
  for i, file in ipairs(answer.files) do
    if not page or i < page.first or i > page.last then
      local old, new = search.versions[file.path], now[file.path]
      -- A page releases clean files borrowed solely for its excerpts.
      if old and new and old.id == new.id then
        if old.version ~= new.version then return true end
      elseif (old and old.dirty) or (new and (new.dirty or new.version > 0)) then
        return true
      end
    end
  end
  return false
end

---@class kawoosh.search_ui.PageTarget
---@field files? table[] previous answer in file order
---@field index? integer boundary in that answer
---@field previous? boolean move back from the boundary
---@field path? string anchor when restoring an example
---@field preserve? boolean follow the source caret through a filter
---@field expanded? boolean keep the full result open

local function show_page(answer, query, first, all)
  -- Floored: the parts take whole lines (a setting of 2.5 is two).
  local context = math.max(math.floor(tonumber(kawoosh.opt("search.context")) or 2), 0)
  local count = answer and #answer.files or 0
  if type(first) == "string" then first = { path = first } end
  local preserve = type(first) == "table" and first.preserve
  local expanded = type(first) == "table" and first.expanded
  if type(first) == "table" then
    -- The old page boundary can itself lose its last match. Start at
    -- the first surviving file from the requested page or those after.
    local target, positions = first, {}
    for i, file in ipairs(answer and answer.files or {}) do positions[file.path] = i end
    first = positions[target.path]
    if target.files then
      for i = target.index, #target.files do
        first = positions[target.files[i].path]
        if first then break end
      end
      -- For Prev the boundary is the current page's start. Count back
      -- from its new position, even if all 16 earlier hits disappeared.
      if target.previous then
        first = math.max(1, (first or count + 1) - PAGE_FILES)
      else
        first = first or target.index
      end
    end
  end
  first = first or 1
  if count <= PAGE_FILES then
    first = 1
  elseif first > count then
    -- The entire requested page disappeared. Stay on the last one.
    first = math.floor((count - 1) / PAGE_FILES) * PAGE_FILES + 1
  end
  if expanded then first = 1 end
  local last = (all or expanded) and count or math.min(count, first + PAGE_FILES - 1)
  local live = all and search.page
  search.page = count > PAGE_FILES and { answer = answer, query = query, first = first, last = last } or nil
  local parts = {}
  if not answer or #answer.files == 0 then
    parts[1] = (answer and "no matches" or "nothing searched yet") .. "\n"
  else
    local function add_file(fi)
      local f = answer.files[fi]
      local n = 0
      for _, l in ipairs(f.lines) do n = n + #l.cols end
      parts[#parts + 1] = (fi > first and "\n" or "") .. f.rel .. "  " .. n .. "\n"
      local runs = {}
      for _, l in ipairs(f.lines) do
        local a, b = math.max(1, l.line - context), l.line + context
        local last = runs[#runs]
        if last and a <= last[2] + 1 then
          last[2] = math.max(last[2], b)
        else
          runs[#runs + 1] = { a, b }
        end
      end
      for ri, r in ipairs(runs) do
        if ri > 1 then parts[#parts + 1] = "⋯\n" end
        parts[#parts + 1] = { path = f.path, from = r[1], to = r[2] }
      end
    end
    -- The page already open has tracked edits to its files. Splice
    -- those live excerpts between the files before and after it.
    if live then
      for fi = first, live.first - 1 do add_file(fi) end
      if live.first > first then parts[#parts + 1] = "\n" end
      parts[#parts + 1] = { current = true }
      for fi = live.last + 1, last do add_file(fi) end
    else
      for fi = first, last do add_file(fi) end
    end
  end
  -- fill_multi follows a surviving source caret on a filter change.
  -- Override it only when starting a new search or turning pages.
  panel(parts, { focus = false, line = not preserve and 2 or nil })
  if query then kawoosh.search_paint(query) end
end

local function show(stage, owner, first, completed)
  local answer, query = stage and stage.answer, stage and stage.query
  if owner.panel_id and not results_buffer(owner) then
    owner.shown, owner.page = nil, nil
    return
  end
  if owner ~= current then
    owner.pending = { answer = answer, query = query, first = first, completed = completed }
    return
  end
  if completed then search.remember(completed) end
  -- Only edits after the excerpts are built can be tracked by them.
  search.stale = answer and sources_changed(answer)
  show_page(answer, query, first)
end

local function page_by(by)
  local page = search.page
  if not page then return end
  if by < 0 and page.first == 1 then return end
  local first = math.max(1, page.first + by * PAGE_FILES)
  if first >= 1 and first <= #page.answer.files then
    -- After a page turn these excerpts no longer follow edits. Refresh
    -- their positions while the sources are still available.
    local h = results_buffer(current)
    if not h then return end
    if page.edited or kawoosh.buf.modified(h) or sources_changed(page.answer, page) then
      save_fields()
      -- A failed later stage has no answer but its fields can still be
      -- unchanged. Rerun the pipeline and page the last good answer.
      if first_changed(true) then return kawoosh.echo(refresh_hint()) end
      return search.run(1, { files = page.answer.files, index = by < 0 and page.first or first,
                             previous = by < 0 })
    end
    show_page(page.answer, page.query, first)
  end
end

local function show_all()
  local page = search.page
  if not page or not results_buffer(current) then return end
  if sources_changed(page.answer, page) then return kawoosh.echo(refresh_hint("Results changed")) end
  show_page(page.answer, page.query, 1, true)
end

local function cancel_run(state)
  state = state or current
  state.gen = state.gen + 1
  if state.token then kawoosh.search_cancel(state.token) end
  state.running, state.token = nil, nil
end

-- search.run([from]): run from the cursor (or an earlier changed
-- stage) to the last, each on the answer of the one before it. The
-- results show the last answer, or the one before a stage that failed.
---@param from? integer a stage, from 1
---@param first? string|kawoosh.search_ui.PageTarget path or previous page boundary
---@return nil
function search.run(from, first)
  save_fields()
  -- Async callbacks hold the tab they started in, even after a switch.
  local search = current
  from = math.min(from or search.cur, first_changed() or #search.stages)
  -- A replacement invalidates even the first stage's line numbers and
  -- matches. Search the updated buffers before filtering them again.
  if search.replaced or (from > 1 and sources_changed(search.stages[1].answer)) then from = 1 end
  if from == 1 then search.versions, search.real_root = open_versions(), nil end
  search.back, search.replaced = nil, nil
  -- Keep the old excerpts visible, but only the new answer may supply
  -- pages or replacement targets, even if this run is cancelled.
  search.shown, search.page, search.stale = nil, nil, nil
  -- Keep the submitted order and fields fixed even if the user edits
  -- the bar or adds another stage while a worker runs.
  local stages = { table.unpack(search.stages) }
  local inputs = kept(stages)
  inputs.root = search.root
  search.submitted = inputs
  cancel_run()
  local gen = search.gen
  local ctx = { root = search.root or fs.cwd() }
  for i = from, #stages do
    local st = stages[i]
    st.answer, st.err, st.query = nil, nil, nil
  end
  local function step(i)
    if gen ~= search.gen then return end
    if i > #stages then
      search.running, search.token = nil, nil
      -- Only a completed pipeline authorizes edits. A failed filter
      -- can still show and page through the preceding stage's matches.
      local last = stages[#stages]
      search.shown = last.answer and #last.answer.files > 0 and last.query or nil
      return show(last, search, first, inputs)
    end
    local st = stages[i]
    local previous = stages[i - 1]
    local prev = previous and previous.answer
    if i > 1 and not prev then return step(#stages + 1) end
    local kind = search.kinds[inputs[i].kind]
    st.query = replacement_query(inputs[i], previous and previous.query)
    search.running = i
    local ok, token = pcall(kind.run, prev, inputs[i], function(answer, why)
      if gen ~= search.gen then return end
      st.answer, st.err = answer, why
      if not answer then
        search.running, search.token = nil, nil
        return show(previous, search, first)
      end
      if i == 1 then
        -- Track even files that were closed when the search ran.
        for _, file in ipairs(answer.files) do
          local open = search.versions[file.path]
          if open then open.tracked = true else search.versions[file.path] = false end
        end
      end
      -- Filtering cannot recover files or matches an earlier stage
      -- never reached. Keep the original walk count on its own stage.
      if prev and prev.limited then answer.limited = true end
      step(i + 1)
    end, ctx)
    if not ok then
      st.err = tostring(token)
      search.running = nil
      return
    end
    if type(token) == "number" then search.token = token end
  end
  step(from)
end

-- ------------------------------------------------------------ the memory

-- A search run is the workspace's memory (memory.md Decision 9): a
-- `search.project` moment whose subject spells its stages and whose
-- meta keeps them, so `<Up>` in the bar walks back through the
-- searches made here, and the memory pane lists them.
local KIND = "search.project"
local function spelled(stages)
  local parts = {}
  for i, st in ipairs(stages) do
    local p = (i > 1 and st.kind .. " " or "") .. st.find
    if st.include ~= "" then p = p .. " [" .. st.include .. "]" end
    if st.exclude ~= "" then p = p .. " [!" .. st.exclude .. "]" end
    local flags = (st.regex and ".*" or "") .. (st.case == "sensitive" and "Aa" or "") ..
                  (st.word and "W" or "") .. (st.ignored and "ign" or "")
    if flags ~= "" then p = p .. " " .. flags end
    parts[i] = p
  end
  return table.concat(parts, " › ")
end

-- A completed run belongs to its submitted inputs, even if the bar
-- has changed while it was running or its tab was in the background.
---@param completed? table
---@return nil
function search.remember(completed)
  local stages = kept(completed or search.stages)
  if stages[1].find == "" then return end
  -- Keep privacy on the submitted stages, including when the panel
  -- changes tabs or the user edits the query while the job runs.
  for _, st in ipairs(stages) do
    if st.private or st.private_include or st.private_exclude then return end
  end
  pcall(kawoosh.remember, { kind = KIND, subject = spelled(stages), signals = { visits = 1 },
                            meta = { stages = stages } })
end

-- The stages a moment's meta kept, as the bar's: a kind no plugin
-- adds any more is `in`, the first is always the project's search.
local function stages_of(list)
  local stages = {}
  for j, k in ipairs(list) do
    local st = new_stage(j == 1 and "search" or (search.kinds[k.kind] and k.kind or "in"))
    for _, f in ipairs(KEPT) do
      if f ~= "kind" and k[f] ~= nil then st[f] = k[f] end
    end
    stages[j] = st
  end
  if #stages == 0 then stages[1] = new_stage("search") end
  return stages
end

-- search.earlier(by): the searches made in this workspace, newest
-- first, `by` steps back (`-1` forward); stepped back to the start, the
-- stages as they were before the walk. Put in the bar, not run.
---@param by integer steps back, negative forward
---@return nil
function search.earlier(by)
  save_fields()
  if not search.back then
    local ok, rows = pcall(kawoosh.memory, { kind = KIND, workspace = true, limit = 50 })
    rows = ok and rows or {}
    table.sort(rows, function(a, b) return (a.last or 0) > (b.last or 0) end)
    search.back = { rows = rows, i = 0, now = kept(search.stages) }
  end
  local b = search.back
  local i = math.max(0, math.min(#b.rows, b.i + by))
  if i == b.i then return kawoosh.echo(by > 0 and "no earlier search here" or "back at the search as it was") end
  b.i = i
  local from = i == 0 and b.now or ((b.rows[i].meta or {}).stages or {})
  search.stages, search.cur = stages_of(from), 1
  load_fields()
end

-- search.restore(stages): a search kept in the memory back in the bar
-- — opened for it, from the workspace's root — and run.
---@param stages? { kind?: string, find?: string, include?: string, exclude?: string, regex?: boolean, case?: "smart"|"sensitive", word?: boolean, ignored?: boolean }[] as the memory kept them
---@return nil
function search.restore(stages)
  search.stages, search.cur = stages_of(stages or {}), 1
  search.open()
  search.run(1)
end

kawoosh.on_memory_open(KIND, function(row) search.restore((row.meta or {}).stages) end)

-- The panel a session brought back — `*search*`, empty — filled again:
-- the last search made in this workspace back in the bar, and run, so
-- the results are as they are now; the bar alone when there was none.
local function restore_panel()
  search.root = fs.cwd()
  local ok, rows = pcall(kawoosh.memory, { kind = KIND, workspace = true, limit = 50 })
  rows = ok and rows or {}
  table.sort(rows, function(a, b) return (a.last or 0) > (b.last or 0) end)
  local last = rows[1] and (rows[1].meta or {}).stages
  search.stages, search.cur = stages_of(last or {}), 1
  panel({ "nothing searched yet\n" }, { focus = false })
  load_fields()
  if search.stages[1].find ~= "" then search.run(1) end
end
kawoosh.on_restore(function(name)
  if name == "*search*" or name:match("^%*search:[%d%-]+%*$") then restored[name] = true end
end)

-- ------------------------------------------------------------ opening

-- search.open([pattern[, root]]): the panel — where it is on show, else
-- a column of its own beside the pane the keys are on, the pane its
-- `<CR>` opens files in — the find field with the keys; a pattern given
-- is the first stage's and runs at once.
---@param pattern? string
---@param root? string where it starts; the working directory by default
---@return nil
function search.open(pattern, root)
  -- Where it starts is asked each time: the workspace's root, or what
  -- `here` said — never what the last search was left at.
  search.root = root or fs.cwd()
  search.back = nil
  -- The results as they were, or the empty panel.
  local existing = results_buffer(current)
  if not existing then
    -- :bd destroyed the live excerpts. Retain the inputs but drop the
    -- associated pages and counts until a new search fills the panel.
    cancel_run()
    search.panel_id, search.versions, search.pending = nil, nil, nil
    search.shown, search.page, search.replaced, search.submitted = nil, nil, nil, nil
    for _, st in ipairs(search.stages) do st.answer, st.err, st.query = nil, nil, nil end
  end
  panel(not existing and { "nothing searched yet\n" } or nil, {})
  if pattern and pattern ~= "" then
    search.cur = 1
    search.stages[1].find = pattern
  end
  load_fields()
  kawoosh.field_focus(VIEW, "find")
  if pattern and pattern ~= "" then search.run(1) end
end

-- search.close(): the panel's pane closed — the results kept, the
-- search running stopped — and the keys back where it was asked from.
---@return nil
function search.close()
  save_fields()
  search.live = false
  cancel_run()
  kawoosh.field_focus(VIEW, nil)
  kawoosh.cmd("close")
end

-- search.replace([one]): the matches the results show replaced by the
-- replace field's text (`$1` a group's when the pattern is a regex) —
-- every one, or with `one` the one at the results' caret, the caret
-- then on the next — as one change, which `u` in the results takes
-- back from each file; `:w` there writes them.
---@param one? boolean only the match at the results' caret
---@return nil
function search.replace(one)
  local owner = current
  if search.running then return kawoosh.echo("searching… wait for the results before replacing") end
  save_fields()
  local q = search.shown
  if not q or not results_buffer(owner) then return kawoosh.echo(refresh_hint("nothing to replace")) end
  -- A stage switch and a replacement can arrive in one batch, before
  -- save_fields can read edits made to the newly loaded stage.
  if not search.live or first_changed() then return kawoosh.echo(refresh_hint()) end
  -- The count goes stale only when something was replaced: a refused
  -- or empty replace leaves it as the search said it.
  local gen = search.gen
  local page = search.page
  if search.stale then return kawoosh.echo(refresh_hint("Results changed")) end
  local now = not one and open_versions()
  if now and modified_alias(search.stages[#search.stages].answer, now) then
    return kawoosh.echo("Results changed · save edits under the other path and refresh")
  end
  if not one and page and (page.first > 1 or page.last < #page.answer.files) then
    if sources_changed(page.answer, page, now) then return kawoosh.echo(refresh_hint("Results changed")) end
    -- Replace-all and its single undo operate on the entire multibuffer.
    show_page(page.answer, q, 1, true)
  end
  kawoosh.search_replace({ buffer = RESULTS, pattern = q.pattern, regex = q.regex, word = q.word,
                           case = q.case, lines = q.lines, one = one or false,
                           with = kawoosh.field_text(VIEW, "replace") or "" },
                         function(done)
                           if done and owner.gen == gen then owner.replaced = true end
                         end)
end

-- The bar's count (the view's, below), for the state too.
local status_text

-- search.state(): the bar as it stands — `stages` (each `kind`,
-- `find`, `include`, `exclude`, the flags, `files` and `matches` of
-- its answer, `capped` when its walk stopped at the cap, `err`),
-- `cur`, `running`, `root`, `status` (the count as the bar draws it),
-- and `replaced` when a replace has made the count stale — for a
-- test, a status line.
---@return { stages: { kind: string, find: string, include: string, exclude: string, regex: boolean, case: string, word: boolean, ignored: boolean, err?: string, files?: integer, matches?: integer, capped?: boolean }[], cur: integer, running?: integer, root?: string, replaced: boolean, status: string }
function search.state()
  local out = { cur = search.cur, running = search.running, root = search.root,
                replaced = search.replaced or false, status = (status_text()), stages = {} }
  for i, st in ipairs(search.stages) do
    out.stages[i] = { kind = st.kind, find = st.find, include = st.include, exclude = st.exclude,
                      regex = st.regex, case = st.case, word = st.word, ignored = st.ignored, err = st.err,
                      files = st.answer and #st.answer.files or nil,
                      matches = st.answer and st.answer.matches or nil,
                      capped = st.answer and st.answer.capped or nil }
  end
  return out
end

-- ------------------------------------------------------------ the view

local function chip(t, label, on, kind)
  return row { pad = { x = 6 }, height = ROW_H - 2, radius = 4, cross_align = "center",
    bg = on and t.accent or t.sunken, hover_bg = not on and t.surface or nil,
    on_click = { kind = kind },
    text(label, { family = "$editor", size = SMALL, color = on and t.bg or t.muted, wrap = "none" }) }
end

-- The bar's count, and the colour it is drawn in: `searching…`, a
-- stage's error, the matches and files — and, when a walk stopped at
-- its cap (the first stage's, which a later one searches inside), how
-- many files it read (Decision 14).
function status_text()
  local st = search.stages[search.cur]
  local last = search.stages[#search.stages]
  if search.running then return "searching…", "muted" end
  if not last then return refresh_hint("No search yet"), "faint" end
  save_fields()
  if (search.shown or last.answer) and first_changed() then return refresh_hint(), "muted" end
  for _, s in ipairs(search.stages) do
    if s.err then return s.err, "danger" end
  end
  local a = last.answer or st.answer
  if not a then return refresh_hint("No search yet"), "faint" end
  if search.stale then return refresh_hint("Results changed"), "muted" end
  -- The count is the answer's from before: the results show the text.
  if search.replaced then return refresh_hint("replaced"), "muted" end
  local files = #a.files
  local s = a.matches .. (a.matches == 1 and " match" or " matches") .. " in " .. files ..
            (files == 1 and " file" or " files")
  -- Later stages inherit incompleteness. Name the first stage that
  -- stopped, even when a filter leaves the final count at zero.
  for i, stage in ipairs(search.stages) do
    local answer = stage.answer
    if answer and (answer.capped or answer.limited) then
      local walked = answer.capped and (answer.walked or answer.searched)
      if #search.stages > 1 then
        local where = ("stage %d %s"):format(i, stage.kind)
        if walked then where = where .. ", " .. walked .. " files" end
        s = s .. " (partial: " .. where .. ")"
      elseif walked then
        s = s .. " (stopped: the walk's first " .. walked .. " files)"
      else
        s = s .. " (stopped: more)"
      end
      break
    end
  end
  return s, "muted", true
end

local example_ready = false
local function status(t)
  local s, color, ready = status_text()
  -- Which-key may describe the selection only for a current answer.
  ready = ready == true and search.shown ~= nil
  if ready ~= example_ready then
    example_ready = ready
    kawoosh.fact("search:example", ready)
  end
  return text(s, { size = SMALL, color = t[color], wrap = "none" })
end

-- The stages, a row of their own once there is more than one to walk:
-- with one, its chip said again what the find field and the count say.
local function trail(ctx)
  local t = ctx.env.theme
  local r = row { width = "grow", height = ROW_H, gap = 4, cross_align = "center", clip = true }
  for i, st in ipairs(search.stages) do
    if i > 1 then r[#r + 1] = ctx.icon("chevron-right", { size = SIZE, color = t.faint }) end
    -- The cursor's stage as its field reads now, the others as kept.
    local find = i == search.cur and kawoosh.field_text(VIEW, "find") or st.find
    local label = (i > 1 and (search.kinds[st.kind].title or st.kind) .. " " or "") ..
                  (find ~= "" and find or "…")
    local n = st.answer and ("  " .. #st.answer.files) or ""
    local cur = i == search.cur
    local chip = row { pad = { x = 6 }, height = ROW_H - 2, radius = 4, gap = 6, cross_align = "center",
      bg = cur and t.selection or nil, hover_bg = not cur and t.sunken or nil,
      on_click = { kind = "stage", i = i },
      text({ { label, color = st.err and t.danger or (cur and t.fg or t.muted) }, { n, color = t.faint } },
           { family = "$editor", size = SIZE, wrap = "none" }) }
    -- Its own way out.
    chip[#chip + 1] = row { pad = 1, radius = 3, hover_bg = t.surface,
      on_click = { kind = "unstage", i = i },
      ctx.icon("close", { size = SMALL, color = t.faint }) }
    r[#r + 1] = chip
  end
  return r
end

-- At the globs' end: where the search starts when not the workspace's
-- root, and the way to the legend.
local function tail(ctx)
  local t = ctx.env.theme
  local out = {}
  local root = search.root and search.root ~= fs.cwd() and ("in " .. fs.form(search.root, "relative") .. "/") or nil
  if root then
    out[#out + 1] = row { min_width = 0, text(root, { size = SMALL, color = t.faint, ellipsis = true }) }
  end
  -- The way to the legend (every pane's, `<A-/>`): a click flips it too.
  out[#out + 1] = row { on_click = { kind = "close" }, ctx.keys("<C-c>", { size = NOTE }), text("close", { size = NOTE, color = t.muted }) }
  out[#out + 1] = ctx.legend_toggle({ size = NOTE })
  return out
end

-- The keys, small and dim, under the rest: one key a hint — a run of
-- keys under one label (`⌥R ⌥C ⌥W ⌥G regex case word ignored`) read
-- ambiguously. Drawn as caps, wrapped at the pane's width between
-- hints, never inside one (`ctx.legend`); under the bar only while
-- the pane's legend is whole, its way there at the trail's end.
local HINTS = {
  { "<CR>", "search" }, { "<A-CR>", "replace all" }, { "<Tab>", "next field" }, { "<S-Tab>", "previous field" },
  { "<Up>", "earlier search" }, { "<Down>", "later search" },
  { "<A-r>", "regex" }, { "<A-c>", "case" }, { "<A-w>", "whole word" }, { "<A-g>", "ignored files" },
  { "<leader>sk", "keep selection" }, { "<leader>sd", "drop selection" },
  { "<A-a>", "add stage" }, { "<A-k>", "stage kind" }, { "<A-x>", "remove stage" },
  { "<A-h>", "previous stage" }, { "<A-l>", "next stage" },
  { "<Esc>", "to results" }, { "<C-S-j>", "to results" }, { "<C-S-k>", "back up" }, { "<C-c>", "close" },
}
local function hints(ctx)
  local items = HINTS
  if kawoosh.opt("keys.hints") then
    items = { table.unpack(HINTS) }
    items[1] = { "<CR>", "search in bar, open in results" }
    items[2] = { "<A-CR>", "replace all in bar, one in results" }
  end
  return ctx.legend(items, { size = NOTE, toggle = false })
end

kawoosh.view(VIEW, function(ctx)
  local t = ctx.env.theme
  sizes(ctx.metrics)
  local st = search.stages[search.cur]
  search.live = true
  search.panel_id = search.panel_id or named(RESULTS)
  local kind = search.kinds[st.kind]
  local find = ctx.field { name = "find", placeholder = "search", size = SIZE, width = "grow" }
  local replace = ctx.field { name = "replace", placeholder = "e.g. new_name, $1 with .*", size = SIZE, width = "grow" }
  local include = ctx.field { name = "include", placeholder = "e.g. src/*.[ts,tsx], tests/", size = SIZE, width = "grow" }
  local exclude = ctx.field { name = "exclude", placeholder = "e.g. *__test__*, vendor", size = SIZE, width = "grow" }
  -- Two rows, the fewest that hold the fields: the pattern with its
  -- toggles, the replacement and the count, the globs with the way to
  -- the keys — two fields a row, one over the other; the stages'
  -- row under them once there are stages to walk.
  local head = row { width = "grow", height = ROW_H + 2, gap = 6, cross_align = "center",
    text(search.cur > 1 and (kind.title or st.kind) or "find", { size = SIZE, color = t.accent, wrap = "none" }),
    find,
    chip(t, ".*", st.regex, "regex"),
    chip(t, "Aa", st.case == "sensitive", "case"),
    chip(t, "W", st.word, "word"),
    chip(t, "ign", st.ignored, "ignored"),
    text("replace", { size = SIZE, color = t.muted, wrap = "none" }),
    replace,
    status(t),
  }
  local globs = row { width = "grow", height = ROW_H + 2, gap = 6, cross_align = "center",
    text("include", { size = SIZE, color = t.muted, wrap = "none" }), include,
    text("exclude", { size = SIZE, color = t.muted, wrap = "none" }), exclude }
  for _, n in ipairs(tail(ctx)) do globs[#globs + 1] = n end
  -- The stages and the legend only when there is something to show:
  -- the bar as tall as it draws, so the results take back the rows.
  local bar = column { width = "grow", pad = { x = 8, y = 4 }, gap = 2, clip = true, bg = t.surface,
    head, globs }
  local page = search.page
  if page and page.last - page.first + 1 < #page.answer.files then
    if search.panel_id and kawoosh.buf.modified(search.panel_id) then page.edited = true end
    bar[#bar + 1] = row { gap = 8, cross_align = "center",
      chip(t, "‹", false, "prev-page"),
      text(("files %d–%d of %d"):format(page.first, page.last, #page.answer.files), { size = NOTE, color = t.muted }),
      chip(t, "›", false, "next-page"),
      chip(t, "show all", false, "all-pages") }
  end
  if #search.stages > 1 then bar[#bar + 1] = trail(ctx) end
  -- `hints` is nothing while the pane's legend is compact.
  local legend = hints(ctx)
  if legend then bar[#bar + 1] = legend end
  return bar
end, function(ev)
  if ev.kind == "close" then
    search.close()
  elseif ev.kind == "prev-page" then page_by(-1)
  elseif ev.kind == "next-page" then page_by(1)
  elseif ev.kind == "all-pages" then show_all()
  elseif ev.kind == "unstage" and ev.i then
    search.remove(ev.i)
  elseif ev.kind == "stage" and ev.i then
    search.go(ev.i)
  elseif ev.kind == "regex" or ev.kind == "case" or ev.kind == "word" or ev.kind == "ignored" then
    search.flip(ev.kind)
  end
end, { session = false })

-- ------------------------------------------------------------ the verbs

-- search.go(i): stage `i` (from 1) to the fields.
---@param i integer
---@return nil
function search.go(i)
  if i < 1 or i > #search.stages then return end
  save_fields()
  search.cur = i
  load_fields()
  kawoosh.field_focus(VIEW, focused_field() or "find")
end

-- search.flip(what): one of the cursor's stage's flags flipped.
---@param what "regex"|"case"|"word"|"ignored"
---@return nil
function search.flip(what)
  local st = search.stages[search.cur]
  if what == "case" then
    st.case = st.case == "sensitive" and "smart" or "sensitive"
  else
    st[what] = not st[what]
  end
end

-- search.add(): an `in` stage after the cursor's, the fields on it.
---@return nil
function search.add()
  save_fields()
  table.insert(search.stages, search.cur + 1, new_stage("in"))
  search.cur = search.cur + 1
  load_fields()
  kawoosh.field_focus(VIEW, "find")
end

local function filter_position()
  if kawoosh.buf.name() ~= RESULTS then return end
  local page = search.page
  local answer = search.stages[#search.stages].answer
  if answer then
    return { files = answer.files, index = page and page.first or 1, preserve = true,
             expanded = page and page.first == 1 and page.last == #answer.files }
  end
end

-- search.remove([i]): stage `i` (the cursor's) taken out and the stages
-- after it run again on the one before it; the only stage is emptied.
---@param i? integer from 1
---@return nil
function search.remove(i)
  save_fields()
  i = i or search.cur
  if #search.stages == 1 then
    cancel_run()
    search.stages[1] = new_stage("search")
    search.submitted, search.shown, search.replaced, search.back = nil, nil, nil, nil
    load_fields()
    show_page(nil, nil)
    return
  end
  local position = filter_position()
  local origin = search.stages[i].origin
  if position and origin then position = origin end
  table.remove(search.stages, i)
  search.stages[1].kind = "search"
  if search.cur > i or search.cur > #search.stages then search.cur = search.cur - 1 end
  search.cur = math.max(search.cur, 1)
  load_fields()
  search.run(math.min(i, #search.stages), position)
end

-- The cursor's stage's kind, round the kinds a later stage can be.
---@return nil
function search.cycle()

  if search.cur == 1 then return kawoosh.echo("the first stage searches the project") end
  local st = search.stages[search.cur]
  local later = {}
  for _, k in ipairs(search.order) do if k ~= "search" then later[#later + 1] = k end end
  for i, k in ipairs(later) do
    if k == st.kind then st.kind = later[i % #later + 1] return end
  end
  st.kind = later[1]
end

local function field_step(by)
  local f = focused_field() or "find"
  local i = 1
  for j, name in ipairs(FIELDS) do if name == f then i = j end end
  i = (i - 1 + by) % #FIELDS + 1
  kawoosh.field_focus(VIEW, FIELDS[i])
end

-- ------------------------------------------------------------ commands

local at = {}
-- The bar's keys are its own (docs/design/local-maps.md): each field's.
-- With no field under them the keys are the results'.
for _, f in ipairs(FIELDS) do at[#at + 1] = { view = VIEW, field = f } end
local function on(name, fn, doc)
  kawoosh.command("search " .. name, fn, { when = { PANE_FACT }, doc = doc })
end
on("page next", function() page_by(1) end, "show the next files in the project results")
on("page prev", function() page_by(-1) end, "show the previous files in the project results")
on("page all", show_all, "open editable excerpts from every matching file")
on("run", function() search.run() end, "run the cursor's stage and every one after it")
on("query", function() kawoosh.field_focus(VIEW, "find") end, "the keys to the pattern's field")
on("field next", function() field_step(1) end, "the keys to the next field")
on("field prev", function() field_step(-1) end, "the keys to the previous field")
on("regex", function() search.flip("regex") end, "the stage's pattern a regex, or its text")
on("case", function() search.flip("case") end, "the stage's pattern matches case, or smart case")
on("whole word", function() search.flip("word") end, "the stage's pattern a whole word, or anywhere")
on("ignored", function() search.flip("ignored") end, "ignored and hidden files searched too, or not")
on("stage add", function() search.add() end, "a stage after the cursor's, searching what it found")
on("stage remove", function() search.remove() end, "the cursor's stage taken out")
on("stage kind", function() search.cycle() end, "the cursor's stage's kind: in, keep, drop")
on("stage next", function() search.go(search.cur + 1) end, "the next stage to the fields")
on("stage prev", function() search.go(search.cur - 1) end, "the previous stage to the fields")
on("replace all", function() search.replace(false) end,
   "every match the results show replaced by the replace field's text, as one change")
on("replace one", function() search.replace(true) end,
   "the match at the results' caret replaced by the replace field's text, the caret to the next")
on("close", function() search.close() end, "close the search's panel, its results kept for the next")
on("earlier", function() search.earlier(1) end, "the search made before this one here, in the bar")
on("later", function() search.earlier(-1) end, "the search made after this one here, in the bar")
on("results", function()
  save_fields()
  kawoosh.field_focus(VIEW, nil)
end, "the keyboard down to the search's results")

-- Whether `len` bytes from offset `at` of the focused buffer, on one
-- line, touch what its pane masks (docs/design/secrets.md Decision 9):
-- the line as drawn (`shown_lines`) and as it is part where the first
-- mask starts, and a selection reaching past that is a secret's. Any
-- buffer's: a mask is not a private buffer's alone (a key in a YAML
-- file).
local function masked(at, len)
  local before = kawoosh.buf.slice(0, at)
  local ln = select(2, before:gsub("\n", "")) + 1
  local col = #(before:match("[^\n]*$") or "")
  local raw = kawoosh.buf.line(ln) or ""
  local shown = kawoosh.buf.shown_lines(ln, ln)[1] or ""
  local same = 0
  while same < #raw and raw:byte(same + 1) == shown:byte(same + 1) do same = same + 1 end
  return raw ~= shown and col + len > same
end

-- The visual selection's first line — a match is on one line — and
-- visual mode left; nil outside it.
local function selected(single_line)
  if kawoosh.mode() ~= "visual" then return nil end
  local sel = (kawoosh.buf.selections() or {})[1]
  for _, s in ipairs(kawoosh.buf.selections() or {}) do
    if s.primary then sel = s end
  end
  if not sel then return nil end
  local a, z = math.min(sel.anchor, sel.head), math.max(sel.anchor, sel.head)
  -- For V, a caret on the line break still selects that line. Check
  -- for crossed lines before including the head's grapheme (possibly CRLF).
  local text
  if sel.linewise then
    local span = kawoosh.buf.slice(a, z)
    if span:find("\n", 1, true) then
      a = #(kawoosh.buf.slice(0, a):match("^.*\n") or "")
      text = kawoosh.buf.slice(a, z)
    else
      local line = kawoosh.buf.cursor().line
      a = kawoosh.buf.offset(line)
      text = kawoosh.buf.line(line) or ""
    end
  else
    text = kawoosh.buf.slice(a, sel.visual_end or z + 1)
  end
  if single_line and text:find("\n", 1, true) then
    kawoosh.echo("select an example on one line")
    return nil
  end
  kawoosh.cmd("normal")
  -- Only a CR immediately before the selected LF is part of a break.
  text = text:match("^([^\n]-)\r?\n") or text
  if text ~= "" and masked(a, #text) then
    kawoosh.echo("a masked value is no pattern: the field would show it")
    return nil
  end
  return text ~= "" and text or nil
end

-- Search by example. Append to the answer being read, even if an
-- earlier stage is in the bar. Refresh from the root so edits in the
-- results cannot leave the new filter working from stale line numbers.
local function example(kind)
  if kawoosh.mode() ~= "visual" or kawoosh.buf.name() ~= RESULTS then
    return kawoosh.echo("select an example in search results")
  end
  save_fields()
  if search.running then return kawoosh.echo("searching… wait for the results before filtering") end
  if not search.live or not search.shown or first_changed() then return kawoosh.echo(refresh_hint()) end
  local pattern = selected(true)
  if not pattern then return end
  local position = filter_position()
  local stage = new_stage(kind)
  if position then
    stage.origin = { path = position.files[position.index].path, preserve = true, expanded = position.expanded }
    -- Dropping the selected match deliberately removes its destination.
    if kind == "drop" then position.preserve = false end
  end
  stage.private = kawoosh.buf.private() or nil
  stage.find, stage.case = pattern, "sensitive"
  table.insert(search.stages, stage)
  search.cur = #search.stages
  load_fields()
  search.run(1, position)
end
on("keep example", function() example("keep") end, "keep matching lines containing the selected text")
on("drop example", function() example("drop") end, "drop matching lines containing the selected text")
kawoosh.map("v", "<leader>sk", "search keep example", { when = { PANE_FACT } })
kawoosh.map("v", "<leader>sd", "search drop example", { when = { PANE_FACT } })

-- From visual mode the selection is the pattern, put in the field and
-- not run yet; a PATTERN given runs at once.
local function open_from(ctx, root)
  local seed = selected()
  if seed then
    search.cur = 1
    search.stages[1].private = ctx.private or kawoosh.buf.private() or nil
    search.stages[1].find = seed
    return search.open(nil, root)
  end
  local pattern = table.concat(ctx.args or {}, " ")
  if pattern ~= "" then search.stages[1].private = ctx.private or nil end
  search.open(pattern, root)
end

kawoosh.command("search project", function(ctx)
  open_from(ctx)
end, { args = { "text..." }, aliases = { "grep" },
       doc = "search the project: the bar, PATTERN searched at once when given" })
kawoosh.command("search here", function(ctx)
  local root = kawoosh.picker and kawoosh.picker.here and kawoosh.picker.here() or fs.cwd()
  open_from(ctx, root)
end, { args = { "text..." }, doc = "search from the file's directory: the bar, PATTERN searched at once when given" })

for _, w in ipairs(at) do
  for _, mode in ipairs { "i", "n" } do
    kawoosh.map(mode, "<CR>", "search run", w)
    kawoosh.map(mode, "<Tab>", "search field next", w)
    kawoosh.map(mode, "<S-Tab>", "search field prev", w)
    kawoosh.map(mode, "<C-c>", "search close", w)
    kawoosh.map(mode, "<C-j>", "search results", w)
    kawoosh.map(mode, "<Up>", "search earlier", w)
    kawoosh.map(mode, "<Down>", "search later", w)
  end
  kawoosh.map("n", "<Esc>", "search results", w)
end
for _, m in ipairs { "i", "n" } do
  for _, w in ipairs(at) do
    kawoosh.map(m, "<A-r>", "search regex", w)
    kawoosh.map(m, "<A-c>", "search case", w)
    kawoosh.map(m, "<A-w>", "search whole word", w)
    kawoosh.map(m, "<A-g>", "search ignored", w)
    kawoosh.map(m, "<A-a>", "search stage add", w)
    kawoosh.map(m, "<A-x>", "search stage remove", w)
    kawoosh.map(m, "<A-k>", "search stage kind", w)
    kawoosh.map(m, "<A-h>", "search stage prev", w)
    kawoosh.map(m, "<A-l>", "search stage next", w)
    kawoosh.map(m, "<A-CR>", "search replace all", w)
    -- Every pane's legend key (`legend`), from the bar's fields too.
    kawoosh.map(m, "<A-/>", "legend", w)
  end
end

for _, mode in ipairs { "n", "v" } do
  kawoosh.map(mode, "<leader>ss", "search project")
  kawoosh.map(mode, "<leader>sS", "search here")
  kawoosh.map(mode, "<D-S-f>", "search project")
end
-- In the results: the file at the caret, in the pane the search was
-- asked for from — the panel wears its bar, so `multi open` leaves it.
local results = { language = "multibuffer" }
kawoosh.map("n", "<CR>", "multi open", results)
-- Zed's: the file under each caret — the primary's shown, the rest opened.
kawoosh.map("n", "g<Space>", "multi open", results)
-- In a column of its own, beside the panel.
kawoosh.map("n", "<C-v>", "multi open beside", results)
-- The bar's `<A-CR>` replaces every match; the results' the one at the
-- caret, as their `<CR>` opens the one file (Decision 12).
kawoosh.map("n", "<A-CR>", "search replace one", { when = { PANE_FACT } })
on("remove filter", function()
  if #search.stages > 1 then search.remove() end
end, "remove the current filter from results")
kawoosh.map("n", "<A-x>", "search remove filter", { when = { PANE_FACT } })

-- Field buffers are a view's, so save their text before changing the
-- active tab. Results buffers have separate names and never alias a
-- second tab's multibuffer. Reordering keeps the same stable IDs.
kawoosh.on_tabs(function()
  local alive, active = {}, nil
  for _, tab in ipairs(kawoosh.tabs()) do
    alive[tab.id] = true
    if tab.active then active = tab.id end
  end
  if active == nil then return end
  if active ~= current_id then
    save_fields()
    current.replacement = kawoosh.field_text(VIEW, "replace") or ""
    if current_id ~= nil then states[current_id] = current end
    current = states[active] or setmetatable({ stages = { new_stage("search") }, cur = 1, gen = 0 },
                                           { __index = shared })
    states[active], current_id = current, active
    -- Session tab IDs are new. Adopt the result buffer actually restored
    -- in this tab instead of interpreting its old ID as today's owner.
    if not current.results then
      for _, pane in ipairs(kawoosh.panes()) do
        local name = pane.buffer and kawoosh.buf.name(pane.buffer)
        if name and restored[name] then current.results = name; break end
      end
    end
    RESULTS = current.results or result_name(active)
    current.results = RESULTS
    load_fields()
    kawoosh.field_set(VIEW, "replace", current.replacement or "")
    if restored[RESULTS] then
      restored[RESULTS] = nil
      restore_panel()
    end
    if current.pending then
      local pending = current.pending
      current.pending = nil
      if results_buffer(current) then
        if pending.completed then search.remember(pending.completed) end
        search.stale = pending.answer and sources_changed(pending.answer)
        show_page(pending.answer, pending.query, pending.first)
      end
    end
  end
  for id, state in pairs(states) do
    if not alive[id] then
      cancel_run(state)
      states[id] = nil
    end
  end
end)
