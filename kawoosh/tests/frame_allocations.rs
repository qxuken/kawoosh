//! A warm edit must not materialize the whole document on the UI thread.
//! Measure requests, so the check is independent of wall time and allocator caches.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use kawoosh::{Kawoosh, harness::Harness};

struct Meter;

thread_local! {
    static PEAK: Cell<Option<usize>> = const { Cell::new(None) };
}

fn observe(bytes: usize) {
    let _ = PEAK.try_with(|peak| {
        if let Some(old) = peak.get() {
            peak.set(Some(old.max(bytes)));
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
    PEAK.set(Some(0));
    d.keys(&mut app, "d");
    let peak = PEAK.take().unwrap();
    assert_eq!(app.ed.buffer_of(view).len(), len + 1);
    assert!(
        peak < len / 2,
        "largest request {peak} bytes for a {len}-byte document"
    );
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
    let added = d.core.text_cache_bytes() - before;
    assert_eq!(app.ed.views[view].sels.primary().head, prefix.len() + 7);
    assert!(
        added < 1_600_000,
        "four edits added {added} bytes of layouts"
    );
}
