//! The normal-mode polish batch (docs/design/roadmap.md, step 2): the
//! `<Esc>` ladder, the primary caret and its rotation, the yank flash,
//! `<C-a>` / `<C-x>`, an inner object in visual mode, and Alt moving
//! one selection's lines and shape — and step 3's `.` and macros
//! through the shell's keys, with the recording on the status line.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_editor::Mode;
use kui_native::KeyMods;

fn text(app: &Kawoosh) -> String {
    app.ed.buffer_of(app.focused_view().unwrap()).text()
}

fn sels(app: &Kawoosh) -> Vec<(usize, usize)> {
    let v = app.focused_view().unwrap();
    app.ed.views[v]
        .sels
        .iter()
        .map(|s| (s.anchor, s.head))
        .collect()
}

/// What each visual selection covers, its head's character in.
fn texts(app: &Kawoosh) -> Vec<String> {
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    app.ed.views[v]
        .sels
        .iter()
        .map(|s| buf.slice(s.start()..buf.next_char(s.end())))
        .collect()
}

fn primary(app: &Kawoosh) -> usize {
    app.ed.views[app.focused_view().unwrap()].sels.primary
}

fn ctrl() -> KeyMods {
    KeyMods::NONE.with_ctrl()
}

fn alt() -> KeyMods {
    KeyMods::NONE.with_alt()
}

fn shift() -> KeyMods {
    KeyMods::NONE.with_shift()
}

fn esc(d: &mut Drive, app: &mut Kawoosh) {
    d.key(app, "escape", KeyMods::default());
}

fn unit(app: &Kawoosh) -> String {
    if app.ed.expandtab() {
        " ".repeat(app.ed.tabstop())
    } else {
        "\t".into()
    }
}

/// `<Esc>` in normal mode takes the top rung with something to do: a
/// pending operator, the extra cursors, the search highlight, nothing —
/// and the pattern stays for `n`, which paints again.
#[test]
fn escape_in_normal_mode_is_a_ladder() {
    let doc = "foo bar\nfoo baz\nfoo qux";
    let mut app = Kawoosh::new("t", doc);
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "/foo");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(app.ed.search.is_some());
    assert!(app.ed.search_hl, "a search paints");
    esc(&mut d, &mut app);
    assert!(app.ed.search.is_some(), "the pattern stays");
    assert!(!app.ed.search_hl, "the paint goes");
    d.keys(&mut app, "n");
    assert!(app.ed.search_hl, "`n` paints again");
    // The extra cursors go before the highlight.
    d.keys(&mut app, "gg");
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "j", ctrl());
    assert_eq!(sels(&app).len(), 3);
    esc(&mut d, &mut app);
    assert_eq!(sels(&app).len(), 1, "one <Esc> keeps the primary");
    assert!(app.ed.search_hl, "and leaves the paint");
    esc(&mut d, &mut app);
    assert!(!app.ed.search_hl, "the next takes the paint");
    // A pending operator goes before either.
    d.keys(&mut app, "ngg");
    d.key(&mut app, "j", ctrl());
    d.keys(&mut app, "d");
    assert!(app.ed.pending_op.is_some());
    esc(&mut d, &mut app);
    assert!(app.ed.pending_op.is_none());
    assert_eq!(sels(&app).len(), 2, "the cursors are still there");
    assert!(app.ed.search_hl);
    assert_eq!(text(&app), doc);
    // Visual mode's <Esc> is normal mode, as it was.
    d.keys(&mut app, "v");
    esc(&mut d, &mut app);
    assert_eq!(app.focused_mode(), Mode::Normal);
    assert_eq!(sels(&app).len(), 2);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `)` and `(` walk the primary round the selections; `,` keeps the one
/// they land on. Ctrl counts the carets: `<C-j>` `<C-k>` below, above.
#[test]
fn the_primary_rotates_with_parens() {
    let mut app = Kawoosh::new("t", "a\nb\nc\nd");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "j", ctrl());
    assert_eq!(sels(&app), [(0, 0), (2, 2), (4, 4)]);
    assert_eq!(primary(&app), 2, "the newest caret is primary");
    d.key(&mut app, "k", ctrl());
    assert_eq!(
        sels(&app).len(),
        3,
        "a caret above the primary's line merges"
    );
    assert_eq!(primary(&app), 1, "into the one it landed on, now primary");
    d.keys(&mut app, ")");
    assert_eq!(primary(&app), 2);
    d.keys(&mut app, ")");
    assert_eq!(primary(&app), 0, "round the end");
    d.keys(&mut app, "(");
    assert_eq!(primary(&app), 2);
    d.keys(&mut app, "2(");
    assert_eq!(primary(&app), 0, "a count");
    d.frame(&mut app);
    d.keys(&mut app, ",");
    assert_eq!(sels(&app), [(0, 0)], "`,` keeps the rotated primary");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A selection over lines is a caret on each (roadmap step 29): `<C-j>`
/// in visual mode, at the head's column, the last primary; `<C-k>` the
/// same with the first primary; a short line takes its end, as `<C-j>`
/// in normal mode does, so text typed lands after it. Normal mode
/// after, so typing reaches every line.
#[test]
fn a_selection_over_lines_is_a_caret_on_each() {
    let mut app = Kawoosh::new("t", "abcd\nefgh\nij\nklmn");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "3lvjjj");
    d.key(&mut app, "j", ctrl());
    assert_eq!(app.focused_mode(), Mode::Normal);
    assert_eq!(
        sels(&app),
        [(3, 3), (8, 8), (12, 12), (16, 16)],
        "`ij` is short: its end"
    );
    assert_eq!(primary(&app), 3, "the last line's caret");
    d.keys(&mut app, "i>");
    esc(&mut d, &mut app);
    assert_eq!(text(&app), "abc>d\nefg>h\nij>\nklm>n");
    // From the bottom up, `V`: the first is primary.
    esc(&mut d, &mut app);
    d.keys(&mut app, "GVkk");
    d.key(&mut app, "k", ctrl());
    assert_eq!(sels(&app).len(), 3);
    assert_eq!(primary(&app), 0, "the first line's caret");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A selection on one line spans: `<C-j>` `<C-k>` in visual mode copy it
/// over the same columns on the next line long enough, `<C-l>` `<C-h>`
/// over as many characters beside it; the copy primary, visual mode
/// kept, so an operator takes them all.
#[test]
fn a_selection_on_one_line_spans_with_ctrl_hjkl() {
    let mut app = Kawoosh::new("t", "abcdef\nghijkl\nmn\nopqrst");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "lvl");
    d.key(&mut app, "l", ctrl());
    assert_eq!(sels(&app), [(1, 2), (3, 4)]);
    assert_eq!(primary(&app), 1, "the copy");
    d.key(&mut app, "l", ctrl());
    assert_eq!(sels(&app).len(), 2, "no room for a third on the line");
    d.key(&mut app, "h", ctrl());
    assert_eq!(sels(&app), [(1, 2), (3, 4)], "back onto the first");
    assert_eq!(primary(&app), 0);
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "j", ctrl());
    assert_eq!(
        sels(&app),
        [(1, 2), (3, 4), (8, 9), (18, 19)],
        "`mn` is too short: passed over"
    );
    assert_eq!(primary(&app), 3);
    assert_eq!(app.focused_mode(), Mode::Visual);
    d.keys(&mut app, "d");
    assert_eq!(text(&app), "af\ngjkl\nmn\norst");
    // Backwards, the head stays first; `<C-k>` from the bottom.
    esc(&mut d, &mut app);
    d.keys(&mut app, "u");
    esc(&mut d, &mut app);
    d.keys(&mut app, "G3lvh");
    d.key(&mut app, "k", ctrl());
    assert_eq!(sels(&app), [(10, 9), (20, 19)]);
    // `V` copies the line; sideways is nothing.
    esc(&mut d, &mut app);
    esc(&mut d, &mut app);
    d.keys(&mut app, "ggV");
    d.key(&mut app, "l", ctrl());
    assert_eq!(sels(&app).len(), 1);
    d.key(&mut app, "j", ctrl());
    d.keys(&mut app, "d");
    assert_eq!(text(&app), "mn\nopqrst");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A yank lights what it took for a moment: the ranges are the flash
/// while they are the text's, and time or an edit takes it off.
#[test]
fn a_yank_flashes_until_time_or_an_edit() {
    let mut app = Kawoosh::new("t", "one\ntwo");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "yy");
    let f = app.ed.flash.clone().expect("a yank flashes");
    assert_eq!(f.ranges, vec![0..4]);
    d.frame(&mut app);
    assert!(app.ed.flash.is_some(), "still lit on the next frame");
    d.keys(&mut app, "x");
    d.frame(&mut app);
    assert!(app.ed.flash.is_none(), "an edit ends it");
    d.keys(&mut app, "yy");
    assert!(app.ed.flash.is_some());
    std::thread::sleep(kawoosh::app::FLASH + std::time::Duration::from_millis(30));
    d.frame(&mut app);
    assert!(app.ed.flash.is_none(), "time ends it");
    // Every selection's range, not the memory's one origin.
    d.key(&mut app, "j", ctrl());
    d.keys(&mut app, "yy");
    assert_eq!(app.ed.flash.as_ref().unwrap().ranges.len(), 2);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `<C-a>` / `<C-x>` step the number under or after the caret by the
/// count, per selection; a `-` before it is its sign, leading zeros
/// keep their width, and the caret lands on the last digit.
#[test]
fn ctrl_a_and_ctrl_x_step_the_number_on_the_line() {
    let mut app = Kawoosh::new("t", "x = 7\ny = -1\nz = 009\nno digits");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.key(&mut app, "a", ctrl());
    assert_eq!(text(&app), "x = 8\ny = -1\nz = 009\nno digits");
    assert_eq!(sels(&app), [(4, 4)], "the caret on the digit");
    d.keys(&mut app, "5");
    d.key(&mut app, "a", ctrl());
    assert_eq!(text(&app), "x = 13\ny = -1\nz = 009\nno digits");
    assert_eq!(sels(&app), [(5, 5)], "on the last digit");
    d.key(&mut app, "x", ctrl());
    assert_eq!(text(&app), "x = 12\ny = -1\nz = 009\nno digits");
    d.keys(&mut app, "j0");
    d.key(&mut app, "x", ctrl());
    assert_eq!(text(&app), "x = 12\ny = -2\nz = 009\nno digits");
    d.keys(&mut app, "3");
    d.key(&mut app, "a", ctrl());
    assert_eq!(
        text(&app),
        "x = 12\ny = 1\nz = 009\nno digits",
        "the sign goes"
    );
    d.keys(&mut app, "j0");
    d.key(&mut app, "a", ctrl());
    assert_eq!(text(&app), "x = 12\ny = 1\nz = 010\nno digits");
    d.keys(&mut app, "j0");
    d.key(&mut app, "a", ctrl());
    assert_eq!(text(&app), "x = 12\ny = 1\nz = 010\nno digits");
    assert_eq!(app.ed.message, "no number here");
    // A column of numbers under a multicursor is the point.
    let mut app = Kawoosh::new("t", "1\n1\n1");
    d.frame(&mut app);
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "a", ctrl());
    assert_eq!(text(&app), "2\n2\n2");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// An inner object in visual mode ends on its last character: `vi(`
/// then `d` takes exactly the inside, as `di(` always did.
#[test]
fn an_inner_object_in_visual_mode_ends_inside() {
    let mut app = Kawoosh::new("t", "f(abc) 'q'\n[xy]\nhello world");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "ll");
    d.keys(&mut app, "vi(");
    assert_eq!(sels(&app), [(2, 4)], "the head on `c`, not `)`");
    d.keys(&mut app, "d");
    assert_eq!(text(&app), "f() 'q'\n[xy]\nhello world");
    d.keys(&mut app, "fqvi'y");
    assert_eq!(app.ed.memory.head().unwrap().text, "q");
    d.keys(&mut app, "j0yi[");
    assert_eq!(
        app.ed.memory.head().unwrap().text,
        "xy",
        "under an operator as before"
    );
    d.keys(&mut app, "j0viw");
    assert_eq!(sels(&app), [(13, 17)]);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `i<` `a<` (`i>` `a>`) pair angle brackets, nested ones counted, in
