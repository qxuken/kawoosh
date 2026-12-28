// On Windows the window's binary is a GUI program: opened from Explorer
// or the Start menu it brings no console with it. cmd and PowerShell
// neither wait for a GUI program nor take its output (`$x = kawoosh.exe
// pick dirs` is empty, `for /f` reads nothing), so from them the CLI
// half is `kawoosh.com`, a console program beside it that they find
// first by the name `kawoosh` and that runs this one and waits
// (`bin/cli.rs`); nushell and Git bash wait for either. A terminal's
// `$EDITOR`, which has to be waited for, is `kawoosh-edit`.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::Path;

use kawoosh::Kawoosh;
use kawoosh::logger::Logger;
use kawoosh::notify::Level;
use kawoosh_systems::WakeHandle;
use kui_native::Core;

/// The bundled faces — every file in `fonts/` — loaded onto a core
/// the launcher then opens the window on (`Launcher::core`): Iosevka,
/// which every mono run names by `FontId`, so a machine with no Iosevka
/// installed draws the same glyphs; the families shipped to pick from
/// (Intel One Mono, fonts.md Decision 6); and Nerd Fonts' symbols
/// (`Symbols Nerd Font Mono`, a cell wide), which no run names — first of
/// the fallbacks (`fonts::set_fallbacks`), it is where a face without an
/// icon's code point finds it, so a prompt's or a listing's icons draw on
/// a machine with no Nerd Font installed. The user's own folder is
/// `fonts.rs`'s.
/// The shipped families come back too (`fonts::load_shipped`), for the
/// fonts pane's order.
fn load_fonts(core: &mut Core) -> (Option<kui_native::FontId>, HashSet<String>) {
    let shipped = kawoosh::fonts::load_shipped(core, &kawoosh::fonts::shipped_dir());
    let bundled = core
        .system_font_families()
        .into_iter()
        .find(|f| f.contains("Iosevka"))
        .and_then(|family| core.add_system_font(&family));
    kawoosh::fonts::set_fallbacks(core, bundled);
    (bundled, shipped)
}

/// `kawoosh edit [--wait] [+LINE] PATH…`, `kawoosh ex LINE`, `kawoosh
/// theme` and `kawoosh pick SOURCE [QUERY]`: the CLI shim, talking to
/// the running instance over `$KAWOOSH_SOCKET` (mvp.md Decision 3b) —
/// or, from a terminal not Kawoosh's, to the Kawoosh started last; for
/// `edit`, one started when none runs.
/// `edit --wait` is what every pty's `$EDITOR` runs (as
/// `kawoosh-edit`, `app::shipped_editor`), `theme`
/// answers `dark` or `light` — what a shell's prompt hook reads to pick
/// its palette, since a running shell cannot see `TERM_APPEARANCE`
/// change (roadmap step 6) — and `pick` is kawoosh's picker for a shell
/// (`cd (kawoosh pick dirs)`, roadmap step 24).
fn shim(args: &[String]) -> anyhow::Result<bool> {
    use kawoosh_systems::io::{Request, send_request};
    let Some(verb) = args.first().map(String::as_str) else {
        return Ok(false);
    };
    if !matches!(verb, "edit" | "ex" | "theme" | "pick" | "keys" | "wait") {
        return Ok(false);
    }
    // A file to edit starts a Kawoosh when none runs; the other verbs
    // ask one that is there — a prompt hook's `kawoosh theme` opens no
    // window.
    let found = if verb == "edit" && args.len() > 1 {
        kawoosh::running::socket_or_start()
            .map_err(|e| anyhow::anyhow!("{verb}: no running kawoosh, and none started: {e}"))?
    } else {
        kawoosh::running::socket().ok_or_else(|| anyhow::anyhow!("{verb}: no running kawoosh"))?
    };
    let (sock, outside) = found;
    // From some other program's terminal: the window that opens the
    // file, or shows the picker, comes to the front.
    if let Some(pid) = outside
        && matches!(verb, "edit" | "pick")
    {
        kawoosh::running::raise(pid);
    }
    if verb == "theme" {
        kawoosh::outln!("{}", send_request(&sock, &Request::Theme)?);
        return Ok(true);
    }
    // `kawoosh pick dirs`: what is picked on stdout, or nothing and
    // status 1 when the picker is closed — so a shell's `cd (kawoosh
    // pick dirs)` goes nowhere on `<Esc>`.
    if verb == "pick" {
        let Some(source) = args.get(1) else {
            anyhow::bail!("pick: which source? (kawoosh pick dirs)");
        };
        let reply = send_request(
            &sock,
            &Request::Pick {
                source: source.clone(),
                query: args[2..].join(" "),
            },
        )?;
        if reply.is_empty() {
            std::process::exit(1);
        }
        kawoosh::outln!("{reply}");
        return Ok(true);
    }
    // `kawoosh keys '<C-w>v'`, `kawoosh wait`: a headless kawoosh's
    // (docs/design/headless.md), reached through `$KAWOOSH_SOCKET`.
    if verb == "keys" || verb == "wait" {
        let request = match verb {
            "keys" => Request::Keys {
                notation: args[1..].join(" "),
            },
            _ => Request::Wait,
        };
        let reply = send_request(&sock, &request)?;
        if !reply.is_empty() {
            kawoosh::outln!("{reply}");
        }
        return Ok(true);
    }
    if verb == "ex" {
        let reply = send_request(
            &sock,
            &Request::Ex {
                line: args[1..].join(" "),
            },
        )?;
        if !reply.is_empty() {
            kawoosh::outln!("{reply}");
        }
        return Ok(true);
    }
    kawoosh_systems::io::edit(&sock, &args[1..], false)?;
    Ok(true)
}

