//! Literal filtering must give the same results as searching the whole text,
//! including when a match straddles a region, stride, or budget boundary.
use kawoosh::Kawoosh;
use kawoosh_editor::search::{Search, Walk, count_on, find_backward, find_forward, walk_forward};
use text_buffer::literal_index::REGION;

#[test]
fn mapped_search_matches_the_regex_across_boundaries_and_after_edits() {
    // A fresh file exercises the same parallel indexer as opening it in a window.
    let stride = text_buffer::SPAN_MAX;
    let mut bytes = vec![b'.'; stride + 3 * REGION];
    for (at, word) in [
        (100, "Marker"),
        (201, "mARKER"),
        (302, "MARKER"),
        (403, "marker"),
        (REGION - 2, "Marker"),
        (stride - 3, "Marker"),
        (stride + REGION, "MarKer"),
        (stride + REGION + 20, "ſample"),
        (bytes.len() - 9, "ababababa"),
    ] {
        bytes[at..at + word.len()].copy_from_slice(word.as_bytes());
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("search.log");
    std::fs::write(&path, &bytes).unwrap();
    let mut app = Kawoosh::new("scratch", "");
    let id = app.open_on_io_thread(&path, bytes.len());
    app.wait_for_open();
    let buf = &mut app.ed.buffers[id];
    let original = buf.tree().clone();
    assert!(original.indexed_mapping().is_some());

    for (pattern, ignore_case) in [
        ("marker", true),
        ("Marker", false),
        ("sample", true),
        ("zzmissing", true),
        ("abababa", true),
        ("mark", true),
        ("[mM]arker", false),
    ] {
        let re = Search::new(pattern, ignore_case).unwrap().re;
        let hits: Vec<_> = re.find_iter(&bytes).map(|m| m.range()).collect();
        assert_eq!(count_on(&original, &re, 2), hits.len(), "{pattern}");
        for from in [0, 100, 101, REGION - 1, stride - 4, bytes.len()] {
            assert_eq!(
                find_forward(&original, &re, from),
                re.find_at(&bytes, from).map(|m| m.range()),
                "{pattern} from {from}"
            );
            assert_eq!(
                find_backward(&original, &re, from),
                hits.iter().rev().find(|r| r.start < from).cloned(),
                "{pattern} before {from}"
            );
        }
    }
    let re = Search::new("marker", true).unwrap().re;
    assert_eq!(
        walk_forward(&original, &re, REGION - 8, 7),
        Walk::Found(REGION - 2..REGION + 4)
    );
    buf.replace(10..16, "marker");
    assert!(buf.tree().indexed_mapping().is_none());
    assert_eq!(find_forward(buf.tree(), &re, 0), Some(10..16));
    assert_eq!(find_forward(&original, &re, 0), Some(100..106));
}

#[test]
fn searches_follow_shifted_offsets_and_joins_through_bulk_edits_and_compaction() {
    let mut bytes = vec![b'.'; REGION * 3 + 128];
    let word = b"RareFindMarker";
    bytes[40..40 + word.len()].copy_from_slice(word);
    let at = REGION - 3;
    bytes[at..at + 8].copy_from_slice(b"RareXXXX");
    bytes[at + 8..at + 18].copy_from_slice(b"FindMarker");
    let tail = 2 * REGION;
    bytes[tail..tail + 10].copy_from_slice(b"FindMarker");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edit.log");
    std::fs::write(&path, &bytes).unwrap();
    let mut app = Kawoosh::new("scratch", "");
    let id = app.open_on_io_thread(&path, bytes.len());
    app.wait_for_open();
    let original = app.ed.buffers[id].tree().clone();
    let re = Search::new("rarefindmarker", true).unwrap().re;
    let mut edited = original.clone();
    let edits: &[(std::ops::Range<usize>, &[u8])] = &[
        (0..0, b"prefix:"),
        (40..40 + word.len(), b""),
        (at + 4..at + 8, b""),
        (tail..tail, b"Rare"),
        (bytes.len()..bytes.len(), word),
    ];
    edited.replace_bulk(edits);
    for (r, b) in edits.iter().rev() {
        bytes.splice(r.clone(), b.iter().copied());
    }
    let expected: Vec<_> = re.find_iter(&bytes).map(|m| m.range()).collect();
    assert_eq!(expected.len(), 3);
    let verify = |text: &text_buffer::Buffer| {
        assert_eq!(count_on(text, &re, 3), expected.len());
        let mut from = 0;
        for hit in &expected {
            assert_eq!(find_forward(text, &re, from), Some(hit.clone()));
            assert_eq!(find_backward(text, &re, hit.start + 1), Some(hit.clone()));
            assert_eq!(
                walk_forward(text, &re, hit.start, 1),
                Walk::Found(hit.clone())
            );
            from = hit.end;
        }
        assert_eq!(find_forward(text, &re, from), None);
    };
    verify(&edited);
    let snapshot = edited.clone();
    assert!(edited.compact(usize::MAX));
    verify(&edited);
    edited.erase(0, edited.len());
    assert_eq!(count_on(&edited, &re, 1), 0);
    verify(&snapshot);
    assert_eq!(count_on(&original, &re, 1), 1);
}