/// visual mode and under an operator, as the help says — `%` still
/// skips `<`, vim's `matchpairs`. 2026-10-06: "can we `vi>` or `vi<`?"
#[test]
fn an_angle_bracket_object_pairs_its_brackets() {
    let mut app = Kawoosh::new("t", "Vec<Box<dyn Fn()>> x\nfoo");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "fdvi<");
    assert_eq!(sels(&app), [(8, 15)], "the pair around `d`: `dyn Fn()`");
    esc(&mut d, &mut app);
    d.keys(&mut app, "0fBvi>");
    assert_eq!(
        sels(&app),
        [(4, 16)],
        "`>` names the same pair, nested counted"
    );
    esc(&mut d, &mut app);
    d.keys(&mut app, "0fBya<");
    assert_eq!(app.ed.memory.head().unwrap().text, "<Box<dyn Fn()>>");
    d.keys(&mut app, "0fddi<");
    assert_eq!(text(&app), "Vec<Box<>> x\nfoo", "under an operator");
    d.keys(&mut app, "0f<%");
    assert_eq!(sels(&app), [(3, 3)], "`%` leaves `<` where it is");
    d.keys(&mut app, "j0vi<");
    assert_eq!(
        app.focused_mode(),
        Mode::Visual,
        "none here: nothing to select"
    );
    assert_eq!(sels(&app), [(13, 13)]);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A quote object reaches over lines where its line leaves the string
/// open — a terminal's output wrapped mid-string: from the first line,
/// the last, one between, and on the opening quote; a line whose
/// quotes pair is read as it was.
#[test]
fn a_quote_object_reaches_over_lines() {
    let src = "echo 'one\ntwo\nthree' and 'four'\nplain";
    let inner = "one\ntwo\nthree";
    for keys in ["fnyi'", "jyi'", "jjyi'", "f'yi'"] {
        let mut app = Kawoosh::new("t", src);
        let mut d = Drive::new(800.0, 400.0);
        d.frame(&mut app);
        d.keys(&mut app, keys);
        assert_eq!(app.ed.memory.head().unwrap().text, inner, "{keys}");
    }
    let mut app = Kawoosh::new("t", src);
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.keys(&mut app, "jjfoya'");
    assert_eq!(app.ed.memory.head().unwrap().text, "'four'");
    d.keys(&mut app, "ggjda'");
    assert_eq!(text(&app), "echo  and 'four'\nplain");
    // A line of whole strings, the cursor before them: the next one,
    // not a reach upward.
    let mut app = Kawoosh::new("t", "it's\nsay 'a' or 'b'");
    d.frame(&mut app);
    d.keys(&mut app, "jyi'");
    assert_eq!(app.ed.memory.head().unwrap().text, "a");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `<A-j>` / `<A-k>`: every selection's lines a line down or up, the
/// selection riding along, in every mode; selections on touching lines
/// are one block, blocks never pass each other, and the edge holds.
#[test]
fn alt_j_and_alt_k_move_lines_per_selection() {
    let mut app = Kawoosh::new("t", "a\nb\nc\nd");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\na\nc\nd");
    assert_eq!(sels(&app), [(2, 2)], "the caret rides along");
    d.key(&mut app, "j", alt());
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\nc\nd\na");
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\nc\nd\na", "the edge holds");
    d.key(&mut app, "k", alt());
    assert_eq!(text(&app), "b\nc\na\nd");
    assert_eq!(sels(&app), [(4, 4)]);
    d.keys(&mut app, "u");
    assert_eq!(text(&app), "b\nc\nd\na", "one undo step per move");
    // Two carets on touching lines are one block.
    let mut app = Kawoosh::new("t", "a\nb\nc\nd\ne");
    d.frame(&mut app);
    d.key(&mut app, "j", ctrl());
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "c\na\nb\nd\ne");
    assert_eq!(sels(&app), [(2, 2), (4, 4)]);
    // Two carets a line apart meet and never pass.
    let mut app = Kawoosh::new("t", "a\nb\nc\nd");
    d.frame(&mut app);
    d.keys(&mut app, "2");
    d.key(&mut app, "j", ctrl());
    assert_eq!(sels(&app), [(0, 0), (4, 4)]);
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\na\nd\nc");
    d.key(&mut app, "j", alt());
    assert_eq!(
        text(&app),
        "b\nd\na\nc",
        "`c` holds the edge, `a` closes up"
    );
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\nd\na\nc", "one block now, on the edge");
    // A `V` block moves as one and stays selected.
    let mut app = Kawoosh::new("t", "a\nb\nc\nd");
    d.frame(&mut app);
    d.key(&mut app, "V", shift());
    d.keys(&mut app, "j");
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "c\na\nb\nd");
    assert_eq!(app.focused_mode(), Mode::Visual);
    assert_eq!(sels(&app), [(2, 4)]);
    d.keys(&mut app, "d");
    assert_eq!(text(&app), "c\nd");
    // From insert mode too.
    let mut app = Kawoosh::new("t", "a\nb");
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), "b\na");
    assert_eq!(app.focused_mode(), Mode::Insert);
    assert_eq!(sels(&app), [(2, 2)]);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `<A-h>` / `<A-l>` nudge by the selection's kind: lines dedent and
/// indent with the selection kept, a `v` selection is dragged a column.
#[test]
fn alt_h_and_alt_l_nudge_by_the_selections_kind() {
    let mut app = Kawoosh::new("t", "ab\ncd");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    let u = unit(&app);
    d.keys(&mut app, "l");
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), format!("{u}ab\ncd"));
    assert_eq!(sels(&app), [(1 + u.len(), 1 + u.len())], "still on `b`");
    assert_eq!(app.focused_mode(), Mode::Normal);
    d.key(&mut app, "h", alt());
    assert_eq!(text(&app), "ab\ncd");
    assert_eq!(sels(&app), [(1, 1)]);
    d.key(&mut app, "h", alt());
    assert_eq!(text(&app), "ab\ncd", "nothing to dedent");
    // `V<A-l><A-l><A-j>` is one gesture: the selection is kept
    // throughout, linewise.
    d.keys(&mut app, "0");
    d.key(&mut app, "V", shift());
    d.key(&mut app, "l", alt());
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), format!("{u}{u}ab\ncd"));
    assert_eq!(app.focused_mode(), Mode::Visual);
    assert!(app.ed.views[app.focused_view().unwrap()].visual_linewise);
    d.key(&mut app, "j", alt());
    assert_eq!(text(&app), format!("cd\n{u}{u}ab"));
    assert_eq!(app.focused_mode(), Mode::Visual);
    esc(&mut d, &mut app);
    // Characters: dragged a column within the line.
    let mut app = Kawoosh::new("t", "abcd\nx");
    d.frame(&mut app);
    d.keys(&mut app, "vl");
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), "cabd\nx");
    assert_eq!(sels(&app), [(1, 2)]);
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), "cdab\nx");
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), "cdab\nx", "the line's end holds");
    d.key(&mut app, "h", alt());
    assert_eq!(text(&app), "cabd\nx");
    assert_eq!(sels(&app), [(1, 2)]);
    // Insert mode is lines.
    let mut app = Kawoosh::new("t", "x");
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.key(&mut app, "l", alt());
    assert_eq!(text(&app), format!("{u}x"));
    assert_eq!(app.focused_mode(), Mode::Insert);
    assert_eq!(sels(&app), [(u.len(), u.len())]);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `.` and a macro through the shell's own key path: the steps are
/// the commands the keys ran, and the status line says what `q` is
/// recording into while it does.
#[test]
fn dot_and_macros_run_through_the_shell() {
    let mut app = Kawoosh::new("t", "a\nb\nc\n");
    let mut d = Drive::new(600.0, 200.0);
    d.frame(&mut app);
    let strip = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.text.clone())
            .filter(|t| t.starts_with("REC") || t == "NOR" || t == "INS")
            .collect()
    };
    d.keys(&mut app, "qa");
    d.frame(&mut app);
    assert_eq!(app.ed.recording(), Some('a'));
    assert!(
        strip(&d).iter().any(|t| t == "REC @a"),
        "the status line: {:?}",
        strip(&d)
    );
    d.keys(&mut app, "A;");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jq");
    d.frame(&mut app);
    assert_eq!(app.ed.recording(), None);
    assert!(!strip(&d).iter().any(|t| t.starts_with("REC")));
    assert_eq!(text(&app), "a;\nb\nc\n");
    d.keys(&mut app, "@a");
    assert_eq!(text(&app), "a;\nb;\nc\n");
    d.keys(&mut app, ".");
    assert_eq!(text(&app), "a;\nb;\nc;\n", "`.` is the macro's last change");
    d.keys(&mut app, "ggx.");
    assert_eq!(text(&app), "\nb;\nc;\n");
    d.keys(&mut app, ".");
    assert_eq!(
        text(&app),
        "b;\nc;\n",
        "the emptied line's newline is under the caret, and `x` takes it"
    );
    assert!(d.warnings().is_empty());
}

/// `ga` (align, roadmap step 21): `gaip=` lines a paragraph up on its
/// first `=` — the text before it trimmed and padded, one space kept
/// where any line had one — as one undo step; aligning again changes
/// nothing; a selection takes `ga` too, and a line without the
/// character stays.
#[test]
fn ga_aligns_lines_on_a_character() {
    let mut app = Kawoosh::new("t", "a = 1\nbbb = 2\ncc=3\nno sign\n\nx: 1\nlonger: 2\n");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, "gaip=");
    assert_eq!(
        text(&app),
        "a   = 1\nbbb = 2\ncc  =3\nno sign\n\nx: 1\nlonger: 2\n"
    );
    assert_eq!(app.ed.message, "aligned on =");
    d.keys(&mut app, "gaip=");
    assert_eq!(app.ed.message, "aligned on =");
    assert_eq!(
        text(&app),
        "a   = 1\nbbb = 2\ncc  =3\nno sign\n\nx: 1\nlonger: 2\n",
        "again: the same"
    );
    d.keys(&mut app, "u");
    assert_eq!(
        text(&app),
        "a = 1\nbbb = 2\ncc=3\nno sign\n\nx: 1\nlonger: 2\n",
        "one undo step"
    );
    // A selection, on `:` with no space before it anywhere.
    d.keys(&mut app, "GkVk");
    d.keys(&mut app, "ga:");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    assert!(
        text(&app).ends_with("x     : 1\nlonger: 2\n"),
        "{}",
        text(&app)
    );
}

/// `ga` on a pattern: `<CR>` where the character would be asks for
/// one (`align on `), and the lines line up on its first match, as on a
/// character; `.` asks again with the same line; `:align PAT` lines up
/// the selection's lines; `<Esc>` at the prompt leaves them be.
#[test]
fn ga_aligns_lines_on_a_pattern() {
    let src = "res1 = call1() or_else\nres2 = different_call_2() or_else\n";
    let mut app = Kawoosh::new("t.odin", src);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.press(&mut app, "gaip<CR>");
    assert_eq!(app.ed.prompt_kind(), Some(kawoosh_editor::Prompt::Align));
    d.press(&mut app, "or_else<CR>");
    assert_eq!(
        text(&app),
        "res1 = call1()            or_else\nres2 = different_call_2() or_else\n"
    );
    assert_eq!(app.ed.message, "aligned on or_else");
    d.keys(&mut app, "u");
    assert_eq!(text(&app), src, "one undo step");
    d.keys(&mut app, "gg.");
    assert_eq!(
        text(&app),
        "res1 = call1()            or_else\nres2 = different_call_2() or_else\n",
        "`.` asks with the same pattern"
    );
    d.keys(&mut app, "u");
    assert_eq!(text(&app), src, "`u` after `.` is undo, not a character");
    d.keys(&mut app, "gg");
    // A regex, on a selection, from the command line.
    d.press(&mut app, "Vj:align \\bor_\\w+<CR>");
    assert_eq!(
        text(&app),
        "res1 = call1()            or_else\nres2 = different_call_2() or_else\n"
    );
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    d.keys(&mut app, "ugg");
    // `<Esc>` at the prompt, and nothing is aligned or left waiting.
    d.press(&mut app, "gaip<CR>or_else<Esc><Esc>");
    assert_eq!(app.ed.prompt_kind(), None);
    assert_eq!(text(&app), src);
    assert!(d.warnings().is_empty());
}