const REUSE: &str = "--reuse";

/// `kawoosh --reuse [PATH]`: what Explorer's Open with and a folder's
/// "Open in Kawoosh" run (`cargo xtask app`). PATH goes to the
/// Kawoosh running already, the one started last, and its window comes
/// to the front, as Finder hands a document to the running app. True
/// when one took it; false, and this one opens a window of its own.
fn hand_over(path: Option<&String>) -> bool {
    use kawoosh_systems::io::{Request, edit, send_request};
    for (pid, sock) in kawoosh::running::sockets() {
        let taken = match path {
            Some(p) => edit(&sock, std::slice::from_ref(p), false).is_ok(),
            // Nothing to open: asked whether it answers, to be raised.
            None => send_request(&sock, &Request::Theme).is_ok(),
        };
        if taken {
            kawoosh::running::raise(pid);
            return true;
        }
    }
    false
}

/// On Windows, the console `kawoosh` was run from, for what the CLI
/// half prints: a GUI program has none of its own. A pipe or file it
/// was handed — by nushell, Git bash, `Start-Process
/// -RedirectStandardOutput`, `kawoosh.com` — is already its output and
/// stays so. Run as `kawoosh.exe` from cmd or PowerShell it is neither
/// waited for nor handed their pipe: the prompt comes back before the
/// output, which goes to the console or nowhere (`kawoosh.com` is the
/// CLI there, `bin/cli.rs`).
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: no preconditions; with no parent console it fails and
    // changes nothing.
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// What `RUST_LOG` asks: the level the log keeps from (`trace` when it
/// says so, else `debug`) and the stderr sink's threshold — the level
/// named (`trace`, `debug`, `info`, `warn`, `error`), `off` for none,
/// `info` on a bare terminal, none otherwise.
fn log_levels() -> (Level, Option<Level>) {
    use std::io::IsTerminal;
    let asked = std::env::var("RUST_LOG")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase());
    let stderr = match asked.as_deref() {
        Some("off") => None,
        Some(l) if Level::parse(l).is_some() => Level::parse(l),
        _ if std::io::stderr().is_terminal() => Some(Level::Info),
        _ => None,
    };
    let keep = match asked.as_deref() {
        Some("trace") => Level::Trace,
        _ => Level::Debug,
    };
    (keep, stderr)
}

/// `kawoosh --help`: every way in, and the variables each one reads.
const USAGE: &str = "\
kawoosh — a modal editor with terminals, on kui

Usage:
  kawoosh [PATH]                 open PATH (a directory is listed); none
                                 picks up the last session
  kawoosh -- PATH                open a PATH that starts with a dash
  kawoosh test SCRIPT.lua...     run Lua tests against a headless editor;
                                 exits 0 when every one passes
  kawoosh --headless [--size WxH] [--scale N] [--no-config] [--motion]
                   [--dark|--light] [PATH]
                                 the editor with no window, driven over its
                                 socket (printed first as KAWOOSH_SOCKET=…);
                                 never the last session, a state db of its
                                 own; --no-config reads none of kawoosh's
                                 config, yours or the project's

