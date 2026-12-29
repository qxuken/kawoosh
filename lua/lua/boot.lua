-- kawoosh's Lua bootstrap: the one kui extension the editor loads, and
-- the `kawoosh` API's Lua half. The Rust half seeds `kawoosh` with the
-- functions that cross the boundary (reads from a published snapshot,
-- writes as queued messages — kui.md D6, mvp.md D8); this file adds the
-- verbs built on them and the dispatch kui calls into.

kawoosh = kawoosh or {}
kawoosh._views = {}
kawoosh._handlers = {}
kawoosh._commands = {}
-- The views native extensions draw, by name: the namespace each is under.
kawoosh._native = {}
-- Every plugin is a kui extension of its own over this one state
-- (docs/design/plugin-extensions.md Decision 1), under its name as
-- namespace: the namespaces met, in no order, moved count first; each
-- Lua view's plugin; and what each plugin contributes to the shell's
-- slots (Decision 3), as kui reads it and as it draws.
kawoosh._plugins = {}
kawoosh._plugins_gen = 0
kawoosh._view_plugin = {}
kawoosh._contributions = {}
kawoosh._contributed = {}
kawoosh._writers = {}
kawoosh._changers = {}
kawoosh._restorers = {}
kawoosh._openers = {}
kawoosh._transient = {}
kawoosh._here = {}
kawoosh._paths = {}
kawoosh._scrollers = {}
kawoosh._settings_hooks = {}
kawoosh._watches = {}
kawoosh._tools = {}
kawoosh._nonce = 0