/// `ga` lines up inside what is covered, not the whole line (asked
/// 2026-10-06: a selection on each line of a settings table and `ga=`
/// "still aligned only first `=` outside of a selection"): a caret on
/// each line, `vi{` on each, and `ga=` moves the first `=` inside each
/// brace pair, the one before the brace left alone; `*` before the
/// character lines up every `=`, each a column in turn, a count the
/// Nth; the same through the prompt and `:align`; `.` repeats the `*`.
#[test]
fn ga_lines_up_inside_the_selections_every_or_nth() {
    let src = "\
font = { family = \"Berkeley Mono Variable\", size = 15 },
theme = { dark = \"ayu-dark\", appearance = \"system\" },
layout = { dock = \"scroll\" },
markdown = { reveal = \"span\" },
";
    let mut app = Kawoosh::new("t.lua", src);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // Whole lines: the first `=` of each, as before.
    d.keys(&mut app, "VGga=");
    let first = "\
font     = { family = \"Berkeley Mono Variable\", size = 15 },
theme    = { dark = \"ayu-dark\", appearance = \"system\" },
layout   = { dock = \"scroll\" },
markdown = { reveal = \"span\" },
";
    assert_eq!(text(&app), first);
    d.keys(&mut app, "u");
    assert_eq!(text(&app), src);
    // A selection inside each pair: the `=` inside it, the line's
    // first one outside it untouched.
    d.keys(&mut app, "gg");
    d.press(&mut app, "<C-j><C-j><C-j>");
    assert_eq!(sels(&app).len(), 4, "a caret a line");
    d.keys(&mut app, "f{vi{");
    d.keys(&mut app, "ga=");
    let inside = "\
font = { family     = \"Berkeley Mono Variable\", size = 15 },
theme = { dark      = \"ayu-dark\", appearance = \"system\" },
layout = { dock     = \"scroll\" },
markdown = { reveal = \"span\" },
";
    assert_eq!(text(&app), inside);
    assert_eq!(app.ed.message, "aligned on =");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    d.keys(&mut app, "u");
    assert_eq!(text(&app), src, "one undo step");
    // `*`: every `=`, column by column; the text after a delimiter is
    // the next column's "before", padded before the next `=`.
    d.keys(&mut app, "ggVGga*=");
    let every = "\
font     = { family = \"Berkeley Mono Variable\", size = 15 },
theme    = { dark   = \"ayu-dark\", appearance         = \"system\" },
layout   = { dock   = \"scroll\" },
markdown = { reveal = \"span\" },
";
    assert_eq!(text(&app), every);
    assert_eq!(app.ed.message, "aligned on every =");
    d.keys(&mut app, "ggVGga*=");
    assert_eq!(text(&app), every, "again: the same");
    d.keys(&mut app, "uu");
    assert_eq!(text(&app), src);
    // A count: the Nth alone — the second `=` of each line.
    d.keys(&mut app, "ggVGga2=");
    assert_eq!(text(&app), inside);
    assert_eq!(app.ed.message, "aligned on the 2nd =");
    d.keys(&mut app, "u");
    // `.` repeats the `*` with its character.
    d.keys(&mut app, "gggaip*=");
    assert_eq!(text(&app), every);
    d.keys(&mut app, "u");
    d.keys(&mut app, "gg.");
    assert_eq!(text(&app), every, "`.` keeps the `*`");
    d.keys(&mut app, "u");
    // Through the prompt: `*` before `<CR>` goes with the pattern, and
    // the command line takes it in front of the pattern.
    d.press(&mut app, "ggVGga*<CR>=<CR>");
    assert_eq!(text(&app), every);
    d.keys(&mut app, "u");
    d.press(&mut app, "ggVG:align * =<CR>");
    assert_eq!(text(&app), every);
    d.keys(&mut app, "u");
    d.press(&mut app, "ggVG:align 2 =<CR>");
    assert_eq!(text(&app), inside);
    d.keys(&mut app, "u");
    // A lone number is a pattern: the `1` of `15`.
    d.press(&mut app, "ggVG:align 1<CR>");
    assert_eq!(app.ed.message, "aligned on 1");
    assert!(text(&app).starts_with("font = { family = \"Berkeley Mono Variable\", size = 15 },\n"));
    assert!(d.warnings().is_empty());
}

/// `<C-S-u>` in insert mode deletes the caret's whole line — `dd`
/// without leaving insert mode, the line in the register (roadmap step
/// 21; `<C-u>` still kills to the line's start).
#[test]
fn ctrl_shift_u_deletes_the_line_in_insert_mode() {
    let mut app = Kawoosh::new("t", "one\ntwo\nthree\n");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, "jA");
    d.key(&mut app, "u", KeyMods::NONE.with_shift().with_ctrl());
    assert_eq!(text(&app), "one\nthree\n");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Insert);
    assert_eq!(app.ed.memory.head().map(|m| m.text.as_str()), Some("two\n"));
    d.commit(&mut app, "x");
    assert_eq!(text(&app), "one\nxthree\n");
}

/// `ga` from visual line mode waits for its character with the lines
/// still selected as lines — it had dropped to normal mode, and the
/// selection showed charwise meanwhile.
#[test]
fn ga_keeps_the_visual_lines_until_its_character() {
    let mut app = Kawoosh::new("t", "a = 1\nbbb = 2\n");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, "Vjga");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.mode(v), Mode::Visual);
    assert!(app.ed.views[v].visual_linewise, "still lines");
    d.keys(&mut app, "=");
    assert_eq!(app.ed.mode(v), Mode::Normal);
    assert_eq!(text(&app), "a   = 1\nbbb = 2\n");
}

/// The yank-pop (roadmap step 25): `[p` replaces the last put with the
/// text before it in the memory, `]p` with the one after, a count
/// stepping further; the text chosen is the register from then on, one
/// `u` takes the put back whole, and an edit since ends the walk.
#[test]
fn bracket_p_walks_the_last_put_through_the_memory() {
    let mut app = Kawoosh::new("t", "a\nb\nc\nd");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // Three lines taken, `c` the newest.
    d.keys(&mut app, "yyjyyjyy");
    d.keys(&mut app, "Gp");
    assert_eq!(text(&app), "a\nb\nc\nd\nc");
    d.keys(&mut app, "[p");
    assert_eq!(text(&app), "a\nb\nc\nd\nb");
    assert!(
        app.ed.message.starts_with("put 2 of 3: b"),
        "{}",
        app.ed.message
    );
    d.keys(&mut app, "[p");
    assert_eq!(text(&app), "a\nb\nc\nd\na", "{}", app.ed.message);
    d.keys(&mut app, "[p");
    assert_eq!(app.ed.message, "no older text");
    assert_eq!(text(&app), "a\nb\nc\nd\na");
    d.keys(&mut app, "2]p");
    assert_eq!(text(&app), "a\nb\nc\nd\nc", "two newer: back to the first");
    d.keys(&mut app, "[p");
    assert_eq!(text(&app), "a\nb\nc\nd\nb");
    assert_eq!(app.ed.memory.head().unwrap().text, "b\n", "the register");
    // One `u`: the put is gone, whichever text it ended on.
    d.keys(&mut app, "u");
    assert_eq!(text(&app), "a\nb\nc\nd");
    // `p` puts what was chosen; a charwise one walks too, before the
    // caret with `P`.
    d.keys(&mut app, "ggP");
    assert_eq!(text(&app), "b\na\nb\nc\nd");
    d.keys(&mut app, "Gyiwgg0P");
    assert_eq!(text(&app), "db\na\nb\nc\nd");
    d.keys(&mut app, "[p");
    assert_eq!(text(&app), "b\nb\na\nb\nc\nd", "the linewise one before it");
    // An edit since: the walk is over.
    d.keys(&mut app, "x");
    d.keys(&mut app, "[p");
    assert_eq!(app.ed.message, "the last change was not a put");
}

/// A `g` or `z` after `v` or an operator is a sequence, with the bundled
/// plugins loaded: the launcher binds bare letters in normal mode, gated
/// on its empty query, and a sequence that fell through to normal mode
/// found that one-key binding and asked the mode it started in for the
/// longer ones — none there — so the `g` was dropped: `vgg`, `vgl`,
/// `dgg`, `vgsa)` did one thing short, or typed.
#[test]
fn g_sequences_hold_in_visual_and_operator_pending_mode() {
    let mut app = Kawoosh::new("t", "one\ntwo\nthree");
    let mut d = Drive::new(900.0, 500.0);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    d.keys(&mut app, "jjvggd");
    assert_eq!(text(&app), "hree", "vgg");
    d.keys(&mut app, "u");
    d.keys(&mut app, "Gdgg");
    assert_eq!(text(&app), "", "dgg");
    d.keys(&mut app, "u");
    d.keys(&mut app, "ggvgld");
    assert_eq!(text(&app), "\ntwo\nthree", "vgl");
    d.keys(&mut app, "u");
    d.keys(&mut app, "ggviwgsa)");
    assert_eq!(text(&app), "(one)\ntwo\nthree", "vgsa");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

fn with_plugins(text: &str) -> (Drive, Kawoosh) {
    let mut app = Kawoosh::new("t", text);
    let mut d = Drive::new(900.0, 500.0);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    (d, app)
}

fn head(app: &Kawoosh) -> usize {
    app.ed.views[app.focused_view().unwrap()]
        .sels
        .primary()
        .head
}

fn register(app: &Kawoosh) -> String {
    app.ed.memory.head().unwrap().text.clone()
}

/// `p` on a selection replaces it with the register, and what it
/// replaced is the register's next, so a second `p` swaps back; `P`
/// keeps the register for one text put over many. Lines over
/// characters go on lines of their own, characters over lines are one.
#[test]
fn p_on_a_selection_replaces_it() {
    let (mut d, mut app) = with_plugins("one two three");
    d.keys(&mut app, "yiwwviwp");
    assert_eq!(text(&app), "one one three");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    assert_eq!(register(&app), "two", "what it replaced");
    d.keys(&mut app, "wviwP");
    assert_eq!(text(&app), "one one two");
    assert_eq!(register(&app), "two", "`P` keeps the register");
    d.keys(&mut app, "0viwP");
    assert_eq!(text(&app), "two one two");
    // Lines over lines, the last line too.
    let (mut d, mut app) = with_plugins("a\nb\nc");
    d.keys(&mut app, "yyjVp");
    assert_eq!(text(&app), "a\na\nc");
    assert_eq!(register(&app), "b\n");
    d.keys(&mut app, "GVp");
    assert_eq!(text(&app), "a\na\nb");
    // Characters over lines, lines over characters.
    let (mut d, mut app) = with_plugins("x y\nline");
    d.keys(&mut app, "yiwjVp");
    assert_eq!(text(&app), "x y\nx");
    let (mut d, mut app) = with_plugins("ab cd");
    d.keys(&mut app, "yywviwp");
    assert_eq!(text(&app), "ab \nab cd\n");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The case: `gu` `gU` `g~` as operators, doubled for the line, `~` a
/// character at a time, and `u` `U` `~` on a selection — where `u` had
/// been undo.
#[test]
fn case_operators_and_the_selections_case() {
    let (mut d, mut app) = with_plugins("Hello World");
    d.keys(&mut app, "gUiw");
    assert_eq!(text(&app), "HELLO World");
    d.keys(&mut app, "guu");
    assert_eq!(text(&app), "hello world");
    d.keys(&mut app, "g~~");
    assert_eq!(text(&app), "HELLO WORLD");
    d.keys(&mut app, "0~~");
    assert_eq!(text(&app), "heLLO WORLD");
    assert_eq!(head(&app), 2, "past what it turned");
    d.keys(&mut app, "0veU");
    assert_eq!(text(&app), "HELLO WORLD");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
    d.keys(&mut app, "wv$u");
    assert_eq!(text(&app), "HELLO world", "`u` on a selection is not undo");
    d.keys(&mut app, "0v~");
    assert_eq!(text(&app), "hELLO world");
    // Another operator's `u` is nothing.
    d.keys(&mut app, "du");
    assert_eq!(text(&app), "hELLO world");
    d.keys(&mut app, "u");
    assert_eq!(text(&app), "HELLO world", "and `u` is undo again");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// WORDs — `W` `B` `E` `gE`, `iW` `aW` — `ge`, and an object that is
/// not there leaving the operator off rather than yanking nothing.
#[test]
fn words_that_only_whitespace_ends() {
    let (mut d, mut app) = with_plugins("a.b(c) next.one end");
    d.keys(&mut app, "W");
    assert_eq!(head(&app), 7);
    d.keys(&mut app, "W");
    assert_eq!(head(&app), 16);
    d.keys(&mut app, "B");
    assert_eq!(head(&app), 7);
    d.keys(&mut app, "E");
    assert_eq!(head(&app), 14);
    d.keys(&mut app, "gE");
    assert_eq!(head(&app), 5);
    d.keys(&mut app, "ge");
    assert_eq!(head(&app), 4);
    d.keys(&mut app, "0diW");
    assert_eq!(text(&app), " next.one end");
    d.keys(&mut app, "u0daW");
    assert_eq!(text(&app), "next.one end");
    let (mut d, mut app) = with_plugins("one\n\nthree");
    d.keys(&mut app, "yiwjyiW");
    assert_eq!(register(&app), "one", "no WORD, nothing yanked");
    assert!(
        app.ed.message.contains("no text object"),
        "{}",
        app.ed.message
    );
    d.keys(&mut app, "diW");
    assert_eq!(text(&app), "one\n\nthree");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `i"` by vim's rule: off a quote, the nearest quote before the cursor
/// opens, so a stray `"` earlier on the line — a minified regex's — does
/// not turn the string inside out; an escaped quote is text; before any
/// quote, the next string on the line; on a quote, pairs from the start.
#[test]
fn quotes_nearest_the_cursor() {
    let (mut d, mut app) = with_plugins(r#"r=/"([^"]+)"|x/,s2:"first order",n3:1"#);
    d.keys(&mut app, "fdhdi\"");
    assert_eq!(text(&app), r#"r=/"([^"]+)"|x/,s2:"",n3:1"#);
    let (mut d, mut app) = with_plugins(r#"a("x\"y" z)"#);
    d.keys(&mut app, "fydi\"");
    assert_eq!(text(&app), r#"a("" z)"#);
    let (mut d, mut app) = with_plugins(r#"foo("bar") "baz""#);
    d.keys(&mut app, "0da\"");
    assert_eq!(text(&app), "foo() \"baz\"");
    d.keys(&mut app, "$di\"");
    assert_eq!(text(&app), "foo() \"\"");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `}` `{` by paragraphs, as a motion for an operator too; `H` `M` `L`
/// the pane's lines.
#[test]
fn paragraphs_and_the_panes_lines() {
    let (mut d, mut app) = with_plugins("a\nb\n\nc\nd\n\ne");
    d.keys(&mut app, "}");
    assert_eq!(head(&app), 4);
    d.keys(&mut app, "}");
    assert_eq!(head(&app), 9);
    d.keys(&mut app, "}");
    assert_eq!(head(&app), 11, "the end");
    d.keys(&mut app, "{");
    assert_eq!(head(&app), 9);
    d.keys(&mut app, "2{");
    assert_eq!(head(&app), 0);
    d.keys(&mut app, "d}");
    assert_eq!(text(&app), "\nc\nd\n\ne");
    let lines: Vec<String> = (0..200).map(|i| format!("line {i}")).collect();
    let (mut d, mut app) = with_plugins(&lines.join("\n"));
    d.keys(&mut app, "100G");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let (top, rows) = (app.ed.views[v].top, app.ed.views[v].rows);
    assert!(rows > 8, "{rows}");
    let line = |app: &Kawoosh| app.ed.buffer_of(v).line_of(head(app));
    // Inside `scrolloff`'s three lines, so the pane holds still.
    d.keys(&mut app, "H");
    assert_eq!(line(&app), top + 3);
    d.keys(&mut app, "L");
    assert_eq!(line(&app), top + rows - 1 - 3);
    d.keys(&mut app, "M");
    assert_eq!(line(&app), top + (rows - 1) / 2);
    d.keys(&mut app, "3H");
    assert_eq!(line(&app), top + 3 + 2);
    assert_eq!(app.ed.views[v].top, top, "the pane never moved");
    // At the buffer's top the margin is no reason to stop short.
    d.keys(&mut app, "ggH");
    assert_eq!(line(&app), 0);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `[<Space>` `]<Space>` put empty lines around the caret's line, the
/// caret staying on its text; `Vx` and `Vs` take the lines.
#[test]
fn blank_lines_around_and_whole_lines_in_line_visual() {
    let (mut d, mut app) = with_plugins("a\nb");
    d.keys(&mut app, "j");
    d.press(&mut app, "[<Space>");
    assert_eq!(text(&app), "a\n\nb");
    assert_eq!(head(&app), 3, "still on `b`");
    d.keys(&mut app, "2");
    d.press(&mut app, "]<Space>");
    assert_eq!(text(&app), "a\n\nb\n\n");
    assert_eq!(head(&app), 3);
    d.keys(&mut app, "G");
    d.press(&mut app, "]<Space>");
    assert_eq!(text(&app), "a\n\nb\n\n\n");
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .line_of(head(&app)),
        4
    );
    let (mut d, mut app) = with_plugins("one\ntwo\nthree");
    d.keys(&mut app, "jVx");
    assert_eq!(text(&app), "one\nthree");
    d.keys(&mut app, "uggjVsX");
    d.press(&mut app, "<Esc>");
    assert_eq!(text(&app), "one\nX\nthree");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// helix's selections by a pattern (docs/design/selections.md), on the
/// `<leader>v` group from visual mode: `vs` the matches inside, previewed
/// as the pattern is typed and put back by `<Esc>`; `vS` split; `vl`
/// lines; `vk` keep, `!` to drop; `v,` the primary gone.
#[test]
fn selections_within_split_keep_lines_drop() {
    let doc = "let a = foo(1);\nlet b = bar(foo, 2);\nfoo\n\nend foo\n";
    let mut app = Kawoosh::new("t", doc);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // Within the first two lines, live.
    d.press(&mut app, "Vj<leader>vs");
    d.keys(&mut app, "foo");
    assert_eq!(texts(&app), ["foo", "foo"], "previewed as it is typed");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app), ["foo", "foo"]);
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Visual);
    // An abandoned prompt puts the selections back.
    esc(&mut d, &mut app);
    d.press(&mut app, "ggVj<leader>vs");
    d.keys(&mut app, "let");
    assert_eq!(texts(&app), ["let", "let"]);
    esc(&mut d, &mut app);
    esc(&mut d, &mut app);
    assert_eq!(sels(&app).len(), 1, "back to the one line selection");
    assert!(app.ed.views[app.focused_view().unwrap()].visual_linewise);
    // Split the second line on `, `.
    esc(&mut d, &mut app);
    d.press(&mut app, "ggjV<leader>vS");
    d.keys(&mut app, ", ");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app), ["let b = bar(foo", "2);"]);
    // Every line with text its own selection, then keep and drop.
    esc(&mut d, &mut app);
    d.press(&mut app, "ggVG<leader>vl");
    assert_eq!(texts(&app).len(), 4, "the empty line is none");
    d.press(&mut app, "<leader>vk");
    d.keys(&mut app, "!^let");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app), ["foo", "end foo"]);
    d.press(&mut app, "<A-,>");
    assert_eq!(texts(&app).len(), 1, "the primary gone");
    // A pattern that makes nothing says so and changes nothing.
    d.press(&mut app, "<leader>vs");
    d.keys(&mut app, "zzz");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app).len(), 1);
    assert_eq!(app.ed.message, "no match in the selections");
    assert_eq!(text(&app), doc, "nothing edited");
}

/// `select every` (`<leader>ve`) keeps the primary and every Nth from
/// it: a paste of title and value lines loses its titles and joins its
/// values in a few keys; `)` first keeps the values instead, a count or
/// the argument is N.
#[test]
fn select_every_keeps_every_nth_from_the_primary() {
    let doc = "t1\nv1\nt2\nv2\nt3\nv3";
    let mut app = Kawoosh::new("t", doc);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.press(&mut app, "ggVG<leader>vl<leader>ve");
    assert_eq!(texts(&app), ["t1", "t2", "t3"]);
    assert_eq!(primary(&app), 0);
    d.keys(&mut app, "Vd");
    assert_eq!(text(&app), "v1\nv2\nv3");
    d.keys(&mut app, "ggVGJ");
    assert_eq!(text(&app), "v1 v2 v3");
    // The values: `)` moves the primary onto the first.
    esc(&mut d, &mut app);
    d.keys(&mut app, "uu");
    assert_eq!(text(&app), doc);
    d.press(&mut app, "ggVG<leader>vl)<leader>ve");
    assert_eq!(texts(&app), ["v1", "v2", "v3"]);
    assert_eq!(primary(&app), 0);
    // A count is N; so is the argument.
    esc(&mut d, &mut app);
    esc(&mut d, &mut app);
    d.press(&mut app, "ggVG<leader>vl3<leader>ve");
    assert_eq!(texts(&app), ["t1", "v2"]);
    esc(&mut d, &mut app);
    esc(&mut d, &mut app);
    d.press(&mut app, "ggVG<leader>vl");
    d.keys(&mut app, ":select every 4");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app), ["t1", "t3"]);
    d.keys(&mut app, ":select every x");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(texts(&app), ["t1", "t3"], "no count, no change");
    assert_eq!(app.ed.message, "select every: x is not a count");
    assert_eq!(text(&app), doc, "nothing edited");
}

/// vim's `cw`: from inside a word it changes to the word's end, the
/// space after it kept (`ce`), where `dw` takes the space; `cW` the same
/// over a WORD; a count counts words; on the last char, that char.
#[test]
fn cw_changes_to_the_words_end() {
    for (keys, want) in [
        ("cwX", "X two three"),
        ("wcwX", "one X three"),
        ("cWX", "X two three"),
        ("2cwX", "X three"),
        ("llcwX", "onX two three"),
        ("dw", "two three"),
    ] {
        let mut app = Kawoosh::new("t", "one two three");
        let mut d = Drive::new(900.0, 500.0);
        d.frame(&mut app);
        d.keys(&mut app, keys);
        esc(&mut d, &mut app);
        assert_eq!(text(&app), want, "{keys}");
    }
}

/// `"_` before a command of the shell's — `<C-o>`, which is no change —
/// is let go with it: the next change is not `.`'s with a register it
/// never named.
#[test]
fn a_black_hole_before_a_shell_command_is_no_part_of_the_next_change() {
    let (mut d, mut app) = with_plugins("abc");
    d.keys(&mut app, "\"_");
    d.key(&mut app, "o", ctrl());
    d.keys(&mut app, "x");
    assert_eq!(text(&app), "bc");
    assert_eq!(register(&app), "a");
    d.keys(&mut app, ".");
    assert_eq!(text(&app), "c");
    assert_eq!(register(&app), "b", "`.` is `x`, into the register");
}

/// A pane that shows another buffer is in normal mode there: a typing
/// session, a visual selection and a waiting operator are the buffer's
/// they began in. The insert left behind is one undo step on its own
/// buffer, its caret stepped back as `<Esc>` leaves it.
#[test]
fn another_buffer_is_shown_in_normal_mode() {
    let mut app = Kawoosh::new("t", "hello");
    let mut d = Drive::new(800.0, 400.0);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let first = app.ed.views[v].buffer;
    let other = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::new("u", "other text"));

    // From insert.
    d.keys(&mut app, "A world");
    assert_eq!(app.ed.mode(v), Mode::Insert);
    app.show_buffer(v, other);
    assert_eq!(app.ed.mode(v), Mode::Normal, "insert stays behind");
    d.keys(&mut app, "x");
    assert_eq!(text(&app), "ther text", "keys are normal mode's");
    app.show_buffer(v, first);
    assert_eq!(text(&app), "hello world");
    assert_eq!(sels(&app), [(10, 10)], "the caret stepped back, as <Esc>");
    d.keys(&mut app, "u");
    assert_eq!(text(&app), "hello", "the typing is one undo step");

    // From visual.
    d.keys(&mut app, "vl");
    assert_eq!(app.ed.mode(v), Mode::Visual);
    app.show_buffer(v, other);
    assert_eq!(app.ed.mode(v), Mode::Normal, "visual stays behind");

    // A waiting operator.
    d.keys(&mut app, "d");
    app.show_buffer(v, first);
    d.keys(&mut app, "l");
    assert_eq!(text(&app), "hello", "`d` was the other buffer's");
}

fn sequence_click(d: &mut Drive, app: &mut Kawoosh, label: &str) {
    let r = d.rect_labelled(label).unwrap_or_else(|| {
        panic!(
            "missing {label}: {} {:?}",
            app.ed.message,
            d.texts_under("statusline")
        )
    });
    d.click(app, r.x + r.w / 2., r.y + r.h / 2.);
    d.frame(app);
}

fn catalog(width: f32) -> (Drive, Kawoosh) {
    let mut app = Kawoosh::new(
        "catalog.csv",
        "notebook\n12.50\n18\npen\n3.20\n24\nruler\n6.00\n12\npencil\n1.80\n36",
    );
    let mut d = Drive::new(width, 500.);
    d.frame(&mut app);
    d.press(&mut app, "ggVG<leader>vl");
    d.frame(&mut app);
    assert_eq!(sels(&app).len(), 12);
    (d, app)
}

#[test]
fn sequencer_previews_prices_keeps_and_restores_all_twelve() {
    let (mut d, mut app) = catalog(980.);
    d.press(&mut app, ":set keys.hints<CR>");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let original = app.ed.views[v].sels.clone();
    sequence_click(&mut d, &mut app, "select sequence");
    sequence_click(&mut d, &mut app, "3rd");
    sequence_click(&mut d, &mut app, "next primary");
    assert_eq!(app.ed.views[v].sels, original);
    assert!(
        d.texts_under("selection sequencer")
            .iter()
            .any(|s| s == "Next time")
    );
    sequence_click(&mut d, &mut app, "keep selections");
    assert_eq!(texts(&app), ["12.50", "3.20", "6.00", "1.80"]);
    assert_eq!(primary(&app), 0);
    assert_eq!(app.ed.mode(v), Mode::Visual);
    assert!(
        d.texts_under("select sequence")
            .contains(&"Restore original selections".into())
    );
    sequence_click(&mut d, &mut app, "select sequence");
    assert_eq!(app.ed.views[v].sels, original);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn sequencer_escapes_without_edit_and_enter_matches_the_keyboard() {
    let (mut d, mut app) = catalog(980.);
    let v = app.focused_view().unwrap();
    let original = app.ed.views[v].sels.clone();
    sequence_click(&mut d, &mut app, "select sequence");
    let before = text(&app);
    app.menu_edit("cut");
    d.press(&mut app, "3)d<C-a><Esc>");
    assert_eq!(text(&app), before);
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels, original);
    assert_eq!(app.ed.mode(v), Mode::Visual);
    assert!(d.rect("selection sequencer").is_none());
    for step in 2..=4 {
        for index in 0..12 {
            app.ed.views[v].sels = original.clone();
            app.ed.views[v].sels.primary = 5;
            app.shell_command("select sequence", &[], None);
            d.frame(&mut app);
            let shift = (index + 12 - 5) % 12;
            d.press(&mut app, &"<Right>".repeat(shift));
            d.press(&mut app, &format!("{step}<CR>"));
            let kept = app.ed.views[v].sels.clone();
            app.ed.views[v].sels = original.clone();
            app.ed.views[v].sels.primary = 5;
            let shift = (index + 12 - 5) % 12;
            let rotate = match shift {
                0 => String::new(),
                1..=6 => format!("{shift})"),
                _ => format!("{}(", 12 - shift),
            };
            d.press(&mut app, &format!("{rotate}{step}<leader>ve"));
            assert_eq!(app.ed.views[v].sels, kept, "{index} {step}");
        }
    }
}

#[test]
fn sequencer_tracks_live_maps_and_discards_stale_previews() {
    let (mut d, mut app) = catalog(810.);
    d.press(&mut app, ":set keys.hints<CR>");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    app.ed.keymap.bind(Mode::Visual, "<leader>ve", "help");
    sequence_click(&mut d, &mut app, "select sequence");
    assert!(
        !d.texts_under("selection sequencer")
            .iter()
            .any(|s| s == "Next time")
    );
    app.ed.views[v].sels.rotate(1);
    d.frame(&mut app);
    assert!(d.rect("selection sequencer").is_none());
    sequence_click(&mut d, &mut app, "select sequence");
    d.press(&mut app, "4<CR>cX<Esc>");
    d.frame(&mut app);
    assert!(
        !d.texts_under("statusline")
            .iter()
            .any(|s| s.contains("Restore"))
    );
    assert_eq!(text(&app).matches('X').count(), 3);
}

#[test]
fn sequencer_narrow_window_bounds_the_number_strip_and_wraps() {
    let (mut d, mut app) = catalog(320.);
    sequence_click(&mut d, &mut app, "select sequence");
    assert!(
        d.texts_under("selection sequencer")
            .contains(&"#1".to_string())
    );
    let arrow = d.rect("next primary").unwrap().x;
    sequence_click(&mut d, &mut app, "previous primary");
    assert_eq!(d.rect("next primary").unwrap().x, arrow);
    assert!(
        d.texts_under("selection sequencer")
            .contains(&"#12".to_string())
    );
    for label in ["next primary", "keep selections"] {
        let r = d.rect(label).unwrap();
        assert!(r.x + r.w <= 320., "{r:?}");
    }
    sequence_click(&mut d, &mut app, "keep selections");
    assert_eq!(primary(&app), 5);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn sequencer_command_restores_a_kept_selection_from_the_keyboard() {
    let (mut d, mut app) = catalog(930.);
    let original = sels(&app);
    d.press(&mut app, ":select sequence<CR>3<Right><CR>");
    assert_eq!(texts(&app), ["12.50", "3.20", "6.00", "1.80"]);
    d.press(&mut app, ":select sequence<CR>");
    assert_eq!(sels(&app), original);
}

#[test]
fn sequencer_does_not_resume_an_unfinished_replace() {
    let (mut d, mut app) = catalog(930.);
    let before = text(&app);
    d.press(&mut app, "r");
    sequence_click(&mut d, &mut app, "select sequence");
    d.press(&mut app, "<Esc>j");
    assert_eq!(text(&app), before);
}

const CSV: &str =
    "item,price,stock\nnotebook, 12.50, 18\npen, 3.20, 24\nruler, 6.00, 12\npencil, 1.80, 36\n";

#[test]
fn builder_starts_with_plain_csv_and_keeps_prices_without_reflow() {
    let mut app = Kawoosh::new("catalog.csv", CSV);
    let mut d = Drive::new(920., 480.);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert!(d.rect("select sequence").is_none());
    d.press(&mut app, "2GVG");
    let original = app.ed.views[v].sels.clone();
    let panel = d.rect_labelled("lines").unwrap();
    sequence_click(&mut d, &mut app, "select sequence");
    sequence_click(&mut d, &mut app, "CSV fields");
    assert!(
        d.texts_under("statusline")
            .contains(&"12 selected".to_string())
    );
    assert!(d.texts_under("statusline").contains(&"PREVIEW".to_string()));
    sequence_click(&mut d, &mut app, "column 2");
    assert_eq!(app.ed.views[v].sels, original);
    assert_eq!(d.rect_labelled("lines").unwrap(), panel);
    assert!(
        d.texts_under("statusline")
            .contains(&"4 selected".to_string())
    );
    sequence_click(&mut d, &mut app, "keep selections");
    assert!(!app.ed.views[v].visual_linewise);
    assert_eq!(texts(&app), ["12.50", "3.20", "6.00", "1.80"]);
    sequence_click(&mut d, &mut app, "select sequence");
    assert_eq!(app.ed.views[v].sels, original);
    assert!(app.ed.views[v].visual_linewise);
    d.press(&mut app, "<leader>vbc2<CR>c9<Esc>");
    assert_eq!(
        text(&app),
        "item,price,stock\nnotebook, 9, 18\npen, 9, 24\nruler, 9, 12\npencil, 9, 36\n"
    );
}

#[test]
fn builder_csv_quotes_empty_fields_unicode_and_short_rows() {
    let mut app = Kawoosh::new(
        "t",
        "日, \"a,b\",3\r\ntwo,,3\r\nthree,\"a\"\"b\",4\r\nx\r\ny,\"multi\nline\",5",
    );
    let mut d = Drive::new(800., 400.);
    d.frame(&mut app);
    d.press(&mut app, "ggVG<leader>vbc2<CR>");
    assert_eq!(texts(&app), ["a,b", "a\"\"b", "multi\nline"]);
    d.press(&mut app, "cX<Esc>");
    assert_eq!(
        text(&app),
        "日, \"X\",3\r\ntwo,,3\r\nthree,\"X\",4\r\nx\r\ny,\"X\",5"
    );
}

#[test]
fn builder_other_sources_filter_and_escape() {
    for (key, expected) in [
        ("w", vec!["a", "12", "c", "7"]),
        ("n", vec!["12", "7"]),
        ("l", vec!["a 12", "c 7"]),
        ("p[0-9]+<CR>", vec!["12", "7"]),
        ("p<Space><CR>", vec![" ", " "]),
    ] {
        let mut app = Kawoosh::new("t", "a 12\n\nc 7");
        let mut d = Drive::new(900., 420.);
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        d.press(&mut app, "ggVG");
        let before = sels(&app);
        d.press(&mut app, &format!("<leader>vb{key}"));
        assert_eq!(sels(&app), before, "{key}");
        assert!(
            d.rect("keep selections").is_some(),
            "{key} {}",
            app.ed.message
        );
        d.press(&mut app, "2<Esc>");
        assert_eq!(sels(&app), before);
        assert!(app.ed.views[v].visual_linewise);
        d.press(&mut app, &format!("<leader>vb{key}<CR>"));
        assert_eq!(texts(&app), expected, "{key}");
        d.press(&mut app, "<leader>vb");
        assert_eq!(sels(&app), before, "{key}");
    }
}

#[test]
fn builder_skips_empty_columns_and_rejects_out_of_range_numbers() {
    for (src, invalid, valid, expected) in [
        ("a,,b\nx,,c", "2", "3", ["b", "c"]),
        (
            "1,2,3,4,5,6,7,8,9,ten\nA,B,C,D,E,F,G,H,I,TEN",
            "21",
            "10",
            ["ten", "TEN"],
        ),
    ] {
        let mut d = Drive::new(780., 400.);
        let mut app = Kawoosh::new("t", src);
        d.frame(&mut app);
        d.press(&mut app, "ggVG");
        let original = sels(&app);
        d.press(&mut app, &format!("<leader>vbc{invalid}<CR>"));
        assert!(d.rect("keep selections").is_none());
        assert_eq!(sels(&app), original);
        d.press(&mut app, &format!("{valid}<CR>"));
        assert_eq!(texts(&app), expected);
    }
}

#[test]
fn builder_can_refine_a_column_after_dragging_rows() {
    use kui_native::Vec2;
    let mut d = Drive::new(820., 400.);
    let mut app = Kawoosh::new("t", CSV);
    d.frame(&mut app);
    let lines = d.rect_labelled("lines").unwrap();
    let lh = app.cell_metrics().1;
    d.drag(
        &mut app,
        Vec2::new(lines.x + 1., lines.y + 1.5 * lh),
        Vec2::new(lines.x + 350., lines.y + 4.5 * lh),
    );
    sequence_click(&mut d, &mut app, "select sequence");
    d.press(&mut app, "c2e2<CR>");
    assert_eq!(texts(&app), ["12.50", "6.00"]);
}

#[test]
fn builder_pattern_rejects_partial_sets_and_keeps_the_input_editable() {
    for (src, pattern) in [
        ("abc".into(), "ZZZ"),
        ("abc".into(), "["),
        ("e\u{301}".into(), "e"),
        ("x".repeat(10001), "."),
    ] {
        let mut d = Drive::new(800., 400.);
        let mut app = Kawoosh::new("t", &src);
        d.frame(&mut app);
        d.press(&mut app, "ggVG");
        let original = sels(&app);
        d.press(&mut app, &format!("<leader>vbp{pattern}<CR>"));
        assert_eq!(app.ed.prompt_text().as_deref(), Some(pattern));
        app.menu_edit("cut");
        assert_eq!(text(&app), src);
        d.press(&mut app, "<Esc><Esc>");
        assert_eq!(sels(&app), original);
    }
}

#[test]
fn builder_pattern_matches_case_insensitively_inside_the_last_line_only() {
    let mut d = Drive::new(800., 400.);
    let mut app = Kawoosh::new("t", "error\nERROR Error error");
    d.frame(&mut app);
    d.press(&mut app, "GV<leader>vbperror<CR><CR>");
    assert_eq!(texts(&app), ["ERROR", "Error", "error"]);
}

#[test]
fn builder_rejects_partial_csv_rows_and_unclosed_quotes() {
    for (src, keys) in [
        ("a,b,c\nd,e,f", "gg0lvG$"),
        ("a,b,c\nd,e,f", "gg0vjl"),
        ("a,\"b,c\nd,e,f", "ggVG"),
    ] {
        let mut d = Drive::new(800., 400.);
        let mut app = Kawoosh::new("t", src);
        d.frame(&mut app);
        d.press(&mut app, keys);
        let original = sels(&app);
        d.press(&mut app, "<leader>vbc2<CR>");
        assert!(d.rect("keep selections").is_none(), "{keys}");
        assert!(d.rect("try again").is_some(), "{keys}");
        d.press(&mut app, "<Esc>");
        assert_eq!(sels(&app), original);
    }
}

#[test]
fn builder_invalid_stride_blocks_keep_until_corrected() {
    let mut d = Drive::new(800., 400.);
    let mut app = Kawoosh::new("t", "a b c d");
    d.frame(&mut app);
    d.press(&mut app, "V");
    let original = sels(&app);
    d.press(&mut app, ":select build<CR>w25<CR>");
    assert!(d.rect("keep selections").is_none());
    assert_eq!(sels(&app), original);
    d.press(&mut app, "3<CR>");
    assert_eq!(texts(&app), ["a", "d"]);
}

#[test]
fn inline_keys_are_opt_in_and_help_never_changes_the_draft() {
    let mut d = Drive::new(980., 480.);
    let mut app = Kawoosh::new("t", CSV);
    d.frame(&mut app);
    d.press(&mut app, "2GVG<leader>vb?");
    assert!(d.rect("selection help").is_none());
    assert!(d.rect_labelled("whichkey").is_none());
    d.press(&mut app, "<Esc><Esc>:set keys.hints<CR>2GVG");
    let original = sels(&app);
    assert_eq!(
        d.texts_under("select sequence"),
        ["spc", "v", "b", "Build selections…"]
    );
    assert!(!d.texts_under("statusline").join("").contains("Space"));
    d.press(&mut app, "<leader>vb");
    let bar = d.texts_under("selection sequencer");
    for key in ["c", "w", "n", "l", "p", "?"] {
        assert!(bar.iter().any(|k| k == key), "{key} {bar:?}");
    }
    sequence_click(&mut d, &mut app, "selection help");
    assert!(
        d.texts_under("whichkey")
            .contains(&"Build selections".into())
    );
    d.press(&mut app, "c2?");
    assert!(
        d.texts_under("whichkey")
            .contains(&"Type column number".into())
    );
    d.press(&mut app, "<Esc>");
    assert!(d.rect_labelled("whichkey").is_none());
    assert_eq!(sels(&app), original);
    d.press(&mut app, "e2?");
    assert!(d.texts_under("whichkey").contains(&"Move primary".into()));
    d.press(&mut app, "?<CR>");
    assert_eq!(texts(&app), ["12.50", "6.00"]);
    d.press(&mut app, "<leader>vb");
    assert_eq!(sels(&app), original);
    d.press(&mut app, "<Esc>:set -keys.hints<CR>2GVG<leader>vb");
    assert!(d.rect("selection help").is_none());
}

#[test]
fn hinted_regex_keeps_question_marks_and_reviews_before_applying() {
    let mut d = Drive::new(820., 400.);
    let mut app = Kawoosh::new("t", "color colour");
    d.frame(&mut app);
    d.press(&mut app, ":set keys.hints<CR>V<leader>vbpcolou?r");
    assert!(d.rect("pattern hint").is_some());
    assert_eq!(app.ed.prompt_text().as_deref(), Some("colou?r"));
    assert!(d.rect_labelled("whichkey").is_none());
    d.press(&mut app, "<CR>");
    assert!(app.ed.views[app.focused_view().unwrap()].visual_linewise);
    assert_eq!(sels(&app).len(), 1);
    d.press(&mut app, "<CR>");
    assert_eq!(texts(&app), ["color", "colour"]);
}

#[test]
fn builder_hint_respects_remaps_and_pending_replacements() {
    let mut app = Kawoosh::new("t", CSV);
    let mut d = Drive::new(760., 420.);
    d.frame(&mut app);
    d.press(&mut app, ":set keys.hints<CR>V");
    app.ed.keymap.set_leader("2").unwrap();
    d.frame(&mut app);
    assert!(!d.texts_under("select sequence").iter().any(|t| t == "2"));
    app.ed.keymap.set_leader(",").unwrap();
    d.frame(&mut app);
    assert!(d.texts_under("select sequence").iter().any(|t| t == ","));
    d.press(&mut app, "r");
    assert!(!d.texts_under("select sequence").iter().any(|t| t == ","));
    d.press(&mut app, "<Esc>ggV");
    app.ed.keymap.bind(Mode::Visual, "<leader>vb", "help");
    d.frame(&mut app);
    assert!(!d.texts_under("select sequence").iter().any(|t| t == ","));
}

#[test]
fn inline_keys_fit_the_strip_at_narrow_widths() {
    for width in [320., 390., 480., 620., 790.] {
        let mut d = Drive::new(width, 405.);
        let mut app = Kawoosh::new("t", CSV);
        d.frame(&mut app);
        for step in [
            ":set keys.hints<CR>2GVG<leader>vb",
            "c",
            "2?",
            "e2?",
            "<Esc>",
        ] {
            d.press(&mut app, step);
            for label in ["selection help", "cancel sequence", "keep selections"] {
                if let Some(r) = d.rect(label) {
                    assert!(r.x + r.w <= width, "{label} on {width} after {step}: {r:?}");
                }
            }
            assert_eq!(d.warnings(), Vec::<String>::new(), "{width} after {step}");
        }
    }
}

#[test]
fn hinted_selection_action_is_one_target_below_the_status_and_yields_to_messages() {
    for width in [320., 780., 1100.] {
        let mut app = Kawoosh::new("catalog.csv", CSV);
        let mut d = Drive::new(width, 410.);
        d.frame(&mut app);
        let lines = d.rect_labelled("lines").unwrap();
        d.press(&mut app, ":set keys.hints<CR>2GVG");
        let status = d.rect_labelled("statusline").unwrap();
        let check = |d: &Drive, action: &str| {
            let target = d.rect_labelled("select sequence").unwrap();
            assert!(
                target.y >= status.y + status.h - 0.5 && target.x + target.w <= width,
                "{target:?} {status:?}"
            );
            assert_eq!(d.texts_under("select sequence"), ["spc", "v", "b", action]);
            assert_eq!(d.rect_labelled("lines").unwrap(), lines);
            for text in d.texts_under("statusline") {
                assert!(
                    !text.contains("Restore")
                        && !text.contains("Change")
                        && !text.contains("Space"),
                    "{text}"
                );
            }
        };
        check(&d, "Build selections…");
        sequence_click(&mut d, &mut app, "select sequence");
        d.press(&mut app, "c2<CR>");
        assert_eq!(texts(&app), ["12.50", "3.20", "6.00", "1.80"]);
        check(&d, "Restore original range");
        assert!(
            d.texts_under("statusline")
                .contains(&"4 selected".to_string())
        );
        app.ed.message = "file changed on disk".to_string();
        d.frame(&mut app);
        assert!(
            d.core
                .nodes()
                .iter()
                .any(|n| n.text.as_deref() == Some("file changed on disk")
                    && n.rect.y >= status.y + status.h - 0.5),
            "message: {:?}, nodes: {:?}",
            app.ed.message,
            d.core
                .nodes()
                .iter()
                .filter_map(|n| n.text.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            d.texts_under("select sequence")
                .join("")
                .contains("Restore")
        );
        app.ed.message.clear();
        d.frame(&mut app);
        sequence_click(&mut d, &mut app, "select sequence");
        check(&d, "Build selections…");
        d.press(&mut app, "<leader>vl");
        check(&d, "Filter selections…");
        assert_eq!(d.warnings(), Vec::<String>::new());
    }
}

#[test]
fn restore_does_not_reuse_a_pending_character_on_the_original_ranges() {
    let (mut d, mut app) = catalog(920.);
    let original = sels(&app);
    let before = text(&app);
    d.press(&mut app, "<leader>vb3<CR>r");
    assert!(app.ed.awaiting_char());
    sequence_click(&mut d, &mut app, "select sequence");
    assert_eq!(sels(&app), original);
    assert!(!app.ed.awaiting_char());
    d.press(&mut app, "j");
    assert_eq!(text(&app), before);
}

#[test]
fn typed_columns_are_one_number_and_buttons_are_independent() {
    let mut d = Drive::new(870., 425.);
    let mut app = Kawoosh::new("t", CSV);
    d.frame(&mut app);
    d.press(&mut app, "2GVG<leader>vbc12<CR>");
    assert!(d.rect("keep selections").is_none());
    sequence_click(&mut d, &mut app, "column 1");
    sequence_click(&mut d, &mut app, "column 2");
    d.press(&mut app, "<CR>");
    assert_eq!(texts(&app), ["12.50", "3.20", "6.00", "1.80"]);
}

#[test]
fn csv_rejects_a_whole_physical_line_inside_a_quoted_field() {
    let mut d = Drive::new(880., 400.);
    let mut app = Kawoosh::new("t", "a,\"first\ninside,123\nlast\",9\nb,\"x\"\"y\",2");
    d.frame(&mut app);
    d.press(&mut app, "2GV<leader>vbc2<CR>");
    assert!(d.rect("try again").is_some());
    d.press(&mut app, "<Esc><Esc>GV<leader>vbc2<CR>");
    assert_eq!(texts(&app), ["x\"\"y"]);
}

#[test]
fn builder_reports_pattern_errors_without_the_selection_status_module() {
    let mut d = Drive::new(770., 450.);
    let mut app = Kawoosh::new("t", &"a".repeat(12000));
    app.ed.settings.set(
        kawoosh_editor::Layer::User,
        "statusline.layout",
        kawoosh_editor::Setting::List(vec![kawoosh_editor::Setting::Str("mode".into())]),
    );
    d.frame(&mut app);
    d.press(&mut app, "V<leader>vbp[<CR>");
    assert_eq!(d.texts_under("pattern error"), ["Invalid pattern"]);
    d.press(&mut app, "<BS>b*<CR>");
    assert!(
        d.texts_under("pattern error")
            .iter()
            .any(|t| t.contains("10,000") || t.contains("too slow"))
    );
    assert_eq!(app.ed.prompt_text().as_deref(), Some("b*"));
}

#[test]
fn undo_redo_carries_sibling_visual_selections() {
    let mut d = Drive::new(900., 500.);
    let mut app = Kawoosh::new("t", "A foo B");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let sibling = app.ed.add_view(app.ed.views[v].buffer);
    app.ed.set_mode(sibling, Mode::Visual);
    app.ed.views[sibling].sels =
        kawoosh_editor::Selections::single(kawoosh_editor::Selection::new(4, 2));
    for (keys, offset) in [("iZ<Esc>", 1), ("u", 0), ("<C-r>", 1), ("u", 0)] {
        d.press(&mut app, keys);
        let s = app.ed.views[sibling].sels.primary();
        assert_eq!((s.anchor, s.head), (4 + offset, 2 + offset), "{keys}");
    }
    app.ed.run(sibling, "change", &[], None);
    app.ed.text(sibling, "X");
    assert_eq!(text(&app), "A X B");
}

#[test]
fn recording_never_reinterprets_csv_keys_as_a_visual_change() {
    let mut app = Kawoosh::new("t", "foo,2,3");
    let mut d = Drive::new(840., 460.);
    d.frame(&mut app);
    d.press(&mut app, "qaA!<Esc>qu");
    d.press(&mut app, "qaV<Space>vbc2<CR>");
    assert_eq!(text(&app), "foo,2,3");
    assert_eq!(texts(&app), ["2"]);
    assert_eq!(app.ed.recording(), None);
    d.press(&mut app, "<Esc>@a");
    assert_eq!(text(&app), "foo,2,3!", "the saved macro survives");
}

#[test]
fn rotate_or_cancel_a_count_then_restore_the_original_line() {
    for keys in [")", "2<Space>?<Esc>"] {
        let mut app = Kawoosh::new("t", "foo bar baz");
        let mut d = Drive::new(840., 460.);
        d.frame(&mut app);
        d.press(&mut app, ":set keys.hints<CR>V<Space>vbw<CR>");
        d.press(&mut app, keys);
        d.press(&mut app, "<Space>vb");
        assert!(
            app.ed.views[app.focused_view().unwrap()].visual_linewise,
            "{keys}"
        );
        assert_eq!(sels(&app), [(0, 0)]);
    }
}

#[test]
fn kept_words_survive_a_failed_syntax_motion() {
    let mut app = Kawoosh::new("t", "foo bar baz");
    let mut d = Drive::new(840., 460.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw<CR>af");
    assert_eq!(app.focused_mode(), Mode::Visual);
    assert_eq!(texts(&app), ["foo", "bar", "baz"]);
}

#[test]
fn moving_primary_does_not_accept_a_rejected_stride() {
    for keys in ["5<Left>", "25<Right>"] {
        let mut app = Kawoosh::new("t", "a b c d");
        let mut d = Drive::new(840., 460.);
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vbw");
        d.press(&mut app, keys);
        d.press(&mut app, "<CR>");
        assert!(d.rect("keep selections").is_none());
        assert_eq!(sels(&app), [(0, 0)]);
        d.press(&mut app, "2<CR>");
        assert_eq!(texts(&app).len(), 2);
    }
}

#[test]
fn pattern_cancel_restores_the_original_viewport() {
    let body = (1..=150).map(|n| format!("{n}\n")).collect::<String>();
    for cancel in ["<Esc><Esc>", "<C-c>"] {
        let mut app = Kawoosh::new("t", &body);
        let mut d = Drive::new(450., 390.);
        d.frame(&mut app);
        d.press(&mut app, "ggV80G3j");
        let v = app.focused_view().unwrap();
        let top = app.ed.views[v].top;
        d.press(&mut app, "<Space>vbp12");
        d.press(&mut app, cancel);
        d.frame(&mut app);
        assert_eq!(app.ed.views[v].top, top, "{cancel}");
        assert_eq!(app.ed.prompt_kind(), None);
    }
}

#[test]
fn csv_preserves_a_leading_byte_order_mark() {
    for (field, result) in [("x", "X"), ("\"x\"", "\"X\""), ("", "")] {
        let mut app = Kawoosh::new("t", &format!("\u{feff}{field},2\ny,3"));
        let mut d = Drive::new(840., 460.);
        d.frame(&mut app);
        d.press(&mut app, "ggVG<Space>vbc1<CR>cX<Esc>");
        assert_eq!(text(&app), format!("\u{feff}{result},2\nX,3"));
    }
}

#[test]
fn changing_adjacent_matches_replaces_each_once_and_undo_is_atomic() {
    for (input, expected) in [("xxx", "abcabcabc"), ("xx x xx", "abcabc abc abcabc")] {
        let mut app = Kawoosh::new("t", input);
        let mut d = Drive::new(840., 460.);
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vbpx<CR><CR>cabc<Esc>");
        assert_eq!(text(&app), expected);
        d.press(&mut app, "u");
        assert_eq!(text(&app), input);
    }
}

#[test]
fn builder_yields_to_longer_visual_user_maps() {
    for key in ["<leader>vbb", "<Space>vbb"] {
        let mut app = Kawoosh::new("t", "foo");
        let mut d = Drive::new(840., 460.);
        app.ed.keymap.bind(Mode::Visual, key, "delete");
        d.frame(&mut app);
        d.press(&mut app, "V<Space>v");
        assert!(
            !d.texts_under("whichkey")
                .iter()
                .any(|s| s.contains("Build selections"))
        );
        d.press(&mut app, "b");
        assert!(d.texts_under("whichkey").contains(&"delete".into()));
        d.press(&mut app, "b");
        assert_eq!(text(&app), "", "{key}");
        app.ed.keymap.unbind(Mode::Visual, key);
        d.press(&mut app, "uV<Space>vb");
        assert!(d.rect("selection sequencer").is_some());
    }
}

#[test]
fn accessible_selection_controls_expose_the_count_and_checked_choice() {
    let mut app = Kawoosh::new("t", "foo bar baz");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vs\\w+<CR>");
    let named = |d: &mut Drive, word: &str| {
        d.core
            .access_tree()
            .nodes
            .iter()
            .any(|n| n.name.as_deref().is_some_and(|name| name.contains(word)))
    };
    assert!(named(&mut d, "3 selected"));
    d.press(&mut app, "<Space>vb");
    assert!(
        d.core
            .access_tree()
            .nodes
            .iter()
            .any(|n| n.name.as_deref() == Some("2nd") && n.checked == Some(true))
    );
    d.press(&mut app, "<CR>");
    assert!(named(&mut d, "2 selected"));
    assert!(named(&mut d, "Restore"));
}

#[test]
fn builder_navigation_uses_icons_instead_of_font_arrows() {
    let mut app = Kawoosh::new("t", "one two three");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw");
    let labels = d.texts_under("selection sequencer");
    assert!(labels.iter().any(|s| s == "Keep"));
    assert!(!labels.iter().any(|s| s.contains(['‹', '›', '↵'])));
    sequence_click(&mut d, &mut app, "next primary");
    d.press(&mut app, "2<CR>");
    assert_eq!(texts(&app), ["two"]);
}

#[test]
fn large_word_previews_filter_without_changing_the_underlying_selection() {
    for row in ["a\n", "中\n"] {
        let mut app = Kawoosh::new("t", &row.repeat(5000));
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, "ggVG");
        let before = sels(&app);
        d.press(&mut app, "<Space>vbw");
        for expected in ["5000 selected", "2500 selected"] {
            assert!(d.texts_under("statusline").iter().any(|s| s == expected));
            assert_eq!(sels(&app), before);
            d.press(&mut app, "2");
        }
        d.press(&mut app, "<CR>");
        assert_eq!(sels(&app).len(), 2500);
    }
}

#[test]
fn replacing_a_flag_keeps_the_next_flag_intact() {
    for count in [31, 32, 33] {
        let prefix = "🇫🇷".repeat(count);
        let mut app = Kawoosh::new("t", &format!("{prefix}🇬🇧🇺🇸"));
        let mut d = Drive::new(900., 500.);
        d.frame(&mut app);
        d.press(&mut app, "ggVG<Space>vbp🇬🇧<CR><CR>cX<Esc>");
        assert_eq!(text(&app), format!("{prefix}X🇺🇸"));
    }
}

#[test]
fn undoing_the_text_selected_in_a_split_disarms_that_selection() {
    let mut d = Drive::new(900., 500.);
    let mut app = Kawoosh::new("t", "old");
    d.frame(&mut app);
    d.press(&mut app, "inew <Esc>");
    let v = app.focused_view().unwrap();
    let sibling = app.ed.add_view(app.ed.views[v].buffer);
    app.ed.set_mode(sibling, Mode::Visual);
    app.ed.views[sibling].sels =
        kawoosh_editor::Selections::single(kawoosh_editor::Selection::new(0, 2));
    d.press(&mut app, "u");
    assert_eq!(text(&app), "old");
    assert_eq!(app.ed.mode(sibling), Mode::Normal);
    assert!(app.ed.views[sibling].sels.primary().is_empty());
}

#[test]
fn split_undo_keeps_carets_between_disjoint_edits() {
    for undo in ["u", "u<C-r>u"] {
        let mut app = Kawoosh::new("t", "x foo x tail");
        let mut d = Drive::new(900., 500.);
        d.frame(&mut app);
        d.press(
            &mut app,
            &format!("gg0<C-w>vw<C-w>h:%s/x/y/g<CR>{undo}<C-w>liZ<Esc>"),
        );
        assert_eq!(text(&app), "x Zfoo x tail");
    }
}

#[test]
fn split_undo_identifies_which_repeated_word_was_inserted() {
    let mut app = Kawoosh::new("t", "foo foo B");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.press(&mut app, "gg0<C-w>vviw<C-w>hgg0ifoo <Esc>u<C-w>lcX<Esc>");
    assert_eq!(text(&app), "X foo B");
}

#[test]
fn pointer_placement_retires_adjacent_insertion_sites() {
    use kui_native::MouseButton;
    for button in [MouseButton::Primary, MouseButton::Secondary] {
        let mut app = Kawoosh::new("t", "xxxZ");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vbpx<CR><CR>c");
        let r = d
            .core
            .nodes()
            .iter()
            .find(|n| n.label.as_deref() == Some("lines"))
            .unwrap()
            .rect;
        for dx in [30., 2.] {
            d.button_click(&mut app, r.x + dx, r.y + 10., button);
            d.frame(&mut app);
            if button == MouseButton::Secondary {
                d.press(&mut app, "<Esc>");
            }
        }
        d.press(&mut app, "Q<Esc>");
        assert_eq!(text(&app), "QZ");
    }
}

#[test]
fn adjacent_replacements_keep_separate_unicode_input_streams() {
    for grapheme in ["🇺🇸", "👩‍💻", "क्‍ष"] {
        let mut app = Kawoosh::new("t", "xx");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vbpx<CR><CR>c");
        for c in grapheme.chars() {
            d.press(&mut app, &c.to_string());
        }
        d.press(&mut app, "<Esc>");
        assert_eq!(text(&app), grapheme.repeat(2));
        d.press(&mut app, "u.");
        assert_eq!(text(&app), grapheme.repeat(2));
    }
}

#[test]
fn adjacent_changes_preserve_sites_through_correction_and_newline() {
    for (keys, expected) in [
        ("X<BS>Y", "YYY"),
        ("<CR>X", "\nX\nX\nX"),
        ("AB<BS><BS>c", "ccc"),
    ] {
        let mut app = Kawoosh::new("t", "xxx");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, &format!("V<Space>vbpx<CR><CR>c{keys}<Esc>"));
        assert_eq!(text(&app), expected);
        d.press(&mut app, "u");
        assert_eq!(text(&app), "xxx");
    }
}

#[test]
fn wide_csv_stepper_reports_the_current_column() {
    let mut d = Drive::new(960., 540.);
    let mut app = Kawoosh::new("t", "a,b,c,d,e,f,g");
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbc2");
    for label in ["CSV column 2 of 7", "CSV column 3 of 7"] {
        let tree = d.core.access_tree();
        assert!(
            tree.nodes
                .iter()
                .any(|n| n.name.as_deref() == Some(label) && n.role == kui_native::Role::Group)
        );
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.name.as_deref() == Some("all fields")
                    && n.role == kui_native::Role::Radio)
        );
        d.press(&mut app, "<Right>");
    }
    d.press(&mut app, "9");
    assert!(d.core.access_tree().nodes.iter().any(|n|n.role==kui_native::Role::Group && n.name.as_deref()==Some("Empty column")));
    assert!(d.warnings().is_empty());
}

#[test]
fn invalid_stride_hides_unavailable_primary_controls() {
    let mut d = Drive::new(960., 540.);
    let mut app = Kawoosh::new("t", "a b c d");
    d.frame(&mut app);
    d.press(&mut app, ":set keys.hints<CR>V<Space>vbw25?");
    assert!(!d.texts_under("whichkey").contains(&"Move primary".into()));
    assert!(d.rect_labelled("next primary").is_none());
    d.press(&mut app, "<Esc>2?");
    assert!(d.texts_under("whichkey").contains(&"Move primary".into()));
    assert!(d.rect_labelled("next primary").is_some());
}

#[test]
fn undo_after_an_external_edit_carries_the_actual_text() {
    let mut app = Kawoosh::new("t", "abcdef");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "gg0iX<Esc>");
    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    app.ed.buffers[id].replace(0..0, "YY");
    d.press(&mut app, "<C-w>vgg03l<C-w>hu<C-w>l");
    assert_eq!(text(&app), "abcdef");
    assert_eq!(sels(&app), [(0, 0)]);
}

#[test]
fn split_undo_disarms_a_line_selection_before_joining_lines() {
    let mut app = Kawoosh::new("t", "abcTAIL");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "gg03li<CR><Esc>gg0<C-w>vV<C-w>hu<C-w>l");
    assert_eq!(app.focused_mode(), Mode::Normal);
    d.press(&mut app, "d");
    assert_eq!(text(&app), "abcTAIL");
}

#[test]
fn builder_ignores_disabled_longer_mappings_in_dispatch_and_help() {
    for key in ["<leader>vbb", "<Space>vbb"] {
        let mut d = Drive::new(960., 540.);
        let mut app = Kawoosh::new("t", "foo,bar");
        app.ed.keymap.bind_when(
            Mode::Visual,
            key,
            "delete",
            &[kawoosh_editor::Cond::parse("readonly")],
        );
        d.frame(&mut app);
        d.press(&mut app, "V<Space>v");
        assert!(
            d.texts_under("whichkey")
                .iter()
                .any(|s| s.contains("Build selections")),
            "{key}"
        );
        d.press(&mut app, "bc2<CR>cX<Esc>");
        assert_eq!(text(&app), "foo,X", "{key}");
    }
}

#[test]
fn named_sequence_filters_the_kept_set_even_after_rotation() {
    for (rotation, expected) in [(")", "a X c X"), ("", "X b X d")] {
        let mut d = Drive::new(960., 540.);
        let mut app = Kawoosh::new("t", "a b c d");
        d.frame(&mut app);
        d.press(
            &mut app,
            &format!("V<Space>vbw<CR>{rotation}:select sequence<CR>2<CR>cX<Esc>"),
        );
        assert_eq!(text(&app), expected);
    }
}

#[test]
fn restore_keeps_the_bare_visual_safeguard_for_failed_text_objects() {
    for route in ["<CR><Space>vb", "<Esc>"] {
        let mut app = Kawoosh::new("t", "one two\nthree");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        d.press(&mut app, &format!("V<Space>vbw{route}afd"));
        assert_eq!(text(&app), "one two\nthree");
    }
}

#[test]
fn split_undo_disarms_a_selection_joined_to_a_prefix() {
    let mut app = Kawoosh::new("t", "abcTAIL\nnext");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "gg03li<CR><Esc>gg0<C-w>vjV<C-w>hu<C-w>l");
    assert_eq!(app.focused_mode(), Mode::Normal);
    d.press(&mut app, "d");
    assert_eq!(text(&app), "abcTAIL\nnext");
}

#[test]
fn csv_accessibility_counts_trailing_empty_columns() {
    let mut app = Kawoosh::new("t", "a,b,c,d,e,f,g,,");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbc2");
    assert!(
        d.core
            .access_tree()
            .nodes
            .iter()
            .any(|n| n.name.as_deref() == Some("CSV column 2 of 9"))
    );
}

#[test]
fn explicit_visual_maps_win_over_disabled_builder_alternatives() {
    for direct in [true, false] {
        let mut app = Kawoosh::new("t", "foo,bar");
        let mut d = Drive::new(960., 540.);
        let km = &mut app.ed.keymap;
        let disabled = [kawoosh_editor::Cond::parse("readonly")];
        if direct {
            km.bind(Mode::Visual, "<Space>vb", "delete");
            km.bind_when(Mode::Visual, "<leader>vbb", "delete", &disabled);
        } else {
            km.bind_when(Mode::Visual, "<leader>vb", "delete", &disabled);
            km.bind(Mode::Visual, "<leader>vbb", "delete");
        }
        d.frame(&mut app);
        d.press(&mut app, "V<Space>v");
        assert!(
            !d.texts_under("whichkey")
                .iter()
                .any(|s| s.contains("Build selections"))
        );
        d.press(&mut app, if direct { "b" } else { "bb" });
        assert_eq!(text(&app), "", "direct={direct}");
    }
}

#[test]
fn an_active_local_prefix_shadows_a_global_builder_override() {
    for direct in [true, false] {
        let mut app = Kawoosh::new("t", "foo");
        let mut d = Drive::new(960., 540.);
        let km = &mut app.ed.keymap;
        if direct {
            km.bind(Mode::Visual, "<Space>vb", "delete");
        } else {
            km.bind_when(
                Mode::Visual,
                "<leader>vb",
                "delete",
                &[kawoosh_editor::Cond::parse("!readonly")],
            );
        }
        km.bind_local("buffer:t", Mode::Visual, "<leader>vbb", "yank", &[]);
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vb");
        assert_eq!(text(&app), "foo");
        d.press(&mut app, "b");
        assert_eq!(app.ed.memory.head().unwrap().text.trim(), "foo");
    }
}

#[test]
fn inactive_local_override_and_inactive_child_leave_the_builder_available() {
    let mut app = Kawoosh::new("t", "foo");
    let mut d = Drive::new(960., 540.);
    let disabled = [kawoosh_editor::Cond::parse("readonly")];
    let km = &mut app.ed.keymap;
    km.bind_local("buffer:t", Mode::Visual, "<leader>vb", "delete", &disabled);
    km.bind_when(Mode::Visual, "<leader>vbb", "delete", &disabled);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw<CR>cZ<Esc>");
    assert_eq!(text(&app), "Z");
    app.ed
        .keymap
        .unbind_local("buffer:t", Mode::Visual, "<leader>vb");
    d.press(&mut app, "uV<Space>v<C-b>w<CR>cZ<Esc>");
    assert_eq!(text(&app), "Z");
}

#[test]
fn a_local_pass_hands_down_to_the_builder_when_its_child_is_disabled() {
    let mut app = Kawoosh::new("t", "foo");
    let mut d = Drive::new(960., 540.);
    app.ed.register("passes", |ed, _| ed.pass());
    app.ed
        .keymap
        .bind_local("buffer:t", Mode::Visual, "<leader>vb", "passes", &[]);
    app.ed.keymap.bind_when(
        Mode::Visual,
        "<leader>vbb",
        "delete",
        &[kawoosh_editor::Cond::parse("readonly")],
    );
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw<CR>cZ<Esc>");
    assert_eq!(text(&app), "Z");
}

#[test]
fn disabled_literal_does_not_hide_the_selection_builder() {
    let mut app = Kawoosh::new("t", "foo,bar");
    let mut d = Drive::new(960., 540.);
    app.ed.keymap.bind_when(
        Mode::Visual,
        "<Space>vb",
        "delete",
        &[kawoosh_editor::Cond::parse("readonly")],
    );
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw<CR>cQ<Esc>");
    assert_eq!(text(&app), "Q,Q");
}

#[test]
fn live_builder_continuations_wait_past_a_disabled_local_or_literal_override() {
    for local in [true, false] {
        let mut app = Kawoosh::new("t", "foo,bar");
        let mut d = Drive::new(960., 540.);
        let km = &mut app.ed.keymap;
        if local {
            km.bind_local(
                "buffer:t",
                Mode::Visual,
                "<leader>vb",
                "delete",
                &[kawoosh_editor::Cond::parse("readonly")],
            );
            km.bind_local("buffer:t", Mode::Visual, "<leader>vbb", "yank", &[]);
        } else {
            km.bind(Mode::Visual, "<Space>vb", "delete");
            km.bind(Mode::Visual, "<leader>vbb", "yank");
        }
        d.frame(&mut app);
        d.press(&mut app, "V<Space>vb");
        assert_eq!(text(&app), "foo,bar");
        d.press(&mut app, "b");
        assert_eq!(app.ed.memory.head().unwrap().text.trim(), "foo,bar");
    }
}

#[test]
fn enabled_override_on_the_leader_node_still_wins_immediately() {
    let mut app = Kawoosh::new("t", "foo");
    let mut d = Drive::new(960., 540.);
    let km = &mut app.ed.keymap;
    km.bind_when(
        Mode::Visual,
        "<leader>vb",
        "delete",
        &[kawoosh_editor::Cond::parse("!readonly")],
    );
    km.bind(Mode::Visual, "<leader>vbb", "yank");
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vb");
    assert_eq!(text(&app), "");
}

#[test]
fn unknown_private_command_names_stay_out_of_messages() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "private_marker", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "unknown private command");
    assert!(!app.notes.render_log().contains("private_marker"));
}

#[test]
fn a_live_leader_override_does_not_hide_an_explicit_literal_key() {
    let mut app = Kawoosh::new("t", "foo");
    let mut d = Drive::new(960., 540.);
    let km = &mut app.ed.keymap;
    km.bind(Mode::Visual, "<Space>vb", "yank");
    km.bind_when(
        Mode::Visual,
        "<leader>vb",
        "delete",
        &[kawoosh_editor::Cond::parse("!readonly")],
    );
    km.bind(Mode::Visual, "<leader>vbb", "yank");
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vb");
    assert_eq!(text(&app), "foo");
    assert_eq!(app.ed.memory.head().unwrap().text.trim(), "foo");
}

#[test]
fn an_inactive_local_leader_prefix_does_not_hide_a_local_literal() {
    let mut app = Kawoosh::new("t", "foo");
    let mut d = Drive::new(960., 540.);
    let km = &mut app.ed.keymap;
    km.bind_local("buffer:t", Mode::Visual, "<Space>vb", "yank", &[]);
    km.bind_local(
        "buffer:t",
        Mode::Visual,
        "<leader>vbb",
        "delete",
        &[kawoosh_editor::Cond::parse("readonly")],
    );
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vb");
    assert_eq!(text(&app), "foo");
    assert_eq!(app.ed.memory.head().unwrap().text.trim(), "foo");
}

#[test]
fn restoring_the_original_range_cancels_recording_before_a_destructive_tail() {
    let mut app = Kawoosh::new("t", "foo bar");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbw<CR>qa");
    assert_eq!(app.ed.recording(), Some('a'));
    d.press(&mut app, "<Space>vbd");
    assert!(app.ed.recording().is_none());
    assert_eq!(text(&app), "");
    d.press(&mut app, "u<Esc><Esc>,gg0V<Space>vbw<CR>@a");
    assert_eq!(text(&app), "foo bar");
}

#[test]
fn cancelling_a_filter_preserves_restore_for_the_built_column() {
    let mut app = Kawoosh::new("t", "A,10\nB,20\nC,30");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "ggVG");
    let original = sels(&app);
    d.press(&mut app, "<Space>vbc2<CR>:select sequence<CR>2<Esc>");
    assert_eq!(texts(&app), ["10", "20", "30"]);
    d.press(&mut app, "<Space>vb");
    assert_eq!(sels(&app), original);
    assert!(app.ed.views[app.focused_view().unwrap()].visual_linewise);
}