From a terminal inside kawoosh (through $KAWOOSH_SOCKET), or from any
other to the kawoosh started last:
  kawoosh edit [--wait|-w] [+LINE] PATH...
                                 open the paths in the running instance;
                                 --wait returns when the buffer is closed
  kawoosh ex LINE                run LINE as a : command there
  kawoosh keys NOTATION          press keys in a headless kawoosh (<C-w>v,
                                 :w<CR>); answers after the frame they reach
  kawoosh wait                   answer once a headless kawoosh is idle
  kawoosh theme                  print `dark` or `light`
  kawoosh lsp install NAME...    install a language server into kawoosh's
                                 own servers/ folder (update, remove, list)
  kawoosh format install NAME... install a formatter there, as a server is
                                 (update, outdated, remove, list)
  kawoosh pick SOURCE [QUERY]    the picker on SOURCE (dirs, files, …);
                                 prints what is picked, or exits 1

Asked once, from anywhere:
  kawoosh default-editor [status|on|off] [EXT...] [--dry-run]
                                 make Kawoosh the system's default editor
                                 for the text types it knows (on), give
                                 them back (off), or say which it is
  kawoosh-edit [+LINE] PATH...   edit --wait as one program: $EDITOR

Options:
  -h, --help                     print this and exit
  -V, --version                  print the version and exit
  --languages                    print the languages this build knows and
                                 their extensions, as JSON
  --desktop-entry                print the kawoosh.desktop that runs this
                                 binary (Linux)
  --after PID                    open once process PID has exited: what
                                 :relaunch starts
  --reuse [PATH]                 open PATH in the kawoosh running already,
                                 its window raised; with none running, as
                                 `kawoosh PATH`: what Explorer runs

Environment:
  RUST_LOG           stderr log level (trace, debug, info, warn, error, off)
  KAWOOSH_INIT       init.lua (default: $XDG_CONFIG_HOME/kawoosh/init.lua)
  KAWOOSH_SETTINGS   settings.lua (default: $XDG_CONFIG_HOME/kawoosh/settings.lua)
  KAWOOSH_FONTS      your fonts folder (default: $XDG_CONFIG_HOME/kawoosh/fonts)
  KAWOOSH_STATE      the state db (default: $XDG_DATA_HOME/kawoosh/state.db)
  KAWOOSH_TYPES      where the Lua type stubs go (default: a folder per build under types/ beside the db)
  KAWOOSH_SERVERS    language servers and formatters kawoosh installs (default: servers/ beside the db)