-- `pcall(fn, ...)` for a plugin's function, its time charged to the
-- file that defined it while kui measures (lua/src/prof.rs, reported as
-- `plugin NAME` on kui's recording);
-- `pcall` itself otherwise. Every call into a plugin from here goes
-- through it.
local plugin_of = setmetatable({}, { __mode = "k" })
local function left(...)
  kawoosh._prof_leave()
  return ...
end
local function timed(fn, ...)
  -- Plugin code running outside a view's function — a command, a
  -- handler, a hook, a callback — may have changed what a view draws
  -- from; the shell reads the flag a frame (`take_ran_outside`) and
  -- vouches for no view that frame (docs/design/lua-boundary.md
  -- Decision 10).
  if not kawoosh._view_reads then kawoosh._ran_outside = true end
  if not kawoosh._profiling or type(fn) ~= "function" then return pcall(fn, ...) end
  local name = plugin_of[fn]
  if not name then
    name = kawoosh._plugin_of(fn)
    plugin_of[fn] = name
  end
  kawoosh._prof_enter(name)
  return left(pcall(fn, ...))
end

---@alias kawoosh.Mode
---| "n" # normal
---| "normal"
---| "i" # insert
---| "insert"
---| "v" # visual
---| "visual"
---| "o" # operator pending
---| "op"
---| "operator"
---| "p" # pane mode
---| "pane"

---What a command's function is given.
---@class kawoosh.Ctx
---@field count integer the count typed, 1 when none
---@field counted boolean a count was typed: `1j` and not `j`
---@field args string[] the arguments, a "path" one absolute
---@field public private boolean the command prompt contained concealed input
---@field text? string the text produced by the key that ran the command
---@field form "run"|"bang"|"query" how it was spelled: `:x`, `:x!`, `:x?`
---@field bang boolean
---@field query boolean
---@field pane integer the id of the pane the keyboard is in

---@class kawoosh.CommandOpts
---@field args? string|string[] one kind per position: "path", "buffer", "command", "option", "tool", "view", "text", the last with "..." for the rest
---@field aliases? string|string[] the ex spellings, `{ "o" }`
---@field bang? string|true what `!` means; without one `:name!` is refused
---@field query? string|true what `?` means
---@field when? string|string[] facts that must hold, `{ "language:dir", "!terminal" }`
---@field doc? string one line on what it does
---@field jump? boolean the move it makes is a jump however near

-- kawoosh.command(name, fn[, opts]): a named command, callable from a
-- keymap, the command line, or Rust. A name of two words is a
-- subcommand (`"dir cd"` runs as `:dir cd`, completes under `:dir`).
-- `fn(ctx)` gets { count = n, counted = (a count was typed: `1j` and
-- not `j`), args = {...}, form = "run" | "bang" |
-- "query", bang = bool, query = bool, text = the text produced by the
-- key that ran it (nil from the command line), pane = the id of the
-- pane the keyboard is in — a view's `ctx.pane` when it is one }. `opts`:
--   args    what the arguments are, one kind per position — "path",
--           "buffer", "command", "option", "tool", "view", "text" — the
--           last with "..." for the rest: a "path" reaches `fn` absolute
--           (`~`, `..`, the working directory resolved), and the command
--           line completes each kind.
--   aliases the ex spellings, `{ "o" }`.
--   bang    a line on what `!` means; without one `:name!` is refused.
--   query   the same for `?`.
--   when    facts that must hold, `{ "language:dir", "!terminal" }` —
--           the engine's `visual`, `modified`, `file`, `readonly`, `buffer:NAME`,
--           `language:NAME`, `field` (a one-line input has the keys:
--           the command line, a pane's query), `field:NAME`, `prompt`
--           (the command line or a search); the shell's `store`,
--           `lsp`, `editor`, `terminal`, `lua`, `dock`; or one a plugin
--           published with `kawoosh.fact`. The command line refuses
--           with the reason.
--   doc     one line on what it does.
--   jump    true: the move it makes is a jump however near, on the
--           tab's list for `<C-o>` (docs/design/jumps.md).
-- `kawoosh.commands()` lists every command's spec as such a table;
-- `kawoosh.can(name)` is true, or the reason it cannot run now.
---@param name string
---@param fn fun(ctx: kawoosh.Ctx)
---@param opts? kawoosh.CommandOpts
---@return nil
function kawoosh.command(name, fn, opts)
  kawoosh._commands[name] = fn
  kawoosh._register(name, opts)
end

-- kawoosh.language(name[, opts]) (Rust): a language of your own, or
-- a builtin's replaced — its files, and its grammar from a shared
-- library as `tree-sitter build` makes one. `opts`:
--   extensions, filenames, shebangs   what detects it: `{ "zig" }`,
--           `{ "build.zig.zon" }`, `{ "zig" }` for a `#!` line.
--   aliases other spellings — a fence's ` ```zg `.
--   path    the library, a directory holding it (a grammar's checkout
--           after `tree-sitter build`), or its path without the
--           extension; `~` is home. Nothing said: `parsers/<name>.<ext>`
--           under the config directory (`~/.config/kawoosh`), and
--           nothing there is a language of files alone.
--   symbol  when it is not `tree_sitter_<name>`.
--   highlights, injections   the query files. Nothing said:
--           `queries/<name>/*.scm` under the config directory, else the
--           checkout's `queries/`.
-- A path that leads nowhere, a symbol the library lacks, a grammar
-- built for another tree-sitter, a query that does not compile: a
-- warning, and the language goes in without colours. The newest
-- registration wins a file name or a spelling.
--
-- The place `opts` gives a map of its own (docs/design/local-maps.md),
-- as the fact that says where it holds; nil for a global map.
local function scope_of(opts)
  if type(opts) ~= "table" then return nil end
  if opts.scope then return opts.scope end
  if opts.field then
    if opts.view then return "field:lua:" .. opts.view .. "/" .. opts.field end
    return "field:" .. opts.field
  end
  if opts.view then return "lua:" .. opts.view end
  local b = opts.buffer
  if b == true then b = kawoosh.buf.current() end
  if type(b) == "number" then return string.format("buffer#%d", b) end
  if type(b) == "string" then return "buffer:" .. b end
  if opts.language then return "language:" .. opts.language end
  return nil
end

---Where a map holds (docs/design/local-maps.md), and when.
---@class kawoosh.MapOpts
---@field when? string[] facts that must hold where the key is pressed
---@field view? string a view's pane
---@field field? string with `view`, its field
---@field buffer? integer|string|true a handle, a name, `true` the current one
---@field language? string
---@field scope? string any fact as the place

-- kawoosh.map(mode, keys, cmd[, opts]): `cmd` is a command name (with
-- args, as the command line would spell it) or a function, which
-- becomes one. A map belongs to a place when `opts` names one — `view`
-- (a view's pane), `view` and `field` (its field), `buffer` (a handle,
-- `true` for the current one, or a name), `language`, or any fact as
-- `scope` — and is found only there, before the global map, whose
-- binding on the same keys and every longer one under them it shadows
-- there: `map("n", "<CR>", "dir enter", { language = "dir" })` is the
-- listing's `<CR>` and nothing anywhere else. A key can be bound more
-- than once in one place: the newest binding whose `opts.when` holds
-- and whose command can run is the one that runs.
---@param mode kawoosh.Mode
---@param keys string `<leader>ff`, `<C-w>v`, `gx`
---@param cmd string|fun(ctx: kawoosh.Ctx) a command line, or a function made one
---@param opts? kawoosh.MapOpts
---@return nil
function kawoosh.map(mode, keys, cmd, opts)
  if type(cmd) == "function" then
    kawoosh._nonce = kawoosh._nonce + 1
    local name = "lua." .. mode .. "." .. keys:gsub("[<>%s]", "_") .. "." .. kawoosh._nonce
    kawoosh.command(name, cmd)
    cmd = name
  end
  kawoosh._map(mode, keys, cmd, opts and opts.when or nil, scope_of(opts))
end

-- A list of actions — `{ label = "Retry", run = fn }`, or `run =
-- "command line"` — as the labels and the commands they run, a
-- function made a command under `prefix`.
local function actions_of(list, prefix)
  local labels, commands = {}, {}
  for i, a in ipairs(list or {}) do
    local cmd = a.run or a.command or a[2]
    if type(cmd) == "function" then
      kawoosh._nonce = kawoosh._nonce + 1
      local name = prefix .. kawoosh._nonce
      kawoosh.command(name, cmd)
      cmd = name
    end
    labels[i] = tostring(a.label or a[1] or ("action " .. i))
    commands[i] = tostring(cmd or "")
  end
  return labels, commands
end

-- kawoosh.unmap(mode, keys[, opts]): the key's bindings gone — the
-- global ones, or those of the place `opts` names as `kawoosh.map`'s do
-- — the longer ones beneath it staying. A binding whose `when` does not
-- hold where the key is pressed does not shadow those either.
---@param mode kawoosh.Mode
---@param keys string
---@param opts? kawoosh.MapOpts the place, as `kawoosh.map`'s
---@return nil
function kawoosh.unmap(mode, keys, opts)
  kawoosh._unmap(mode, keys, scope_of(opts))
end

-- kawoosh.on_open(fn): `fn(path, private)` for every path the editor is asked
-- to open — `:e`, the command line's argument, a location, a
-- `kawoosh.open` — before it is read as a file; an opener that returns
-- true has taken it (the file manager takes a directory and lists it),
-- and the rest, and the editor, do not see it. The path arrives
-- resolved. An opener shows what it opens itself (`open_scratch`, a
-- view); one that asked `kawoosh.open` of the same path would be asked
-- again.
-- For a private link, omit paths from messages and forward the flag
-- to any later `kawoosh.open(path, {private = true})`.
---@param fn fun(path: string, private: boolean): boolean? true when it took the path
---@return nil
function kawoosh.on_open(fn)
  kawoosh._openers[#kawoosh._openers + 1] = fn
end

---A tab as `kawoosh.tab_title`'s function is given it.
---@class kawoosh.TabTitle
---@field index integer from 1, as the strip numbers it
---@field active boolean
---@field title string the label kawoosh would draw: `N: name`, the directory as `tabs.directory` says, ` ●` when modified
---@field dir string the last part of `cwd`
---@field cwd string where the tab is: its own directory, or a terminal's shell's
---@field kind string its focused pane's: `editor`, `terminal`, `lua`, `undo`, `memory`
---@field name string that pane's buffer, terminal title or view
---@field path? string its file
---@field modified boolean
---@field bell boolean
---@field panes integer how many panes the tab has

-- kawoosh.tab_title(fn): the tab strip's labels written by
-- `fn(tab)`, wezterm's `format-tab-title` — `tab` is `{ index, active,
-- title, dir, cwd, kind, name, path, modified, bell, panes }`: `title`
-- the label kawoosh would draw (`N: name`, the directory as
-- `tabs.directory` says, ` ●` when modified), `dir` the last part of
-- `cwd` (a terminal's is where its shell says it is), `kind` its focused
-- pane's (`editor`, `terminal`, `lua`, `undo`, `memory`), `name` that
-- pane's buffer, terminal title or view, `path` its file. It returns
-- the label, or nil for kawoosh's; `kawoosh.tab_title(nil)` takes it
-- off, and so does an error, said once. Called for every tab, every
-- frame the strip is drawn: keep it to strings.
---@param fn? fun(tab: kawoosh.TabTitle): string? the label, nil for kawoosh's; nil takes the hook off
---@return nil
function kawoosh.tab_title(fn)
  kawoosh._tab_title = fn
end

kawoosh._status = {}

---What a status segment's function is given.
---@class kawoosh.StatusCtx
---@field place "title"|"tabs"|"statusline" where it is drawn

---A part of a status segment.
---@class kawoosh.StatusPart
---@field text string
---@field color? "fg"|"dim"|"accent"|"ok"|"warning"|"danger" `fg` when left out

---@class kawoosh.StatusOpts
---@field place? "title"|"tabs"|"statusline" the title bar's right (the default), the tab strip's, or a status line module
---@field order? number before the higher, then by name
---@field every? number|fun(): number? seconds between draws on the wall clock's beat, or a function answering how often now (nil for not at all)
---@field run? string a command line a click runs

-- kawoosh.status(name, fn[, opts]): a segment on the right of the title
-- bar (`place = "title"`, the default) or of the tab strip (`"tabs"`),
-- or a module of the status line (`"statusline"`, placed by
-- `statusline.layout`, else where `"..."` is — statusline.md),
-- in `order` then by name (docs/design/status.md). `fn(ctx)` answers
-- what it shows now — nil for nothing, a string, a part `{ text =,
-- color = }` or a list of parts, `color` one of `fg`, `dim`, `accent`,
-- `ok`, `warning`, `danger` — and is asked each frame the window draws.
-- `opts.every = SECONDS` wakes the window to draw it that often, on the
-- wall clock's beat (a clock) — or a function answering how often now,
-- nil for not at all; `opts.run` is a command line a click
-- runs. The same name replaces it; `kawoosh.status(name, nil)` takes it
-- away.
---@param name string
---@param fn? fun(ctx: kawoosh.StatusCtx): string|kawoosh.StatusPart|kawoosh.StatusPart[]|nil what it shows now; nil takes the segment away
---@param opts? kawoosh.StatusOpts
---@return nil
function kawoosh.status(name, fn, opts)
  if fn == nil then
    kawoosh._status[name] = nil
    return
  end
  opts = opts or {}
  kawoosh._status[name] = { fn = fn, place = opts.place or "title", order = opts.order or 0,
                            every = opts.every, run = opts.run }
end

kawoosh._memory_openers = {}

---A plugin's moment as its opener is given it (`kawoosh.on_memory_open`).
---@class kawoosh.MemoryOpenRow
---@field kind string `<plugin>.<kind>`
---@field subject string
---@field meta table the row's meta, `{}` when it has none

-- kawoosh.on_memory_open(kind, fn): how a moment of a plugin's own
-- kind (`<plugin>.<kind>`, memory.md Decision 9) is opened from the
-- memory pane — `fn(row)`, `row` its `kind`, `subject` and `meta` (a
-- table), the keyboard on the editor pane the memory pane came from.
-- A kind with no opener says it has nothing to open.
---@param kind string `<plugin>.<kind>`
---@param fn fun(row: kawoosh.MemoryOpenRow)
---@return nil
function kawoosh.on_memory_open(kind, fn)
  kawoosh._memory_openers[kind] = fn
end

-- kawoosh.fs.watch(name, paths, fn): the paths — files or directories
-- — polled twice a second, `fn(changed)` with those whose stamp moved
-- (written, made, gone; a directory's when an entry is added, removed
-- or renamed). A plugin's set by `name`, replaced by each call;
-- `kawoosh.fs.watch(name, nil)` stops it.
---@param name string the plugin's set
---@param paths? string[] files or directories; nil stops the set
---@param fn? fun(changed: string[]) given the paths whose stamp moved
---@return nil
function kawoosh.fs.watch(name, paths, fn)
  kawoosh._watches[name] = paths and fn or nil
  kawoosh._fs_watch(name, paths or {})
end

-- Local trees, using the engine's native recursive/coalesced watcher.
-- Build, VCS administration and ignored paths are excluded as for LSP
-- workspace watches. A lost event batch names its root for a refresh.
---@param name string the plugin's set
---@param roots? string[] local directory roots; nil stops the set
---@param fn? fun(changed: string[])
---@return nil
function kawoosh.fs.watch_tree(name, roots, fn)
  kawoosh._watches[name] = roots and fn or nil
  kawoosh._fs_watch_tree(name, roots or {})
end

function kawoosh._watched(name, paths)
  local fn = kawoosh._watches[name]
  if not fn then return end
  local ok, err = timed(fn, paths)
  if not ok then kawoosh.echo("fs.watch " .. name .. ": " .. tostring(err)) end
end

-- A settings hook belongs to its registering file even when it publishes
-- via a helper or a tail call with no caller frame.
local settings_source

---@class kawoosh.InstallerOffer
---@field id? string stable tool name within this policy, independent of label and version
---@field label string short status line label
---@field title? string tooltip and log heading
---@field version? string a new release gets its own offer and dismissal
---@field cmd? string[] program and arguments to run in the background
---@field cwd? string working directory for cmd
---@field env? table<string,string> extra environment for cmd
---@field run? fun(token: integer) custom work instead of cmd, ending with kawoosh.installer.finish

---Offer work for a declared installer policy. Pass nil to withdraw its unnamed offer.
---@param path string
---@param spec? kawoosh.InstallerOffer
---@return nil
function kawoosh.installer.offer(path, spec)
  local run
  if spec then
    assert((spec.cmd ~= nil) ~= (spec.run ~= nil), "installer needs either cmd or run")
    if spec.cmd then
      assert(type(spec.cmd) == "table" and #spec.cmd > 0, "installer cmd needs a program and arguments")
      -- A plugin may reuse its tables when publishing several tools.
      local cmd = { table.unpack(spec.cmd) }
      local cwd = spec.cwd and kawoosh.fs.expand(spec.cwd) or kawoosh.fs.cwd()
      local env
      if spec.env then
        env = {}
        for key, value in pairs(spec.env) do env[key] = value end
      end
      run = function(token)
        local function lines(batch)
          kawoosh.installer.log(token, table.concat(batch, "\n"))
        end
        local function exited(code)
          local error
          if not code then error = "Process could not start or was stopped"
          elseif code ~= 0 then error = "Process exited with code " .. code end
          kawoosh.installer.finish(token, error)
        end
        kawoosh.spawn(cmd, { cwd = cwd, env = env, quiet = true,
          on_lines = lines, on_stderr = lines, on_exit = exited })
      end
    else
      assert(type(spec.run) == "function", "installer run must be a function")
      run = spec.run
    end
  end
  kawoosh._installer_offer(path, spec, spec and spec.id, run, settings_source)
end

---Withdraw one tool's offer. An active attempt continues.
---@param path string
---@param id? string omit for the unnamed offer
---@return nil
function kawoosh.installer.withdraw(path, id)
  kawoosh._installer_offer(path, nil, id)
end

function kawoosh._start_installer(run, token)
  local ok, why = timed(run, token)
  if not ok then kawoosh.installer.finish(token, tostring(why)) end
end

local function call_settings_hook(hook)
  local previous = settings_source
  settings_source = hook.source
  local ok, err = timed(hook.fn)
  settings_source = previous
  if not ok then kawoosh.echo("on_settings: " .. tostring(err)) end
end

-- The native on_settings passes the registering file through.
function kawoosh._on_settings(fn, source)
  local hooks = kawoosh._settings_hooks
  local hook = { fn = fn, source = source }
  hooks[#hooks + 1] = hook
  call_settings_hook(hook)
end

-- An init.lua is about to run again, or has gone away. Keep the
-- registrations of other files, including modules cached by require.
function kawoosh._forget_settings(source)
  local hooks = kawoosh._settings_hooks
  for i = #hooks, 1, -1 do
    if hooks[i].source == source then table.remove(hooks, i) end
  end
end

-- Called from Rust when the settings' version moved.
function kawoosh._settings()
  for _, hook in ipairs(kawoosh._settings_hooks) do
    call_settings_hook(hook)
  end
end

kawoosh._tabs_hooks = {}
-- The active tab or the strip's membership/order changed. tabs() is
-- already current; its stable `id` identifies tab-local plugin state.
---@param fn fun()
---@return nil
function kawoosh.on_tabs(fn)
  kawoosh._tabs_hooks[#kawoosh._tabs_hooks + 1] = fn
end
function kawoosh._tabs()
  for _, fn in ipairs(kawoosh._tabs_hooks) do
    local ok, err = timed(fn)
    if not ok then kawoosh.echo("on_tabs: " .. tostring(err)) end
  end
end

kawoosh._cwd_hooks = {}
-- kawoosh.on_cwd(fn): `fn(path, how)` whenever the working directory
-- moved, once a frame, after it moved; not for the directory kawoosh
-- started in. The working directory is the focused tab's
-- (docs/design/workspaces.md): `how` is "cd" (`:cd`, a listing's
-- `~` in a listing, `kawoosh.fs.chdir`), "tab" (the keys went to a tab
-- in another directory), "moved" (the directory, or one above it, was
-- renamed or moved, and the tab went along) or "gone" (it was deleted,
-- and the tab went up to the nearest directory still there).
---@param fn fun(path: string, how: "cd"|"tab"|"moved"|"gone")
---@return nil
function kawoosh.on_cwd(fn)
  kawoosh._cwd_hooks[#kawoosh._cwd_hooks + 1] = fn
end

function kawoosh._cwd(path, how)
  for _, fn in ipairs(kawoosh._cwd_hooks) do
    local ok, err = timed(fn, path, how)
    if not ok then kawoosh.echo("on_cwd: " .. tostring(err)) end
  end
end

kawoosh._diagnostics_hooks = {}
-- kawoosh.on_diagnostics(fn): `fn()` after a frame in which the
-- diagnostics moved — a server's word, a file's kept ones taken by the
-- buffer that opened it — with `kawoosh.lsp.diagnostics` reading them.
---@param fn fun()
---@return nil
function kawoosh.on_diagnostics(fn)
  kawoosh._diagnostics_hooks[#kawoosh._diagnostics_hooks + 1] = fn
end
function kawoosh._diagnostics()
  for _, fn in ipairs(kawoosh._diagnostics_hooks) do
    local ok, err = timed(fn)
    if not ok then kawoosh.echo("on_diagnostics: " .. tostring(err)) end
  end
end
kawoosh._tree_hooks = {}
kawoosh._tree_gen = 0
-- kawoosh.on_tree(fn): `fn(root, changed)` after a frame in which a
-- buffer's syntax tree was parsed again, for a plugin that paints from
-- the tree (docs/design/nodes.md Decision 8). `root` is
-- `kawoosh.node.root(buffer)` — `root.buffer`, `root.language`,
-- `root.version`, walked with the node API — and `changed` a list of
-- `{ from, to }` byte ranges (from 0, `to` exclusive) whose syntax
-- changed since the hook last heard of the buffer, the whole text the
-- first time. Once a buffer a frame at most, only for a tree of the
-- text as it is (a tree behind the typing waits for the next), only
-- buffers on show are parsed, and nothing is published for it while no
-- hook is set. It runs in the frame: read what changed, not the whole
-- tree. Returns a function that takes the hook off.
---@param fn fun(root: kawoosh.Node, changed: { from: integer, to: integer }[]) byte ranges from 0, `to` exclusive
---@return fun(): boolean off true when it took the hook off
function kawoosh.on_tree(fn)
  local entry = { fn = fn }
  local hooks = kawoosh._tree_hooks
  hooks[#hooks + 1] = entry
  -- A new hook hears every tree there is, whole, the next frame.
  kawoosh._tree_gen = kawoosh._tree_gen + 1
  return function()
    entry.gone = true
    for i, e in ipairs(hooks) do
      if e == entry then
        table.remove(hooks, i)
        return true
      end
    end
    return false
  end
end
function kawoosh._tree(trees)
  local hooks = { table.unpack(kawoosh._tree_hooks) }
  for _, t in ipairs(trees) do
    local root = kawoosh.node.root(t.buffer)
    if root then
      for _, e in ipairs(hooks) do
        if not e.gone then
          local ok, err = timed(e.fn, root, t.changed)
          if not ok then kawoosh.echo("on_tree: " .. tostring(err)) end
        end
      end
    end
  end
end
kawoosh._focus_hooks = {}
-- kawoosh.on_focus(fn): `fn(buffer)` when the keyboard goes to an
-- editor pane on another buffer (docs/design/lists.md Decision 5).
---@param fn fun(buffer: integer)
---@return nil
function kawoosh.on_focus(fn)
  kawoosh._focus_hooks[#kawoosh._focus_hooks + 1] = fn
end
function kawoosh._focus(buffer)
  for _, fn in ipairs(kawoosh._focus_hooks) do
    local ok, err = timed(fn, buffer)
    if not ok then kawoosh.echo("on_focus: " .. tostring(err)) end
  end
end
kawoosh._write_hooks = {}
-- kawoosh.on_write(fn): `fn(path, buffer)` after a file buffer is
-- written — what a version control backend reads the file's state
-- again on (docs/design/vcs.md).
---@param fn fun(path: string, buffer: integer)
---@return nil
function kawoosh.on_write(fn)
  kawoosh._write_hooks[#kawoosh._write_hooks + 1] = fn
end
function kawoosh._wrote(path, buffer)
  for _, fn in ipairs(kawoosh._write_hooks) do
    local ok, err = timed(fn, path, buffer)
    if not ok then kawoosh.echo("on_write: " .. tostring(err)) end
  end
end

---What `kawoosh.on_stage`'s function is told beside the patch.
---@class kawoosh.StageOpts
---@field buffer integer the file's buffer
---@field label string what its base is called
---@field count integer how many hunks
---@field unstage boolean `hunk unstage`'s patch, to take out of the index

-- kawoosh.on_stage(fn): `fn(path, patch, opts)` for `hunk stage` and
-- `hunk unstage` (docs/design/vcs.md Decision 12): the file's path,
-- the patch the editor made against its base — the `@@` sections
-- alone — and `opts` `{ buffer =, label =, count =, unstage = }`, the
-- base's label and how many hunks. One function, a second replacing
-- the first: the bundled `vcs.lua` hands it to its backend's `stage`.
---@param fn fun(path: string, patch: string, opts: kawoosh.StageOpts)
---@return nil
function kawoosh.on_stage(fn)
  kawoosh._stage_hook = fn
end
function kawoosh._stage(path, patch, opts)
  local fn = kawoosh._stage_hook
  if not fn then return false end
  local ok, err = timed(fn, path, patch, opts)
  if not ok then kawoosh.echo("on_stage: " .. tostring(err)) end
  return true
end

kawoosh._places_hooks = {}

---A place in a server's list (`kawoosh.on_places`), lines and columns from 1, columns as the server counts them.
---@class kawoosh.PlaceItem
---@field path string
---@field line integer
---@field col integer
---@field end_line integer
---@field end_col integer

-- kawoosh.on_places(fn): `fn(title, items)` with a server's list —
-- `references`, `implementations`, `declarations` — each `{ path, line,
-- col, end_line, end_col }` from 1; a hook that returns true made the
-- list, and the engine's plain one is not made.
---@param fn fun(title: string, items: kawoosh.PlaceItem[]): boolean? true when it made the list
---@return nil
function kawoosh.on_places(fn)
  kawoosh._places_hooks[#kawoosh._places_hooks + 1] = fn
end
function kawoosh._places(title, items)
  local taken = false
  for _, fn in ipairs(kawoosh._places_hooks) do
    local ok, r = timed(fn, title, items)
    if not ok then kawoosh.echo("on_places: " .. tostring(r))
    elseif r then taken = true end
  end
  return taken
end

-- kawoosh.term.send(text[, { prompt = true }]): `text` typed into the
-- terminal pane with the keys, as the keyboard would (`\r` runs a
-- line); with `prompt`, only while its shell sits at an empty prompt —
-- marked by OSC 133 and nothing typed since — else refused with a
-- message saying why.

-- kawoosh.on_restore(fn): `fn(name, buffer)` for every scratch buffer a
-- session brings back — empty, named as it was — so the plugin that
-- made it can fill it again (`open_scratch` by that name, `show =
-- false`).
---@param fn fun(name: string, buffer: integer)
---@return nil
function kawoosh.on_restore(fn)
  kawoosh._restorers[#kawoosh._restorers + 1] = fn
end

-- kawoosh.extension(namespace[, where]): a native extension loaded
-- (docs/design/native.md) — a shared library against `kawoosh.h`.
-- With no `where`, the library is `ext/NAMESPACE` under the config
-- directory with the platform's extension (`fs.dylib`: `.dylib`,
-- `.so`, `.dll`; `.so` is accepted on any), so one `init.lua` reads
-- the same on every machine. `where` may be the library, a directory
-- holding it, or the path without its extension; `~` and `..` as
-- `fs.expand` reads them. `true`, or `nil` and the reason, which is
-- also a notification under the `extension` source: nothing at the
-- places looked, no `kw_ext_abi`, another ABI, a namespace taken.
-- `:extensions` lists what is loaded.
---@param namespace string
---@param where? string the library, a directory holding it, or its path without the extension
---@return boolean? ok true when it loaded
---@return string? why the reason it did not
function kawoosh.extension(namespace, where)
  if where ~= nil then where = kawoosh.fs.expand(tostring(where)) end
  local ok, err = kawoosh._extension(tostring(namespace), where)
  if not ok then kawoosh.notify(err, { level = "error", source = "extension" }) end
  return ok, err
end

---How loud a notification is.
---@alias kawoosh.NotifyLevel
---| "trace"
---| "debug" # the log's alone
---| "info" # a dim corner line; the default
---| "warn" # a toast
---| "warning"
---| "error" # a toast
---| "err"

---An action on a notification or a confirm: its label and what it runs.
---@class kawoosh.NotifyAction
---@field label? string `action N` when left out
---@field run? string|fun(ctx: kawoosh.Ctx) a command line, or a function made a command; none is a plain "no"
---@field command? string|fun(ctx: kawoosh.Ctx) `run`'s other spelling

---@class kawoosh.NotifyOpts
---@field level? kawoosh.NotifyLevel info when left out
---@field source? string who says so
---@field show? "toast"|"corner"|"log" where it goes; else the level decides
---@field timeout? number|false milliseconds; 0 or false keeps it until acted on
---@field actions? kawoosh.NotifyAction[] a toast with actions stays until one is clicked, unless it has a `timeout` too

-- kawoosh.notify(text[, opts]): a notification. `opts` is a level name
-- ("debug", "info", "warn", "error"; info when omitted) or a table:
-- `level`, `source` (who says so), `show` ("toast", "corner", "log" —
-- else the level decides: an error or a warning is a toast, an info a
-- dim corner line, a debug the log's alone), `timeout` in ms (0 keeps
-- it until acted on), and `actions`, a list of `{ label = "Retry", run
-- = fn }` (or `run = "command line"`) — a toast with actions stays
-- until one is clicked, unless it has a `timeout` too: then it is an
-- offer, gone when its time is up and put away by a click or `x` as a
-- plain toast is. Every notification is in `:messages`.
---@param text string|number|boolean what to say, made a string
---@param opts? kawoosh.NotifyLevel|kawoosh.NotifyOpts
---@return nil
function kawoosh.notify(text, opts)
  if type(opts) == "string" then opts = { level = opts } end
  opts = opts or {}
  local labels, commands = actions_of(opts.actions, "lua.notify.")
  local timeout = opts.timeout
  if timeout == false then timeout = 0 end
  kawoosh._notify(tostring(text), opts.level, opts.source, opts.show, timeout, labels, commands)
end

---@class kawoosh.ConfirmOpts
---@field title? string the question
---@field lines? string[] what would happen, one each, shown in mono
---@field actions? kawoosh.NotifyAction[] the first is `<CR>`'s and `y`'s unless `default` names another
---@field default? integer the action `<CR>` takes, from 1

-- kawoosh.confirm{ title=, lines=, actions=, default= }: a question the
-- user answers before anything happens — one modal float over the
-- window with the keys on it. `title` is the question, `lines` what
-- would happen (one each, shown in mono), `actions` a list as
-- notify's — the first is what `<CR>` and `y` take unless `default`
-- names another (from 1); `h` `l` `<Tab>` move between them, a digit
-- takes that one, and `<Esc>`, `n`, `q` or a press outside answer
-- with none. An action without `run` is a plain "no".
---@param opts kawoosh.ConfirmOpts
---@return nil
function kawoosh.confirm(opts)
  local labels, commands = actions_of(opts.actions, "lua.confirm.")
  local lines = {}
  for i, l in ipairs(opts.lines or {}) do lines[i] = tostring(l) end
  kawoosh._confirm(tostring(opts.title or "?"), lines, labels, commands, opts.default)
end

---The buffer a launcher's pane was split from (`ctx.origin`).
---@class kawoosh.ViewOrigin
---@field buffer integer
---@field name string
---@field path? string

---`ctx.field`'s: a one-line input drawn through the editor.
---@class kawoosh.FieldOpts
---@field name string the field's name in its view
---@field placeholder? string drawn while it is empty and off the keys
---@field size? number the text size, the scale's `text` unless given
---@field width? "grow"|"fit"|number the room its row has, as wide as its line (the default), or px

---`ctx.keys`'s: a notation's caps.
---@class kawoosh.KeysOpts
---@field size? number the scale's `note` unless given
---@field color? kui.Color
---@field border? kui.Color

---A legend's item: its keys — a notation, or a list for keys that do one thing — and its words.
---@alias kawoosh.LegendItem [string|string[], string]

---`ctx.legend`'s and `ctx.legend_toggle`'s.
---@class kawoosh.LegendOpts
---@field size? number the scale's `note` unless given
---@field color? kui.Color the caps'
---@field border? kui.Color
---@field word? kui.Color the words'
---@field width? "fit"|number as wide as its row unless given
---@field full? boolean always whole, no hint for it
---@field toggle? boolean false: the view draws the way to it itself (`ctx.legend_toggle`)

---What a view's function is given.
---@class kawoosh.ViewCtx
---@field pane integer
---@field focused? boolean the pane has the keyboard
---@field width number logical px
---@field height number logical px, the title bar counted
---@field title_h number the pane's title bar's height
---@field share? number the pane's fraction of the split it is in; nil when it is the whole window
---@field origin? kawoosh.ViewOrigin a launcher's: the buffer it was split from
---@field env table kui's env: `theme`, `tokens`, `now`, …
---@field name string the view's name
---@field metrics kawoosh.Metrics the panes' one scale this frame
---@field field fun(opts: kawoosh.FieldOpts): kui.Node a one-line input, the node to put in the tree
---@field field_text fun(name: string): string a field's line
---@field icon fun(name: string, opts?: kawoosh.IconOpts): kui.Node `kawoosh.icon` in the view's foreground, at the scale's text size unless given
---@field keys fun(notation: string, opts?: kawoosh.KeysOpts): kui.Node caps
---@field legend fun(items: kawoosh.LegendItem[], opts?: kawoosh.LegendOpts): kui.Node? a key legend, nil while the pane's is compact
---@field legend_toggle fun(opts?: kawoosh.LegendOpts): kui.Node the way to the legend, drawn by the view
---@field legend_full fun(): boolean whether the pane's legend is whole

---What a view's `on_event` hears: the message its node declared for the
---event — `on_click = { kind = "row", i = 3 }` arrives as that table — with
---the event's own data under the event's name (kui ADR 0047), and which
---event it was in `event`. A key is kawoosh's: `{ kind = "key", key, code,
---text, ctrl, alt, shift }`, with no `event`.
---@class kawoosh.ViewEvent
---@field kind? string the message's own; "key" for a key
---@field event? string which event it was: "click", "drag", "scroll", "hover", "layout", …
---@field component? string the view's component, `lua/NAME@PANE`
---@field key? string a key's notation, `<C-d>`
---@field code? string a key's code
---@field text? string what a key types
---@field ctrl? boolean
---@field alt? boolean
---@field shift? boolean
---@field click? kui.ClickEvent a click's pointer data, on a grid or a line row
---@field drag? kui.DragEvent a drag's: phase, the pointer, from the press point, the parent's rect
---@field scroll? kui.ScrollEvent a wheel's: the pointer, its delta, whole lines; or a pinch's `zoom`
---@field hover? kui.HoverEvent a hover edge: phase, and whether the pointer or the content moved
---@field layout? kui.LayoutEvent where the node was laid out, and its parent
---@field [string] any

---@class kawoosh.ViewSpec
---@field session? boolean false keeps the view out of a session
---@field here? fun(pane: integer): string? the directory the pane shows, if any: where `:terminal here` starts
---@field path? fun(pane: integer): string? the file or directory the pane shows, if any: what `<leader>y*` copies (else `here`)
---@field scroll? string the label of the view's root node when that node scrolls, for `:view scroll`
---@field native? string the namespace of the native extension that draws it

-- The kui namespace of the plugin `fn` was defined in: its file's name
-- (`dir`, `init` for `init.lua`), never `lua` or `engine`, which are the
-- shell's (docs/design/plugin-extensions.md Decision 1).
function kawoosh._plugin_ns(fn)
  local name = kawoosh._plugin_of(fn):gsub("%.lua$", ""):gsub("[/\\]", "_")
  if name == "" or name == "lua" or name == "engine" then name = "plugin_" .. name end
  if not kawoosh._plugins[name] then
    kawoosh._plugins[name] = true
    kawoosh._plugins_gen = kawoosh._plugins_gen + 1
  end
  return name
end

---What a contribution is drawn with: the slot's props and the frame's.
---@class kawoosh.ContributionCtx
---@field slot string the slot it is placed in
---@field props table what the shell passes there (`pane`, `focused`, …)
---@field env table kui's env
---@field metrics table the scale's sizes

---@class kawoosh.ContributeOpts
---@field order? integer where among the slot's contributions: lower first, ties in load order
---@field on_event? fun(ev: kawoosh.ViewEvent) its nodes' events

-- kawoosh.contribute(slot, fn[, opts]): a component of this plugin's
-- placed wherever the shell declares `slot` — `kawoosh.statusline`,
-- `kawoosh.title`, `kawoosh.tabs`, `kawoosh.pane_title`
-- (docs/design/plugin-extensions.md Decision 3) — beside every other
-- plugin's, `fn(ctx)` its tree each frame the slot is drawn; `opts.order`
-- its place among them, `opts.on_event` its nodes' events. Said at the
-- plugin's top level: kui reads a plugin's contributions when it loads
-- it, so one made later waits for the next start (kui F218).
---@param slot string
---@param fn fun(ctx: kawoosh.ContributionCtx): kui.Node?
---@param opts? kawoosh.ContributeOpts
---@return nil
function kawoosh.contribute(slot, fn, opts)
  opts = opts or {}
  local ns = kawoosh._plugin_ns(fn)
  local list = kawoosh._contributions[ns] or {}
  kawoosh._contributions[ns] = list
  -- A name of its own in the plugin's vocabulary: no `/`, no `@`.
  local component = "contribution " .. (#list + 1)
  list[#list + 1] = { slot = slot, component = component, order = opts.order or 0 }
  kawoosh._contributed[ns] = kawoosh._contributed[ns] or {}
  kawoosh._contributed[ns][component] = { fn = fn, on_event = opts.on_event }
  kawoosh._plugins_gen = kawoosh._plugins_gen + 1
end

-- kawoosh.view(name, fn[, on_event[, opts]]): a pane whose content is
-- what `fn` returns — a kui table tree (row, column, text, edit,
-- button, ...). `fn(ctx)` gets { pane = id, focused = bool, width =,
-- height =, share = (the pane's fraction of the split it is in, nil
-- when it is the whole window), origin = (a new pane's launcher: the
-- buffer it was split from, `{ buffer =, name =, path = }`), env =
-- kui's env }. Events reach `on_event(ev)` as the messages the tree's
-- on_click / on_drag / on_scroll / … declared (`kawoosh.ViewEvent`). `opts.session = false` keeps the view
-- out of a session: a picker is asked for again, not brought back.
-- `opts.here(pane)` says the directory the pane shows, if any: where
-- `:terminal here` starts from it; `opts.path(pane)` the file or
-- directory it shows, what the path copies (`<leader>y*`) copy — its
-- `here` when it says none. `opts.scroll` is the label of the
-- view's root node when that node scrolls: `:view scroll` moves it
-- from the keys (`j`, `<C-d>`, `G` mapped to it) as the wheel does,
-- without running the view — a key that runs plugin code has every
-- view on the screen run again (lua-boundary.md Decision 11).
---@param name string
---@param fn? fun(ctx: kawoosh.ViewCtx): kui.Node the tree; nil for a native view (`opts.native`)
---@param on_event? fun(ev: kawoosh.ViewEvent): boolean? a key it returns true for is its own
---@param opts? kawoosh.ViewSpec
---@return nil
function kawoosh.view(name, fn, on_event, opts)
  -- `{ native = NAMESPACE }`: the view a native extension draws
  -- (docs/design/native.md Decision 4) — its pane is the component
  -- `NAMESPACE/NAME@PANE`, which the extension's `kui_ext_view` draws;
  -- the function here is what draws if the extension does not.
  if opts and opts.native then
    kawoosh._native[name] = tostring(opts.native)
    fn = fn or function(ctx)
      return column { pad = 12, text("`" .. name .. "`: `" .. tostring(opts.native) ..
        "` draws no such view", { color = ctx.env.theme.danger }) }
    end
  end
  kawoosh._views[name] = fn
  if not (opts and opts.native) then kawoosh._view_plugin[name] = kawoosh._plugin_ns(fn) end
  kawoosh._handlers[name] = on_event
  kawoosh._transient[name] = (opts and opts.session == false) or nil
  kawoosh._here[name] = opts and opts.here or nil
  kawoosh._paths[name] = opts and opts.path or nil
  kawoosh._scrollers[name] = opts and opts.scroll or nil
end

---What `kawoosh.tool` registers.
---@class kawoosh.ToolOpts
---@field cmd string the command line it runs
---@field cwd? string where it starts
---@field place? "column"|"beside"|"under"|"below"|"dock" where it opens: a column of its own (the default), under the focused pane, or the dock
---@field dock? boolean `place = "dock"`'s other spelling
---@field restore? boolean a session starts it again in the directory it was left in
---@field key? string its letter in the launcher

---A tool as `kawoosh.tools()` lists it.
---@class kawoosh.Tool
---@field name string
---@field cmd string
---@field cwd? string
---@field place "column"|"under"|"dock" as the editor reads it
---@field dock boolean
---@field restore boolean
---@field key? string

local register_tool = kawoosh.tool
local PLACES = { under = "under", below = "under", column = "column", beside = "column", dock = "dock" }
-- kawoosh.tool(name, { cmd =, cwd =, place =, dock =, restore =, key = }):
-- a launch target for `:tool NAME` and the tools picker — `place` is
-- where it opens, `"column"` (a column of its own, the default; also
-- `"beside"`), `"under"` (under the focused pane, in its column; also
-- `"below"`) or `"dock"`, and `dock = true` spells the last; `restore`
-- has a session start it again in the directory it was left in (a
-- shell, a git UI; not a build); `key` its letter in the launcher.
-- `kawoosh.tools()` lists them, by name, each with what was registered,
-- `place` in the first spelling — as the editor reads it
-- (`layout::Place::parse`), which takes the message after this returns.
---@param name string
---@param t kawoosh.ToolOpts
---@return nil
function kawoosh.tool(name, t)
  local place = PLACES[t.place] or (t.dock and "dock" or "column")
  kawoosh._tools[name] = { cmd = t.cmd, cwd = t.cwd, place = place, dock = place == "dock",
                           restore = t.restore or false, key = t.key }
  register_tool(name, t)
end

-- kawoosh.tools(): the tools registered, by name.
---@return kawoosh.Tool[]
function kawoosh.tools()
  local out = {}
  for name, t in pairs(kawoosh._tools) do
    out[#out + 1] = { name = name, cmd = t.cmd, cwd = t.cwd, place = t.place, dock = t.dock,
                      restore = t.restore, key = t.key }
  end
  table.sort(out, function(a, b) return a.name < b.name end)
  return out
end

-- Secrets (docs/design/secrets.md), the buffer as `annotate` takes it:
-- kawoosh.buf.set_private([private = true][, buffer]): no history row,
-- no memory, not in a session, not sent to a server, a yank from it a
-- secret in the register (never on the clipboard, forgotten after a while);
-- kawoosh.buf.private([buffer]) says whether it is.
-- kawoosh.buf.saved(text[, buffer]): a hooked buffer's write landed
-- later than its `on_write` answered (`false`, a tool still running):
-- saved if it still holds `text` (line by line), else left modified by
-- what was typed meanwhile. Its text is left as it is.
-- kawoosh.buf.mask_with(rule[, buffer]): a `secrets.masks` rule by
-- name on the buffer whatever its path — a vault decrypted into a
-- scratch. kawoosh.buf.mask(ranges[, buffer]): `{ {a, b}, … }`, byte
-- ranges (0-based, end exclusive) drawn as `•`, replacing the ones
-- given before and carried through edits after; `{}` takes them off.
-- kawoosh.buf.paint(set, spans[, buffer]): a plugin's named set of
-- coloured ranges, `{ {from, to, colour}, … }` (bytes, 0-based, end
-- exclusive), drawn over the syntax's colours, replacing the set's
-- earlier ones and carried through edits after; `{}` clears the set.
-- A colour is a role — `fg` `dim` `faint` `accent` `danger`, `added`
-- `modified` `ignored` `conflict` — or a syntax token's name
-- (`comment`, `keyword`, …) — or `ansi:N`, one of the terminal's
-- sixteen as the theme has them, or `#rrggbb` itself; a style before
-- it — `bold`, `italic`, `underline`, `strike`, any of them — sets the
-- text so (`"bold keyword"`), or alone leaves the colour as it was
-- (`"underline"`; `man.lua`'s pages). `dir.lua`'s version control
-- marks paint.
-- kawoosh.buf.header({ view =, height =, field = }[, buffer]): the
-- Lua view `view` drawn over the buffer's text, `height` logical px
-- tall (as tall as the view draws without one), in every pane that
-- shows it — one pane, the view's fields on top and the text under
-- them (the project search's bar over its results). The keys are on
-- the view's field while it has one focused (`kawoosh.field_focus`),
-- on the text otherwise: `<Esc>` in a field's normal mode and `pane
-- down` (`<C-S-j>`) hand them down, `pane up` (`<C-S-k>`) takes them up
-- to the field focused last, else `field`. nil takes the header off.
-- kawoosh.secrets.private(path): whether a rule names the file;
-- kawoosh.secrets.mask_text(text, path[, opts]): the text with
-- what the rules for that file mask drawn as `•` — a list's line, or
-- a file's text read from disk or from version control; every line is
-- kept (a block's lines each a stand-in), so its lines still number as
-- the file's. `opts` is the language, or `{ language, part, line }`:
-- `part = true` for a part of the text that may start inside a value
-- masked over lines (a hunk: its lines before its first key masked
-- whole), `line = N` for line N of the file on disk (read and masked
-- as its pane masks it).
--
-- kawoosh.buf.annotate(notes[, buffer]): text after a line's end that
-- is not the buffer's — what an entry is, beside its name — `{ [id] =
-- "text" }` by tracked line, drawn dim past the line and never in its
-- bytes; a note goes where its line goes (a line typed above moves it
-- down, its line deleted takes it away) and stays until set again or
-- taken off with `false`; the notes not named are kept. `buffer` is a
-- handle, a name (a scratch just asked for by `open_scratch`, which is
-- not in the snapshot yet — its ids are its line numbers then), or the
-- current one.
-- `kawoosh.buf.tracked_lines([buffer])` is where each line a hooked
-- buffer opened with is now (a line number from 1, or false), beside
-- `tracked()`'s what it became, both by the line's id — its index;
-- `kawoosh.buf.tracked_line(id[, buffer])` is one line's text and line
-- number (nil once deleted); `kawoosh.buf.track(line[, buffer][,
-- payload])` follows one more line from now on — a line pasted in —
-- with `payload` (a string, what the line is to the plugin) on it, and
-- returns its id, which all of them know at once (nil for a line the
-- buffer does not have). A buffer's lines are tracked again, from 1, whenever
-- `open_scratch` fills it, its notes going with the old ones.
--
-- kawoosh.buf.changes([buffer]): what differs from the buffer's lines
-- as tracked, so a plugin reads what changed and not the buffer —
-- `edited`, by id, the text of each tracked line that reads otherwise
-- than when it was tracked, with `lines` its line number; `gone`, the
-- ids deleted; `untracked`, by line number, the text of each line no
-- tracked line is on (typed or pasted in); and `shared`, by line
-- number, the ids of the tracked lines that landed on one line (`J`).
--
-- kawoosh.buf.show(buffer): the buffer into the focused pane, as `:b`
-- would, its caret where it was left.
--
-- kawoosh.buf.close(buffer[, { force = true }]): the buffer closed as
-- `:bd` closes it, every pane on it moved to another listed buffer (a
-- new scratch when it was the last); one with unsaved changes stays,
-- the message saying so, unless `force` drops them as `:bd!` does.
--
-- kawoosh.buf.retarget(from, to): every buffer open at path `from`, or
-- under it, is at `to` from now on, named after it — a file renamed or
-- moved by the file manager while it was open, so its `:w` goes where
-- the file went.
--
-- kawoosh.memory(): the working memory, newest first — what passed
-- through the hands: each moment's `text`, `linewise`, `took` ("yank",
-- "delete", "change", "clipboard"), `from` (the buffer's name then),
-- `buffer` (its handle, while it is open) and `age` in seconds. The
-- `"` register is the newest moment; `kawoosh.recall(i)` makes moment
-- `i` the newest, so the next `p` — or a plugin reading the register's
-- origin — has it.
--
-- kawoosh.memory { … }: the memory as data (docs/design/memory.md) —
-- the store's rows as of the last flush, a second behind at most. A
-- query names `kind` ("file", "scratch", "text", "command", "search",
-- or a plugin's own "<plugin>.<kind>"), `workspace` (a path, or `true`
-- for the current one; nothing for every workspace), `subject` (one
-- row, or nil), `since` (seconds back), `pinned = true` (the pins in
-- pin order) and `limit` (200) — `workspace = true` or none is the
-- memory pane's `memory.scope`, `workspace` or `global`; `{ recent =
-- true, limit = }` is the ring instead — the transitions newest first,
-- `{ at =, age =, kind =, subject =, workspace = }` each, under a
-- `workspace` the ones made there and the texts. A row: `kind`, `subject`, `workspace`,
-- `first`, `last` (unix seconds), `age`, `visits`, `dwell` (seconds),
-- `edits`, `yanks`, `pinned` (0, or the pin's ordinal), `meta` (a
-- table: a file's `line`, a text's `took`), and a text's `text`.
-- `{ jumps = true, limit = }` is the focused tab's jumps instead
-- (docs/design/jumps.md), newest first: `{ path =, line =, col =
-- (from 1), buffer = (while open), current = (the place the list is
-- at while going back) }` each.
-- kawoosh.remember { kind =, subject =, signals = { visits =, edits =,
-- yanks =, dwell = }, meta = }: signals added to a subject's row — a
-- file's path resolved as `:e` would — and `meta` set; a plugin's own
-- kind is "<plugin>.<kind>", capped at five hundred rows, and never a
-- text (the register is the engine's). kawoosh.forget(kind, subject)
-- takes a row out, its draft with it; kawoosh.pin(kind, subject[,
-- on]) pins or unpins one — `on` a number pins it at that place among
-- its workspace's pins, from 1, moving it there when it is pinned.
-- kawoosh.now(): unix seconds, for a `rank`.
-- The picker's ranking is `kawoosh.memory_rank` (`memory.lua`):
-- `rank(row, now)` is the score a row gets and yours to replace,
-- `boosts(kind, limit)` the rows as the picker's boosts.
--
-- kawoosh.buf.register(): the `"` register — `text`, `linewise`, and,
-- when one yank or delete filled it, `buffer` (the handle it came
-- from) and `entries`, for each line of the text the tracked line of
-- that buffer it was (an index of `tracked()`, or false): how a line
-- pasted into one listing is known to be an entry of another; and
-- `payloads`, each line's tracked line's payload (or false). Filled
-- anew since (`open_scratch`), the buffer is tracked anew and none of
-- its lines is the register's — every entry false — but the payloads
-- are kept as they were read before the fill: what a line yanked in a
-- listing was, after the listing has gone on to another directory.
--
-- kawoosh.view_open(name[, { focus = false, below = true, share = 0.5 }])
-- puts a Lua view in a split — beside, or below with `below`, taking
-- `share` of the room — or focuses its pane, resized to `share` when
-- one is given; `focus = false` leaves the keyboard where it is;
-- `height = px`, in place of `share`, makes a new pane that tall below
-- its title — a bar as tall as its rows from the first frame. kawoosh.view_close(name) closes that pane
-- and hands the keyboard back to the pane it came from;
-- kawoosh.view_toggle(name[, opts]) does one or the other.
--
-- kawoosh.open(path[, { line =, col =, split = "vsplit" | "split" |
-- "tab" }]): the path in an editor pane — the focused one, or a new
-- one beside, below, or in a new tab — the caret on the line.
-- `kawoosh.buf.show(buffer[, { split = }])` the same for a buffer.
-- kawoosh.cmdline(text): the command line opened with `text` on it.
-- kawoosh.copy(text): onto the system clipboard and into the register,
-- as a yank puts text — for what no buffer's range holds, a path.
-- kawoosh.copy_files(paths): the files themselves onto the clipboard,
-- as a file manager's Copy puts them; their paths into the register.
-- kawoosh.pass(): from a command a key ran, the key is not this
-- command's here — the binding under it gets it (the next whose `when`
-- holds), and a key that types, with none left, types; do nothing
-- before passing. Two plugins share a key this way: `timed.lua`'s
-- `<CR>` passes to pairs' outside a timed buffer.
-- kawoosh.run(line): a command line run where the keyboard is, after
-- what was asked before it (a pane closed, a file opened) — where
-- `kawoosh.cmd` runs at once, inside the command that asked.
--
-- kawoosh.highlight(text, { language = | path = }, fn): the text's
-- syntax, read on the ts thread by the language named, or the one a
-- path (and the first line) says; `fn(runs)` when done, each run
-- `{ from =, to =, token =, color = }` — the bytes it covers (from 1,
-- `to` the last), the token's name ("keyword", "string", …) and the
-- colour the theme paints it, `0xRRGGBBAA`, or nil for none, and the
-- style it sets the text in as a span's flags — `bold`, `italic`,
-- `underline`, `strikethrough` — each there when on. For a
-- preview, a pane of a plugin's own: a few hundred lines is a moment.
--
-- kawoosh.fs.walk(root, fn): every file under `root` as git sees it —
-- `.gitignore`d, hidden and `.git` left out — relative to it, read on
-- a thread of its own; `fn(paths, nil, whole)` when done — `whole`
-- each path joined to the root as `fs.join` joins — or `fn(nil, why)`.
-- With `{ matcher = true }` as a third argument the paths come as a
-- `kawoosh.matcher` of them instead, made on the walk's thread, `fn(m)`:
-- a hundred thousand rows are no Lua string each, `m:text(i)` reading
-- one back — what a picker source hands as `rows`.
-- kawoosh.fs.form(path, form): the path as `path copy` copies it —
-- "relative" (to the working directory, whole when outside it),
-- "absolute", "dir", "dir absolute", "name", "stem".
-- kawoosh.spawn(cmd, { cwd =, stdin =, env =, on_lines = fn(lines), on_stderr =
-- fn(lines), on_done = fn(text, code), on_exit = fn(code) }) runs `cmd`
-- — a line through the shell, or a list `{ "git", "status" }`, the
-- program and its arguments with no shell between (nothing quoted,
-- nothing for nushell to refuse) — `stdin` written to it and closed,
-- for text that must not be on a command line, `env` a table of
-- variables it has over the ones it inherits (`{ MANWIDTH = "80" }`)
-- — and hands its output
-- over in lines as they come, once a frame, or whole when it ends
-- through `on_done` (a trailing newline kept, as a base text needs);
-- stderr comes with the lines unless `on_stderr` takes it apart. It
-- returns a token `kawoosh.kill(token)` stops the process with (its
-- `on_exit` then gets no code).
-- kawoosh.fuzzy(needle, list[, limit]) scores a small list;
-- kawoosh.matcher(list) holds a big one — `m:query(needle, limit)`
-- answers `{ index =, score =, positions = }` best first, positions
-- the matched characters' bytes from 1; `m:count()`; `m:text(i)` row
-- `i` back; `m:extend(other)` another's rows after these;
-- `m:order { drop =, boost =, last = }` the rows put in a picker's order
-- (boosted first, then the rest, then `last`'s extensions), answering
-- where that last group starts. A space splits
-- the needle into terms, each matched anywhere and in any order (`\ `
-- is a space to match); case is smart, term by term
-- (docs/design/matching.md).
-- kawoosh.oldfiles([limit]): the files attended before (the memory's
-- `file` rows), newest first, `{ path =, line = }` each. kawoosh.holds(fact): whether a fact holds
-- where the keyboard is. kawoosh.buf.lines_in(from, to[, buffer]): a
-- window of a buffer's lines. kawoosh.buf.shown_lines(from, to[,
-- buffer]): lines `from` to `to` as the buffer's pane draws them, what
-- its masks hide as `••••••••` (a private buffer whose masks are not
-- this version's yet masked whole, line by line). A plugin that draws a
-- buffer's text — a preview, a row, a float — reads it through this
-- one, never `lines`, `text` or `slice` (docs/design/secrets.md
-- Decision 9).
-- kawoosh.pane(): the pane the keyboard was in when the command at
-- hand was run — a command's `ctx.pane`, for code with no `ctx` (a
-- picker's source). kawoosh.pane_size(pane): an editor pane's text
-- column as the last frame drew it — `width`, `height` in logical px,
-- `cols`, `rows` in cells of the editor's font — or nil for a pane
-- that is not an editor pane or is not laid out yet; what a page
-- rendered to fit the pane asks (`man.lua`). kawoosh.panes(): the
-- tab in front's panes in their order, `{ pane =, buffer = }` each
-- (`buffer` nil for a pane that is not an editor's); kawoosh.tabs():
-- every tab, `{ index =, cwd =, active =, title =, kind =, name =,
-- path =, modified =, bell = }` each, `index` what `:tab goto N` takes,
-- `title` the label the strip draws, hidden or not.

---What `kawoosh.buf.open_scratch` takes.
---@class kawoosh.buf.ScratchOpts
---@field name string the buffer's name; one open by it is refilled
---@field text? string "" when left out
---@field on_write? fun(lines: string[]): boolean? handles `:w`; false when the write is not done yet
---@field on_change? fun(name: string) told once a frame that the text changed
---@field read_only? boolean
---@field language? string
---@field reuse? integer a scratch buffer's handle, renamed and refilled
---@field line? integer where the caret goes, from 1
---@field show? boolean false fills it where it is, or makes it in the background
---@field public private? boolean out of the store, the memory, the session and the clipboard
---@field about? string the file it stands for, `%` in a command line
---@field payloads? table<integer, string> by line from 1: what the line is, to the plugin (with `on_write`)
---@field restore? boolean a session brings its pane back, empty, for `kawoosh.on_restore`
---@field pane? integer|"column" shown in pane N of the tab in front, or a new column beside the focused pane
---@field focus? boolean default true; false with pane N fills that pane in any tab without moving focus, ignoring a closed pane
---@field if_buffer? integer fill only if the destination still shows this buffer, for a delayed request

-- kawoosh.buf.open_scratch{ name=, text=, on_write=fn, on_change=fn,
-- read_only=bool, language=, reuse=handle, line=n, private=bool,
-- about=path }: a buffer that is not a file; `private` keeps it out of
-- the store, the memory, the session and the clipboard
-- (docs/design/secrets.md); `about` is the file it stands for, which
-- `%` names in a command line (`:!ansible-vault edit %`). `on_write(lines)` handles :w; it returns `false` when
-- the write is not done yet (a `kawoosh.confirm` is up), and the
-- buffer stays modified until it is. `on_change(name)` is told, once
-- a frame, that the text changed — an edit, an undo — so what a
-- plugin draws from it (annotations) can follow. A buffer named `name` already open is
-- refilled; else `reuse`, a scratch buffer's handle, is renamed and
-- refilled instead of a new buffer being made beside it — unless it
-- is shown in another pane too, which keeps it; `line` is where the
-- caret goes (from 1); `show = false` fills the buffer where it is —
-- another pane, the background — without putting it in the focused
-- pane, or makes it in the background. `payloads = { [line] = string }`
-- tracks a buffer with `on_write` from the fill with a payload on each
-- line given: what the line is, to the plugin — carried with the line
-- and by the register when it is yanked (`kawoosh.buf.register().
-- payloads`), the buffer filled anew since or not. `restore = true`:
-- a session brings its pane back, empty under its name, for
-- `kawoosh.on_restore` to fill — what `on_write` does already for a
-- buffer that writes (a man page has none). `pane = N` shows it in
-- pane N of the tab in front (`kawoosh.panes()`) instead of the focused
-- one, the keys going there — a column of its own when that pane is
-- gone; `pane = "column"` in a new column beside the focused pane
-- (docs/design/pane-placement.md), as a launcher with the keys fills
-- itself instead.
---@param t kawoosh.buf.ScratchOpts
---@return nil
function kawoosh.buf.open_scratch(t)
  if t.on_write then kawoosh._writers[t.name] = t.on_write end
  if t.on_change then kawoosh._changers[t.name] = t.on_change end
  kawoosh._open_scratch(t.name, t.text or "", t.on_write ~= nil, t.read_only or false, t.language,
    t.reuse, t.line, t.show ~= false, t.on_change ~= nil, t.private or false, t.about, t.payloads,
    t.restore or false, t.pane, t.focus ~= false, t.if_buffer)
end

-- ---------------------------------------------------------------- fields

---The panes' one scale, logical px (`kawoosh.metrics`).
---@class kawoosh.Metrics
---@field text number a pane's text: its rows, its fields
---@field small number a step under: secondary text, a chip, a pane's title
---@field note number two under: a note, a count, a tag, a key legend
---@field row number a line of `text` with the chrome's air: a row's height
---@field font number the editor's font size, for a line of buffer text

-- kawoosh.metrics(env): the panes' one scale (plugin-panes.md,
-- "Sizes"), read off the length tokens the editor declares
-- (`look::Chrome`) — the chrome's text size, `font.chrome_size` or
-- the editor's font up to a cap, and the steps under it. Every pane,
-- Rust or Lua, draws its text at one of `text`, `small` and `note`, so
-- one setting moves them all:
--   text   a pane's text: its rows, its fields
--   small  a step under: secondary text, a chip, a pane's title
--   note   two under: a note, a count, a tag, a key legend
--   row    a line of `text` with the chrome's air: a row's height
--   font   the editor's font size, for a line of buffer text
-- `ctx.metrics` is this for the view's frame.
---@param env? table kui's env; nil for the defaults
---@return kawoosh.Metrics
function kawoosh.metrics(env)
  local l = env and env.tokens and env.tokens.lengths or {}
  local text = l.chrome or 13
  return { text = text, small = l.chrome_small or text - 1, note = l.chrome_note or text - 2,
           row = l.chrome_row or 20, font = l.font or 13 }
end

-- A view's field: the engine's own line, as the app's fields are drawn
-- (`fields.rs`, docs/design/lua-boundary.md Decision 8) — tabs and
-- escapes drawn, every selection, a caret per selection on kui's blink,
-- scrolled sideways under the caret — and a placeholder while it is
-- empty and off the keys. The view's tree holds the place, a component
-- the engine draws: `full` names the engine field
-- (`lua:<view>/<name>`), one not open yet asked for and drawn empty
-- this frame. The field has the keys when its view's keys are on it
-- and `pane_focused` — the pane the view is drawn in has the keyboard
-- — so one caret is on the screen. A click on it is the view's
-- `{ kind = "field", field = }`, as before.
local function field_node(view_name, env, opts, pane_focused)
  local full = "lua:" .. view_name .. "/" .. opts.name
  if not kawoosh._field(full) then kawoosh._field_open(full) end
  -- A component is a position, not a box: the field's width is an
  -- option — `"grow"`, the room its row has; pixels; or, by default, as
  -- wide as its line. Keyed by the field, so its place among the view's
  -- children is not its name; a click on it is the view's.
  return component("engine/field", {
    key = full, fresh = true, field = full, size = opts.size or kawoosh.metrics(env).text,
    placeholder = opts.placeholder, focused = pane_focused, width = opts.width,
    on_click = { kind = "field", field = full },
  })
end

-- kawoosh.field_text(view, name): a view's field's line, "" before it
-- is opened. `kawoosh.field_set(view, name, text)` puts a line on it.
---@param view_name string
---@param name string the field's name in the view
---@return string
function kawoosh.field_text(view_name, name)
  local st = kawoosh._field("lua:" .. view_name .. "/" .. name)
  return st and st.text or ""
end

local field_set = kawoosh.field_set
-- kawoosh.field_set(view, name, text): a line put on a view's field.
---@param view_name string
---@param name string the field's name in the view
---@param text string
---@param private? boolean keep the field contents out of history
---@return nil
function kawoosh.field_set(view_name, name, text, private)
  field_set("lua:" .. view_name .. "/" .. name, text, private)
end

-- kawoosh.field_focus(view, name): the view's keys go to the field —
-- the editor's own keys, insert mode to type, `<Esc>` to normal mode,
-- `<Esc>` again back to the view. `nil` for back to the view.
---@param view_name string
---@param name? string the field's name in the view; nil for back to the view
---@return nil
function kawoosh.field_focus(view_name, name)
  kawoosh._field_focus(view_name, name and ("lua:" .. view_name .. "/" .. name) or nil)
end

-- ---------------------------------------------------------------- keys

-- The caps, legends and the way to a legend are the engine's to draw
-- (`fields.rs`, docs/design/lua-boundary.md Decision 9): each a
-- component the engine draws as it draws its own panes' —
-- `icons::keys`, `icons::legend_items`, `legends::toggle` — `fresh`,
-- since what it draws is the engine's and kui cannot see it move.
local function engine_fill(kind, props)
  props.fresh = true
  return component("engine/" .. kind, props)
end

-- A notation as caps (docs/design/icons.md Decision 4): one outlined
-- cap a key, a chord's modifiers in it before its key as icons, as
-- tall as the text's line so a row is no taller for it.
local function keys_node(env, notation, opts)
  opts = opts or {}
  return engine_fill("keys", { notation = notation,
    size = opts.size or kawoosh.metrics(env).note, color = opts.color, border = opts.border })
end

-- Whether pane `pane`'s legends are whole (docs/design/icons.md
-- Decision 6): its flip (`<A-/>`, `legend`), else `keys.legend`.
local function legend_full(pane)
  local full = kawoosh._legend(pane)
  if full == nil then full = kawoosh.opt("keys.legend") == "full" end
  return full
