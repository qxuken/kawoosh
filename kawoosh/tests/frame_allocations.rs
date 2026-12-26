//! A warm edit must not materialize the whole document on the UI thread.
//! Measure requests, so the check is independent of wall time and allocator caches.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use kawoosh::{Kawoosh, harness::Harness};

struct Meter;

#[derive(Clone, Copy, Default)]
struct Counts {
    peak: usize,
    requests: usize,
    bytes: usize,
}

thread_local! {
    static COUNTS: Cell<Option<Counts>> = const { Cell::new(None) };
}

fn observe(bytes: usize) {
    let _ = COUNTS.try_with(|cell| {
        if let Some(mut counts) = cell.get() {
            counts.peak = counts.peak.max(bytes);
            counts.requests = counts.requests.wrapping_add(1);
            counts.bytes = counts.bytes.wrapping_add(bytes);
            cell.set(Some(counts));
        }
    });
}

// SAFETY: counting uses a constant-initialized, non-allocating TLS cell.
// Every operation forwards the original pointer and layout to System.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        observe(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        observe(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        observe(size);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Meter = Meter;

#[test]
fn typing_in_a_warm_editor_does_not_copy_the_document() {
    // Many short lines, under the default mask scan limit. Keep the
    // document much larger than any visible row or text layout.
    let text = "ordinary short line of text for the editor\n".repeat(20_000);
    let mut app = Kawoosh::new("sample.txt", &text);
    let mut d = Harness::new(800., 400.);
    d.frame(&mut app);
    d.keys(&mut app, "iabc");
    let view = app.focused_view().unwrap();
    let len = app.ed.buffer_of(view).len();
    const EDITS: usize = 25;
    let samples: [Counts; EDITS] = std::array::from_fn(|_| {
        COUNTS.set(Some(Counts::default()));
        d.keys(&mut app, "d");
        COUNTS.take().unwrap()
    });
    assert_eq!(app.ed.buffer_of(view).len(), len + samples.len());
    let peak = samples.iter().map(|s| s.peak).max().unwrap();
    assert!(
        peak < len / 2,
        "largest request {peak} bytes for a {len}-byte document"
    );
    let median = |mut values: [usize; EDITS]| {
        values.sort_unstable();
        values[values.len() / 2]
    };
    let requests = median(samples.map(|s| s.requests));
    let bytes = median(samples.map(|s| s.bytes));
    // With Kui alpha.91 the warm median on macOS is 459 requests and 71 KB.
    // Leave room for platform fonts, but catch per-row or per-line work.
    assert!(
        requests > 0 && requests <= 625,
        "median {requests} requests"
    );
    assert!(bytes > 0 && bytes <= 105_000, "median {bytes} bytes");
}

/// Each insert changes a row, both sides of its caret and some short
/// status labels. Only the displayed row should add a long layout.
#[test]
fn typing_does_not_cache_a_layout_for_each_caret_edge() {
    let prefix = "a".repeat(512);
    let mut app = Kawoosh::new("sample.txt", &format!("{prefix} tail\n"));
    let mut d = Harness::new(800., 400.);
    d.frame(&mut app);
    d.keys(&mut app, "f iaaa");
    let view = app.focused_view().unwrap();
    assert_eq!(app.ed.views[view].sels.primary().head, prefix.len() + 3);
    let before = d.core.text_cache_bytes();
    d.keys(&mut app, "aaaa");
    let added = d.core.text_cache_bytes().saturating_sub(before);
    assert_eq!(app.ed.views[view].sels.primary().head, prefix.len() + 7);
    // Alpha.91 added 55 KB on macOS. Retaining the shaping buffers for
    // these four edits used to cost over a megabyte.
    assert!(added < 250_000, "four edits added {added} bytes of layouts");
}

#[test]
fn linewise_clipboard_put_and_cycle_do_not_copy_the_removed_range() {
    let text = "long enough for many pages\n".repeat(40_000);
    let mut app = Kawoosh::new("sample.txt", text.trim_end());
    let mut d = Harness::new(800., 400.);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    app.ed.adopt_clipboard("Y");
    d.press(&mut app, "ggVG");
    for (keys, expected) in [("", "X"), ("[p", "Y"), ("]p", "X")] {
        COUNTS.set(Some(Counts::default()));
        if keys.is_empty() {
            app.ed.paste_text_marked(v, "X", false);
        } else {
            d.press(&mut app, keys);
        }
        let counts = COUNTS.take().unwrap();
        assert_eq!(app.ed.buffer_of(v).text(), expected);
        assert!(
            counts.peak < text.len() / 2,
            "largest allocation {}",
            counts.peak
        );
    }
}