";

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Run as `kawoosh-edit` (a terminal's `$EDITOR`): `edit --wait`.
    let named = std::env::args().next().and_then(|a| {
        Path::new(&a)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    });
    if named.as_deref() == Some(kawoosh::EDITOR_SHIM) {
        args.splice(0..0, ["edit".to_string(), "--wait".to_string()]);
    }
    let after_dashes = args.first().is_some_and(|a| a == "--");
    let reuse = args.first().is_some_and(|a| a == REUSE);
    // A verb or a flag: the CLI half, whose output wants a console.
    if kawoosh::cli::is_cli(&args) {
        attach_console();
    }
    match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            kawoosh::out!("{USAGE}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            kawoosh::outln!("kawoosh {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        // What Info.plist's document types are compiled from
        // (cargo xtask app).
        Some("--languages") => {
            kawoosh::outln!("{}", kawoosh::grammars::languages_json());
            return Ok(());
        }
        // What cargo xtask app installs as kawoosh.desktop.
        #[cfg(all(unix, not(target_os = "macos")))]
        Some("--desktop-entry") => {
            return match kawoosh::default_editor::desktop_entry() {
                Ok(text) => {
                    kawoosh::out!("{text}");
                    Ok(())
                }
                Err(e) => Err(anyhow::anyhow!("--desktop-entry: {e}")),
            };
        }
        // `--after PID`: started by that Kawoosh's `:relaunch`, to open
        // once it has gone — its session saved, its store let go.
        Some(kawoosh::update::AFTER) => {
            let Some(pid) = args.get(1).and_then(|p| p.parse::<u32>().ok()) else {
                kawoosh::errln!("kawoosh: --after takes a process id");
                std::process::exit(2);
            };
            args.drain(..2);
            if !kawoosh::update::gone_within(pid, kawoosh::update::QUIT) {
                kawoosh::errln!("kawoosh: process {pid} did not quit");
                std::process::exit(1);
            }
        }
        // `kawoosh lsp install yaml`: servers installed with no window
        // (docs/design/lsp-installs.md).
        Some("lsp") => {
            std::process::exit(kawoosh::lsp_cli::run(&args[1..]));
        }
        // `kawoosh format install prettier`: formatters, the same way
        // (docs/design/formatter-installs.md).
        Some("format") => {
            std::process::exit(kawoosh::format_cli::run(&args[1..]));
        }
        Some("catalog") => {
            std::process::exit(kawoosh::tool_catalog::run(&args[1..]));
        }
        // `kawoosh default-editor on`: the system's default for the
        // text types, only when asked (docs/design/default-editor.md).
        Some("default-editor") => {
            std::process::exit(kawoosh::default_editor::cli(&args[1..]));
        }
        // What follows is a path, dash or not, as after `--`.
        Some(REUSE) => {
            args.remove(0);
            if hand_over(args.first()) {
                return Ok(());
            }
        }
        // Everything after is a path, dash or not.
        Some("--") => {
            args.remove(0);
        }
        // `kawoosh --headless`: the editor with no window, driven over
        // its socket (docs/design/headless.md).
        Some("--headless") => {
            return headless(&args[1..]);
        }
        // A mistyped flag is not a file to create.
        Some(a) if a.starts_with('-') && a != "-" => {
            kawoosh::errln!("kawoosh: unknown option {a} (kawoosh --help lists them)");
            std::process::exit(2);
        }
        _ => {
            if shim(&args)? {
                return Ok(());
            }
        }
    }
    // `kawoosh test PATH…`: Lua test scripts against a headless editor
    // (`harness.rs`), no window, the exit code the verdict.
    if args.first().map(String::as_str) == Some("test") && !after_dashes && !reuse {
        std::process::exit(kawoosh::harness::run_files(&args[1..]));
    }
    let path = args.first().cloned();
    // The logger before anything logs: its records wait in the sink
    // until the app's first frame drains them.
    let wake = WakeHandle::new();
    let (keep, stderr) = log_levels();
    let log_sink = Logger::install(wake.named("log"), keep);
    // Native fonts, file loaders and platform conventions live in the host
    // session; a bare Core is portable from kui alpha.80 onwards.
    let mut core = kui_native::system::new_core();
    let (font, shipped) = load_fonts(&mut core);
    let mut app = initial_app(path.is_some());
    app.bundled_font = font;
    app.shipped_fonts(shipped);
    app.face.id = font;
    app.log_sink = log_sink;
    app.notes.stderr = stderr;
    app.notes.keep = keep;
    app.share_wake(wake);
    let ext = app.attach_lua().map_err(|e| anyhow::anyhow!("lua: {e}"))?;
    app.open_store(None);
    // Opened outside a terminal — from Finder, the Dock, a Linux
    // desktop's launcher — the PATH is launchd's or the session's, with
    // nothing the shell's rc files add: a shell is asked for its own on
    // a thread, and the children get it (`shell_env`), the config's own
    // among them. From a terminal it is the shell's already.
    app.config.ask_shell = cfg!(unix) && !std::io::stdin().is_terminal();
    app.load_config();
    // After the config, so what `init.lua` and the plugins added is in
    // the types lua-language-server reads.
    if let Some(dir) = kawoosh::types::types_dir() {
        kawoosh::types::claim_build_dir(&dir);
        app.write_lua_types(&dir);
    }
    // The path opens after the config, so a plugin's opener sees it — a
    // directory is listed; a bare launch picks up where the last one
    // left off (mvp.md D7).
    match &path {
        Some(p) => app.open_first(Path::new(p)),
        None => {
            app.restore_session();
        }
    }
    // A new Kawoosh installed over the executable this one runs from,
    // or beside its folder, offered as it lands, and what `:relaunch`
    // starts again (`update.rs`). Resolved now: `kawoosh` on the PATH
    // is a link into the app, and Linux names the file as it is later.
    if let Ok(exe) = std::env::current_exe().and_then(|e| kawoosh_systems::fs::canonicalize(&e)) {
        app.watch_update(&exe);
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        app.check_release(false);
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn kawoosh_install_services();
        }
        // SAFETY: on the main thread, before AppKit finishes launching.
        unsafe { kawoosh_install_services() };
    }
    let launcher = kui_native::app("kawoosh")
        // The title row is kawoosh's (chrome.rs): the cwd and the
        // status blocks in it, the platform's controls kept.
        .custom_titlebar()
        .size(1100.0, 760.0)
        .min_size(480.0, 320.0)
        .icon_resource(ICON_RESOURCE);
    window_icon(launcher)
        .core(core)
        .extension_as("lua", ext)
        .run(app)
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// `kawoosh --headless [--size WxH] [--scale N] [--no-config] [--motion]
/// [--dark|--light] [PATH]`: the window's startup on kui's runner with no
/// window (kui ADR 0057), never the last session and a state db of its
/// own. Its first line out is `KAWOOSH_SOCKET=…`, for `kawoosh ex`,
/// `kawoosh keys` and `kawoosh wait` to reach it; it ends on `:qa`, on
/// SIGTERM, SIGINT or SIGHUP, or when a pipe on its stdin closes.
fn headless(args: &[String]) -> anyhow::Result<()> {
    let opts = match kawoosh::headless::Options::parse(args) {
        Ok(o) => o,
        Err(e) => {
            kawoosh::errln!("kawoosh: {e}");
            std::process::exit(2);
        }
    };
    // SAFETY: one thread so far; nothing has read the environment.
    let scratch = unsafe { kawoosh::headless::Scratch::make(opts.no_config) }
        .map_err(|e| anyhow::anyhow!("--headless: its directory: {e}"))?;
    let wake = WakeHandle::new();
    let (keep, stderr) = log_levels();
    let log_sink = Logger::install(wake.named("log"), keep);
    let mut core = kui_native::system::new_core();
    let (font, shipped) = load_fonts(&mut core);
    let path = opts.path.clone();
    let mut app = initial_app(path.is_some());
    app.headless = Some(kawoosh::headless::Headless::new(opts.no_config));
    app.bundled_font = font;
    app.shipped_fonts(shipped);
    app.face.id = font;
    app.log_sink = log_sink;
    app.notes.stderr = stderr;
    app.notes.keep = keep;
    app.share_wake(wake);
    let ext = app.attach_lua().map_err(|e| anyhow::anyhow!("lua: {e}"))?;
    app.open_store(Some(&scratch.state()));
    app.config.ask_shell = cfg!(unix) && !std::io::stdin().is_terminal();
    app.load_config();
    // No last session: a run starts where it is told, and the user's next
    // window is not left on its files.
    if let Some(p) = &path {
        app.open_first(Path::new(p));
    }
    let (w, h) = opts.size;
    let mut runner = kui_native::app("kawoosh")
        .custom_titlebar()
        .core(core)
        .extension_as("lua", ext)
        .system(opts.system())
        .open_headless(app, w, h, opts.scale);
    let input = runner.input();
    if let Some(hl) = runner.app_mut().headless.as_mut() {
        hl.attach(input.clone());
    }
    let Some(sock) = runner.app_mut().socket.clone() else {
        let want = kawoosh::headless::socket_path();
        // The usual reason, and the one the log does not reach a caller
        // with: a unix socket's path is capped (104 bytes on macOS).
        let long = if want.as_os_str().len() > 100 {
            "; its path is too long for a socket — set XDG_RUNTIME_DIR to a short directory"
        } else {
            ""
        };
        anyhow::bail!("--headless: no command socket at {}{long}", want.display());
    };
    kawoosh::outln!("KAWOOSH_SOCKET={}", sock.display());
    end_on_signals(&input);
    end_on_closed_stdin(&input);
    runner.run();
    drop(scratch);
    Ok(())
}

/// SIGTERM, SIGINT and SIGHUP end a headless run as `:qa` would: its
/// teardown runs and its socket goes.
#[cfg(unix)]
fn end_on_signals(input: &kui_native::HeadlessInput) {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP]) else {
        return;
    };
    let input = input.clone();
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            input.close();
        }
    });
}