#[test]
fn insert_status_counts_sites_hidden_by_coincident_carets() {
    let mut app = Kawoosh::new("t", "xx x xx");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbpx<CR><CR>c");
    d.frame(&mut app);
    assert_eq!(sels(&app).len(), 3);
    assert!(
        d.texts_under("statusline")
            .iter()
            .any(|s| s == "5 insertion sites")
    );
    d.press(&mut app, "Z<Esc>");
    d.frame(&mut app);
    assert_eq!(text(&app), "ZZ Z ZZ");
    assert!(
        !d.texts_under("statusline")
            .iter()
            .any(|s| s.contains("insertion sites"))
    );
}

#[test]
fn menu_paste_follows_the_last_grapheme_of_a_double_clicked_word() {
    for word in ["abc", "é", "café"] {
        let mut app = Kawoosh::new("t", &format!("{word},def"));
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        let r = d
            .core
            .nodes()
            .iter()
            .find(|n| n.label.as_deref() == Some("lines"))
            .unwrap()
            .rect;
        d.double_click(&mut app, r.x + 3., r.y + 10.);
        d.frame(&mut app);
        app.menu_edit("paste");
        d.frame(&mut app);
        d.input(
            &mut app,
            kui_native::InputEvent::Paste {
                text: "X".into(),
                marks: Default::default(),
            },
        );
        d.frame(&mut app);
        assert_eq!(text(&app), format!("{word}X,def"));
    }
}
#[test]
fn leaving_insert_for_another_buffer_finishes_dot() {
    let mut app = Kawoosh::new("t", "hello");
    let mut d = Drive::new(800., 400.);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let other = app.ed.add_buffer(kawoosh_doc::Buffer::new("u", "other"));
    d.keys(&mut app, "xiX");
    app.show_buffer(v, other);
    d.keys(&mut app, ".");
    assert_eq!(app.ed.buffer_of(v).text(), "Xother");
}