#[test]
fn enter_shares_the_syntax_reader_across_carets_on_one_long_line() {
    use kawoosh_editor::{KeyStroke, Selection, Selections};

    const CARETS: usize = 256;
    let source = format!("fn f() {{\n    //{}\n}}\n", "x".repeat(64 * 1024));
    let mut app = Kawoosh::new("long.rs", &source);
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    app.ed.buffers[id].language = "rust".into();
    let mut d = Harness::new(900., 500.);
    d.frame(&mut app);
    app.wait_for_syntax();
    d.frame(&mut app);
    let unit = app.ed.indent_unit(id);
    // The fallback without a grammar would pass the allocation budget too.
    assert!(
        app.ed
            .indenter
            .as_mut()
            .unwrap()
            .new_line(id, &app.ed.buffers[id], 20, &unit)
            .is_some()
    );
    app.ed.views[v].sels = Selections {
        items: (20..20 + CARETS).map(Selection::point).collect(),
        primary: 0,
    };
    app.ed.key(v, KeyStroke::plain("i"));
    let enter = KeyStroke::plain("enter");
    COUNTS.set(Some(Counts::default()));
    app.ed.key(v, enter);
    let counts = COUNTS.take().unwrap();
    assert_eq!(app.ed.buffer_of(v).line_count(), CARETS + 4);
    assert_eq!(app.ed.views[v].sels.len(), CARETS);
    // Allow per-caret edits and query results. A fresh 64 KiB copy at
    // every offset used to request more than 16 MiB for this keystroke.
    assert!(
        counts.bytes > 0 && counts.bytes < 2 * 1024 * 1024,
        "Enter allocated {} bytes for {CARETS} carets",
        counts.bytes
    );
}

/// The first completion after parsing a large file. Measure one source
/// at a time, through delivery of its answer, with only one matching name.
fn completion_index_bytes(source: &'static str) -> usize {
    use kawoosh_editor::{Layer, Setting};
    use std::fmt::Write;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("outline.rs");
    let mut text = String::new();
    for i in 0..10_000 {
        writeln!(text, "fn function_{i}() {{}}").unwrap();
    }
    text.push_str("fn zebra() {}\n// zeb");
    std::fs::write(&file, text).unwrap();

    let mut app = Kawoosh::from_file(&file);
    app.ed.settings.set(
        Layer::Session,
        "completion.sources",
        Setting::List(vec![Setting::Str(source.into())]),
    );
    let mut d = Harness::new(800., 400.);
    app.wait_for_open();
    d.frame(&mut app);
    app.wait_for_syntax();
    d.press(&mut app, "GA");
    d.settle(&mut app);

    COUNTS.set(Some(Counts::default()));
    d.press(&mut app, "<C-Space>");
    app.wait_for_jobs();
    let counts = COUNTS.take().unwrap();
    assert_eq!(app.completion.candidates_from(), [("zebra".into(), source)]);
    counts.bytes
}

#[test]
fn completion_indexes_words() {
    let bytes = completion_index_bytes("buffer_words");
    eprintln!("words requested {bytes} bytes");
    assert!(bytes < 2_200_000, "words requested {bytes} bytes");
}

#[test]
fn completion_indexes_symbols() {
    let bytes = completion_index_bytes("buffer_symbols");
    eprintln!("symbols requested {bytes} bytes");
    assert!(bytes < 3_600_000, "symbols requested {bytes} bytes");
}

/// A mask elsewhere must not require copying the same long line for
/// every name. A mask covering only part of a name still hides it.
#[test]
fn completion_checks_only_the_symbols_that_can_reach_a_mask() {
    use kawoosh_editor::{Layer, Setting};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("outline.rs");
    let text = format!(
        "fn zebra_hidden() {{}}\n{}\n// zeb",
        "fn zebra() {} ".repeat(1_000)
    );
    std::fs::write(&file, text).unwrap();
    let mut app = Kawoosh::from_file(&file);
    app.ed.settings.set(
        Layer::Session,
        "completion.sources",
        Setting::List(vec![Setting::Str("buffer_symbols".into())]),
    );
    let mut d = Harness::new(800., 400.);
    d.extension("lua", app.attach_lua().unwrap()).unwrap();
    app.wait_for_open();
    d.frame(&mut app);
    app.wait_for_syntax();
    app.run_lua_source("mask", "kawoosh.buf.mask({{9,15}})");
    d.press(&mut app, "GA");
    d.settle(&mut app);
    COUNTS.set(Some(Counts::default()));
    d.press(&mut app, "<C-Space>");
    app.wait_for_jobs();
    let counts = COUNTS.take().unwrap();
    eprintln!("masked symbols requested {} bytes", counts.bytes);
    assert_eq!(app.completion.candidates(), ["zebra"]);
    assert!(
        counts.bytes < 2_000_000,
        "masked symbols requested {} bytes",
        counts.bytes
    );
}

/// Moving onto and across a long line only needs its prefix.
#[test]
fn line_motions_do_not_copy_the_whole_line() {
    use kawoosh_editor::{Editor, KeyStroke, motions};

    let text = format!("abc\r\n\t\u{2003}{}\r\n\r\nend", "x".repeat(1 << 20));
    let mut ed = Editor::new();
    let id = ed.add_buffer(kawoosh_doc::Buffer::new("long.txt", &text));
    let v = ed.add_view(id);
    ed.key(v, KeyStroke::plain("l"));

    COUNTS.set(Some(Counts::default()));
    ed.key(v, KeyStroke::plain("j"));
    let column = ed.views[v].sels.primary().head;
    ed.key(v, KeyStroke::plain("^"));
    let nonblank = ed.views[v].sels.primary().head;
    let indent = motions::indent_of(&ed.buffers[id], 1);
    ed.key(v, KeyStroke::plain("}"));
    let counts = COUNTS.take().unwrap();

    assert_eq!(column, "abc\r\n\t".len());
    assert_eq!(nonblank, "abc\r\n\t\u{2003}".len());
    assert_eq!(indent, "\t");
    assert_eq!(
        ed.views[v].sels.primary().head,
        text.len() - "\r\nend".len()
    );
    eprintln!("motions requested {} bytes", counts.bytes);
    assert!(
        counts.bytes < 64 * 1024,
        "motions requested {} bytes",
        counts.bytes
    );
}