#[cfg(not(unix))]
fn end_on_signals(_input: &kui_native::HeadlessInput) {}

/// A pipe on stdin that closes — the parent that started the run gone —
/// ends it, so a driver that dies leaves no run behind. A terminal or
/// `/dev/null` on stdin is not watched: nothing closes them.
fn end_on_closed_stdin(input: &kui_native::HeadlessInput) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let piped = std::fs::metadata("/dev/stdin").is_ok_and(|m| m.file_type().is_fifo());
        if !piped {
            return;
        }
        let input = input.clone();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            input.close();
        });
    }
    #[cfg(not(unix))]
    let _ = input;
}

/// The icon `kawoosh.rc` links into kawoosh.exe (`1 ICON`), which the
/// windows are given on Windows: the title bar, Alt-Tab and the taskbar
/// each take the `.ico`'s frame for their size. Nothing elsewhere.
const ICON_RESOURCE: u16 = 1;

/// The window's icon as pixels, for X11's window manager: the PNG
/// rendered from `kawoosh-icon.svg` (assets/icons/README.md). Windows has
/// the resource above; macOS draws Kawoosh.app's `.icns` in the Dock, and
/// Wayland the `Icon` of the `.desktop` file the window's app id names,
/// with no window icon on either. kui gives the window no app id yet, so
/// on Wayland the compositor finds no `kawoosh.desktop` for it
/// (`cargo xtask app` installs one, `Icon=kawoosh`).
#[cfg(all(unix, not(target_os = "macos")))]
fn window_icon(launcher: kui_native::Launcher) -> kui_native::Launcher {
    match icon_rgba() {
        Ok((rgba, w, h)) => launcher.icon(rgba, w, h),
        Err(e) => {
            log::warn!("the window icon did not decode: {e}");
            launcher
        }
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn window_icon(launcher: kui_native::Launcher) -> kui_native::Launcher {
    launcher
}

/// `kawoosh-128.png` as straight RGBA and its size.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn icon_rgba() -> anyhow::Result<(Vec<u8>, u32, u32)> {
    const PNG: &[u8] = include_bytes!("../../assets/icons/kawoosh-128.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(PNG));
    // A palette or 16-bit samples as 8-bit RGBA; an export without alpha
    // is refused below rather than guessed at.
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf)?;
    anyhow::ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "{:?} at {:?} bits, not RGBA8",
        info.color_type,
        info.bit_depth
    );
    buf.truncate(info.buffer_size());
    Ok((buf, info.width, info.height))
}