end

-- The way to a legend and back: `⌥/ keys`, `⌥/ hide keys` while it is
-- whole; a click flips the pane's (`on_event` below).
local function legend_toggle(pane, env, opts)
  opts = opts or {}
  return engine_fill("toggle", { pane = pane, full = legend_full(pane),
    on_click = { kind = "legend", pane = pane },
    size = opts.size or kawoosh.metrics(env).note, color = opts.color, border = opts.border, word = opts.word })
end

-- A legend: `{ { "<CR>", "installs" }, { { "j", "k" }, "walk" } }`, each
-- item its keys — a notation, or a list of them for keys that do one
-- thing — as caps and its words after, wrapped between items and never
-- inside one. Its items while the pane's legend is whole, nil while it
-- is compact, as a pane's starts: the way to it, `⌥/ keys`, is the
-- pane's title bar's (icons.md Decision 7), which this tells of it, so
-- a closed legend takes no row of the view's. `full = true` for one
-- always whole (a prompt's two keys), no hint for it; `toggle = false`
-- for one whose way to it the view draws itself (`ctx.legend_toggle`,
-- the search bar's), no hint in the title bar either. `width` as wide
-- as its row (the default), `"fit"`, or pixels.
local function legend_node(pane, env, items, opts)
  opts = opts or {}
  if not opts.full and opts.toggle ~= false then kawoosh._legend_drawn(pane) end
  if not (opts.full or legend_full(pane)) then return nil end
  local list = {}
  for i, it in ipairs(items) do
    list[i] = { keys = type(it[1]) == "table" and it[1] or { it[1] }, words = it[2] }
  end
  return engine_fill("legend", { items = list,
    size = opts.size or kawoosh.metrics(env).note, color = opts.color, border = opts.border,
    word = opts.word, width = opts.width })
end

-- ---------------------------------------------------------------- kui's doors

-- "lua/counter@2" (an event's full name) or "counter@2" (a view's own):
-- the view's name and the pane it is in.
local function split_component(name)
  name = name:match("([^/]*)$") or name
  local view, pane = name:match("^(.-)@(%d+)$")
  return view or name, tonumber(pane) or 0
end

-- A plugin's contribution to a slot, drawn: `fn(ctx)` with the slot's
-- props, a tree or nothing.
local function contribution(env, props, inst, c)
  local ctx = { slot = inst.slot, props = props, env = env, metrics = kawoosh.metrics(env) }
  local ok, tree
  env.span("contribution: " .. inst.namespace, function() ok, tree = timed(c.fn, ctx) end)
  if not ok then
    return text(inst.namespace .. ": " .. tostring(tree), { color = env.theme.danger, nowrap = true })
  end
  if type(tree) ~= "table" then return row {} end
  return tree
end

-- Every pane's view is a component of its plugin's, `PLUGIN/NAME@PANE`
-- (kui ADR 0060; docs/design/plugin-extensions.md Decision 2): the host
-- places it with the pane's params as props. A contribution to a slot
-- is one too, by the name `kawoosh.contribute` gave it.
components["*"] = function(env, params, inst)
  local mine = kawoosh._contributed[inst.namespace]
  local c = mine and mine[inst.name]
  if c then return contribution(env, params, inst, c) end
  local name, pane = split_component(inst.name)
  local fn = kawoosh._views[name]
  local t = env.theme
  if not fn then
    return column { pad = 12, text("no such view: " .. name, { color = t.danger }) }
  end
  -- What the view reads of the host while it runs, by category: the
  -- tracked natives mark it (`track_reads` below), and `env.now` or
  -- `env.caret_visible` read off the proxy marks the clock. The shell
  -- reads it back by `NAME@PANE` to decide whether the pane's component
  -- may be replayed next frame (lua-boundary.md Decision 10).
  local reads = { opaque = {} }
  kawoosh._view_reads = reads
  local raw_env = env
  env = setmetatable({}, {
    __index = function(_, k)
      if k == "now" or k == "caret_visible" then reads.clock = true end
      return raw_env[k]
    end,
    __newindex = raw_env,
  })
  -- `ctx.field { name = "q", placeholder = , size = , label = }`: a
  -- one-line input drawn through the editor (kui.md Decision 12), the
  -- node to put in the tree; `ctx.field_text("q")` is its line.
  local ctx = { pane = pane, focused = params.focused, width = params.width,
                height = params.height, title_h = params.title_h or 0, share = params.share, origin = params.origin, env = env,
                name = name, metrics = kawoosh.metrics(env) }
  -- A field draws its caret while its pane has the keys — not while
  -- the command line over it does: one caret on the screen.
  ctx.field = function(opts)
    return field_node(name, env, opts, params.focused ~= false and not params.prompt)
  end
  ctx.field_text = function(field) return kawoosh.field_text(name, field) end
  -- `ctx.icon(name, { size =, color = })`: `kawoosh.icon` in the view's
  -- foreground, the scale's text size unless given. `ctx.keys("<C-w>j", { size =, color =, border = })`:
  -- caps. `ctx.legend(items, { size =, word =, full =, toggle = })`: a
  -- key legend, its items while the pane's is whole and nil while it is
  -- compact, the way to it in the pane's title bar; `ctx.legend_toggle`
  -- that way drawn by the view itself (with `toggle = false`),
  -- `ctx.legend_full()` whether it is whole. Keys
  -- and legends at the scale's note size unless given.
  ctx.icon = function(icon, opts)
    opts = opts or {}
    if opts.color == nil then opts.color = t.fg end
    if opts.size == nil then opts.size = ctx.metrics.text end
    return kawoosh.icon(icon, opts)
  end
  ctx.keys = function(notation, opts) return keys_node(env, notation, opts) end
  ctx.legend = function(items, opts) return legend_node(pane, env, items, opts) end
  ctx.legend_toggle = function(opts) return legend_toggle(pane, env, opts) end
  ctx.legend_full = function() return legend_full(pane) end
  -- The view's own function as a span inside kui's `fill lua`, so what
  -- is left of the fill is kui-lua's walk of the table (kui ADR 0058).
  local ok, tree
  raw_env.span("view: " .. name, function() ok, tree = timed(fn, ctx) end)
  kawoosh._view_reads = nil
  kawoosh._reads[name .. "@" .. tostring(pane)] = reads
  if raw_env.perf_measuring() then
    -- The tree's tables: how much kui-lua walks.
    local n = 0
    local function count(t)
      n = n + 1
      for _, c in ipairs(t) do if type(c) == "table" then count(c) end end
    end
    if ok and type(tree) == "table" then count(tree) end
    raw_env.perf_count("lua tree tables", n)
  end
  if not ok then
    return column { pad = 12, gap = 6,
      text("view `" .. name .. "` failed", { color = t.danger }),
      text(tostring(tree), { size = ctx.metrics.small, color = t.muted, wrap = "word" }) }
  end
  if type(tree) ~= "table" then
    return column { pad = 12, text("view `" .. name .. "` returned " .. type(tree), { color = t.danger }) }
  end
  return tree
end

function on_event(ev)
  -- A click on a field, the message the view placed it with (the
  -- engine's emit): the keys go to it, in its view.
  if ev.kind == "field" and type(ev.field) == "string" then
    local view = ev.field:match("^lua:(.*)/[^/]*$")
    if view then kawoosh._field_focus(view, ev.field) end
    return
  end
  -- A click on a legend's way, answered by the engine's drawing: the
  -- pane's legend whole, or compact again.
  if ev.kind == "legend" and ev.pane then
    kawoosh._legend(ev.pane, not legend_full(ev.pane))
    return
  end
  if not ev.component then return end
  -- A contribution's own nodes: its handler's.
  local ns, short = ev.component:match("^(.*)/([^/]*)$")
  local c = ns and kawoosh._contributed[ns] and kawoosh._contributed[ns][short]
  if c then
    if c.on_event then
      local ok, err = timed(c.on_event, ev)
      if not ok then kawoosh.echo(ns .. ": " .. tostring(err)) end
    end
    return
  end
  local name, pane = split_component(ev.component)
  -- A legend's `⌥/ keys`: the pane's whole, or compact again.
  if ev.kind == "legend" then
    kawoosh._legend(pane, not legend_full(pane))
    return
  end
  local h = kawoosh._handlers[name]
  if h then
    local ok, err = timed(h, ev)
    if not ok then kawoosh.echo("view `" .. name .. "`: " .. tostring(err)) end
  end
end

-- Called from Rust for a key in a focused Lua pane whose field does
-- not have it: the view's handler keeps the key by returning true;
-- otherwise it is pane mode's (the view's `kawoosh.map("p", …)`, the
-- list keys, and what every pane shares).
function kawoosh._key(name, ev)
  local h = kawoosh._handlers[name]
  if not h then return false end
  local ok, taken = timed(h, ev)
  if not ok then
    kawoosh.echo("view `" .. name .. "`: " .. tostring(taken))
    return false
  end
  return taken == true
end

-- Called from Rust when a command registered here runs.
function kawoosh._run(name, ctx)
  local fn = kawoosh._commands[name]
  if not fn then return end
  local ok, err = timed(fn, ctx)
  if not ok then kawoosh.echo("command `" .. name .. "`: " .. tostring(err)) end
end

-- Called from Rust for each path to open: true when an opener took it.
function kawoosh._open(path, private)
  for _, fn in ipairs(kawoosh._openers) do
    local ok, taken = timed(fn, path, private)
    if not ok then kawoosh.echo(private and "private link unavailable" or ("open `" .. path .. "`: " .. tostring(taken))) end
    if ok and taken then return true end
  end
  return false
end

-- Called from Rust for a plugin's moment opened from the memory pane:
-- true when its kind has an opener.
function kawoosh._memory_open(kind, subject, meta)
  local fn = kawoosh._memory_openers[kind]
  if not fn then return false end
  local ok, err = timed(fn, { kind = kind, subject = subject, meta = meta or {} })
  if not ok then kawoosh.echo("memory `" .. kind .. "`: " .. tostring(err)) end
  return true
end

-- Called from Rust for each scratch buffer a session restored.
function kawoosh._restore(name, h)
  for _, fn in ipairs(kawoosh._restorers) do
    local ok, err = timed(fn, name, h)
    if not ok then kawoosh.echo("restore `" .. name .. "`: " .. tostring(err)) end
  end
end

-- Called from Rust when a watched scratch buffer's text changed.
function kawoosh._change(name)
  local fn = kawoosh._changers[name]
  if not fn then return end
  local ok, err = timed(fn, name)
  if not ok then kawoosh.echo("change `" .. name .. "`: " .. tostring(err)) end
end

-- Called from Rust when a scratch buffer with an on_write is written:
-- false when the hook said the write waits.
function kawoosh._write(name, lines)
  local fn = kawoosh._writers[name]
  if not fn then return true end
  local ok, res = timed(fn, lines)
  if not ok then
    kawoosh.echo("write `" .. name .. "`: " .. tostring(res))
    return true
  end
  return res ~= false
end

-- ---------------------------------------------------------------- tests, eval

-- The test harness (`kawoosh test PATH`, roadmap step 8): a script runs
-- as a coroutine and these yield to the editor, which presses the keys,
-- draws the frames and publishes the state again before resuming — so
-- the line after `kawoosh.press("dd")` reads the buffer as it is then.
-- Outside a test they raise, since there is no harness to yield to.
--
-- kawoosh.press(keys): the keys pressed, as a keymap spells them.
---@param keys string `dd`, `<C-w>v`, `:w<CR>`
---@return nil
function kawoosh.press(keys) coroutine.yield({ press = keys }) end
-- kawoosh.frame([n]): `n` frames drawn, one when left out.
---@param n? integer
---@return nil
function kawoosh.frame(n) coroutine.yield({ frame = n or 1 }) end
-- kawoosh.sleep([ms]): the test waits, ten milliseconds when left out.
---@param ms? number milliseconds
---@return nil
function kawoosh.sleep(ms) coroutine.yield({ sleep = ms or 10 }) end
-- kawoosh.wait(fn[, frames[, what]]): frames until `fn()` holds, ten
-- milliseconds apart for a thread to answer; fails past `frames` (300),
-- the error saying `what` it waited for.
---@param fn fun(): any
---@param frames? integer 300 when left out
---@param what? string
---@return true
function kawoosh.wait(fn, frames, what)
  frames = frames or 300
  for _ = 1, frames do
    if fn() then return true end
    coroutine.yield({ sleep = 10 })
  end
  error("waited " .. frames .. " frames" .. (what and (" for " .. what) or ""), 2)
end

kawoosh.test = {}
-- kawoosh.test.eq(got, want[, what]): fails unless `got == want`, the
-- message naming `what` and both values.
---@param got any
---@param want any
---@param what? string
---@return nil
function kawoosh.test.eq(got, want, what)
  if got ~= want then
    error(string.format("%s: expected %s, got %s", what or "eq", kawoosh._show(want), kawoosh._show(got)), 2)
  end
end
-- kawoosh.test.ok(cond[, what]): fails unless `cond` is truthy.
---@param cond any
---@param what? string the message
---@return nil
function kawoosh.test.ok(cond, what)
  if not cond then error(what or "expected true", 2) end
end
-- kawoosh.test.has(list, item[, what]): fails unless `item` is in `list`.
---@param list? any[]
---@param item any
---@param what? string
---@return nil
function kawoosh.test.has(list, item, what)
  for _, x in ipairs(list or {}) do if x == item then return end end
  error(string.format("%s: %s not in %s", what or "has", kawoosh._show(item), kawoosh._show(list)), 2)
end

-- A value spelled for a message: a table shallowly, its keys in order.
function kawoosh._show(v, depth)
  depth = depth or 0
  if type(v) ~= "table" then
    if type(v) == "string" then return string.format("%q", v) end
    return tostring(v)
  end
  if depth > 2 then return "{…}" end
  local keys = {}
  for k in pairs(v) do keys[#keys + 1] = k end
  table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
  local parts = {}
  local n = #v
  for _, k in ipairs(keys) do
    local val = kawoosh._show(v[k], depth + 1)
    if type(k) == "number" and k >= 1 and k <= n then
      parts[#parts + 1] = val
    else
      parts[#parts + 1] = tostring(k) .. " = " .. val
    end
  end
  return "{ " .. table.concat(parts, ", ") .. " }"
end

-- ---------------------------------------------------------------- reads

-- A pane replayed while its host vouches for it (kui ADR 0045, ADR 0067;
-- docs/design/lua-boundary.md Decision 10): the shell lets kui push a
-- pane's last tree again instead of running its view, when nothing the
-- view read of the host has changed. What a view reads is noted here, by category, as it
-- calls the natives: each native under `kawoosh` and its tables is
-- wrapped once, at boot, with the category its name is in — `editor`
-- (the published snapshot), `fields`, `settings`, `commands`, `memory`,
-- `palette`, `legend`, `clock`, `none` (pure of its arguments) — or
-- `opaque`, for everything else: a write, the file system, a process,
-- the store. A view that called an opaque native, or read the clock,
-- is run every frame; kui's recording counts what it called (`pane
-- read: NAME`), so a pane that will not replay says why.
kawoosh._reads = {}
kawoosh._ran_outside = true
-- The natives as seeded, by their path under `kawoosh` (`buf.close`),
-- for the types file, which reads a native's signature from the Rust
-- half and a Lua function's from its source line.
kawoosh._natives = {}
local READS = {
  -- the editor's snapshot
  buf = "editor", node = "editor", lsp = "editor", diagnostics = "editor",
  mode = "editor", message = "editor", pane = "editor", pane_size = "editor",
  panes = "editor", tabs = "editor", holds = "editor", can = "editor", workspace = "editor",
  language = "editor", image = "editor", _selection_radius = "editor",
  compile_offer = "editor", domains = "editor", _change = "editor",
  -- the working directory, as of the last publish (the editor's
  -- generation hashes it)
  ["fs.cwd"] = "editor",
  -- the Lua views' fields
  _field = "fields", field_text = "fields", field_focus = "fields",
  _field_focus = "fields",
  -- the settings
  opt = "settings", _settings = "settings", secrets = "settings",
  -- the commands and the keymap
  commands = "commands",
  -- the working memory
  memory = "memory", recall = "memory",
  -- the shell's own doors, seeded after this script (`Runtime::track_reads`
  -- wraps them): each a reading of a state the shell keeps a generation of
  themes = "themes", fonts = "fonts", grammars = "grammars", settings = "settings_pane",
  -- the panes' own settings, a legend's fullness among them
  pane_opt = "pane_settings", _legend = "pane_settings",
  -- the palette, the clock
  colors = "palette",
  -- A declaration the view makes each frame, re-made by the shell on a
  -- replay (`Legends::declare`): noted apart.
  _legend_drawn = "legend_drawn",
  _clock = "clock", now = "clock",
  -- pure of their arguments
  icon = "none", icon_names = "none", kind_icon = "none", metrics = "none", fuzzy = "none",
  matcher = "none", json = "none", diff = "none", highlight = "none",
  echo = "none", test = "none", _prof_enter = "none", _prof_leave = "none",
  -- Keep the declaring file's frame visible to the native registration.
  _plugin_of = "none", on_settings = "none", setting = "none",
  ["fs.expand"] = "none", ["fs.join"] = "none", ["fs.parent"] = "none",
  ["fs.basename"] = "none", ["fs.relative"] = "none", ["fs.short"] = "none",
  ["fs.form"] = "none", ["fs.home"] = "none", ["fs.config"] = "none",
  ["fs.dylib"] = "none", ["sqlite.quote"] = "none", ["sqlite.is"] = "none",
}
-- The functions already looked at — wrapped, or Lua's own — so a second
-- walk (the shell's, after it seeds a door of its own later than this
-- script: `kawoosh.grammars`, `kawoosh.fonts`, …) wraps only what is new.
local tracked = setmetatable({}, { __mode = "k" })
local function track_reads(tbl, prefix)
  for k, f in pairs(tbl) do
    if type(k) == "string" then
      if type(f) == "function" and not tracked[f] then
        tracked[f] = true
        -- A native: `string.dump` refuses a C function (the `debug`
        -- library is not loaded here).
        if not pcall(string.dump, f) then
          local full = prefix == "" and k or (prefix .. "." .. k)
          local cat = READS[full] or (prefix ~= "" and READS[prefix]) or "opaque"
          if cat ~= "none" then
            kawoosh._natives[full] = f
            local wrapper = function(...)
              local r = kawoosh._view_reads
              if r then
                if cat == "opaque" then r.opaque[full] = true else r[cat] = true end
              end
              return f(...)
            end
            tracked[wrapper] = true
            tbl[k] = wrapper
          end
        end
      elseif type(f) == "table" and prefix == "" and k:sub(1, 1) ~= "_" then
        track_reads(f, k)
      end
    end
  end
end
-- Once here, and again by the shell (`Runtime::track_reads`) after it
-- seeds its own doors.
function kawoosh._track_reads() track_reads(kawoosh, "") end
kawoosh._track_reads()