fn initial_app(has_path: bool) -> Kawoosh {
    use kawoosh_editor::{Selection, Selections};
    if has_path {
        return Kawoosh::new("*scratch*", "");
    }
    let mut app = Kawoosh::new("*scratch*", &format!("{INTRO}{SCRATCH}"));
    let v = app.focused_view().unwrap();
    app.ed.views[v].sels = Selections::single(Selection::point(INTRO.len()));
    app
}

// The first line after the introduction is the practice line.
const INTRO: &str = "kawoosh\n\nPress i to type and Esc to return to Normal mode. Try it below.\n";
const SCRATCH: &str = "

This scratch buffer stays with the session. Use :w PATH to save it.

:tutor           edit three words at once, then learn the keys
:tutor fork      keep two leads open in separate tabs
:tutor json      expand and compact nested JSON
:help workflows  search by example, review a failure, check recovery
:help            browse help or type :help TOPIC for a command or key

Space ?          see available keys (Space is the leader)
Space f          find a file     -  list the folder     :term  open a shell
:q               quit and keep unsaved edits in the session
";

#[cfg(test)]
mod tests {
    #[test]
    fn first_edit_uses_a_blank_line_and_keeps_the_instructions() {
        let mut app = super::initial_app(false);
        let mut h = kawoosh::harness::Harness::new(900., 500.);
        let v = app.focused_view().unwrap();
        let before = app.ed.buffer_of(v).text();
        h.frame(&mut app);
        h.press(&mut app, "iHello world<Esc>");
        let text = app.ed.buffer_of(v).text();
        assert!(text.contains("\nHello world\n"), "{text}");
        assert_eq!(text.replace("Hello world", ""), before);
        assert!(text.contains("Press i to type and Esc to return to Normal mode"));
        assert_eq!(app.ed.mode(v), kawoosh_editor::Mode::Normal);
    }

    /// The PNG the X11 window is given decodes to the RGBA kui takes, at
    /// the size assets/icons/README.md says it was rendered.
    #[test]
    fn the_window_icon_decodes_to_rgba() {
        let (rgba, w, h) = super::icon_rgba().unwrap();
        assert_eq!((w, h), (128, 128));
        assert_eq!(rgba.len(), 128 * 128 * 4);
        // The rounded square's corner is clear, its middle is not.
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[(64 * 128 + 64) * 4 + 3], 255);
    }
}
