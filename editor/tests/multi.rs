//! Multibuffers (docs/design/search.md Decisions 1–5): excerpts of
//! other buffers kept equal to them both ways, the gaps refusing edits,
//! undo stepping the sources.

use kawoosh_doc::{Buffer, BufferId};
use kawoosh_editor::{Editor, KeyStroke, MultiLine, Part, ViewId};

struct T {
    ed: Editor,
    v: ViewId,
    m: BufferId,
    a: BufferId,
    b: BufferId,
}

/// Two sources — `a` with a final newline, `b` without — and a
/// multibuffer of lines 1–2 of each under a header.
fn two() -> T {
    let mut ed = Editor::new();
    let a = ed.add_buffer(Buffer::new("a", "a0\na1\na2\na3\n"));
    let b = ed.add_buffer(Buffer::new("b", "b0\nb1\nb2"));
    let m = ed.open_multi(
        "search",
        vec![
            Part::Gap("A\n".into()),
            Part::Lines(a, 1..3),
            Part::Gap("B\n".into()),
            Part::Lines(b, 1..3),
        ],
    );
    let v = ed.add_view(m);
    T { ed, v, m, a, b }
}

impl T {
    fn keys(&mut self, seq: &str) -> &mut Self {
        for k in kawoosh_editor::keymap::parse_notation(seq) {
            self.ed.key(self.v, stroke_of(&k));
        }
        self
    }
    fn text(&self, id: BufferId) -> String {
        self.ed.buffers[id].text()
    }
    fn multi(&self) -> String {
        self.text(self.m)
    }
    /// A view of its own on source `id`, for editing it "elsewhere".
    fn view_on(&mut self, id: BufferId) -> ViewId {
        self.ed.add_view(id)
    }
    fn keys_on(&mut self, v: ViewId, seq: &str) {
        for k in kawoosh_editor::keymap::parse_notation(seq) {
            self.ed.key(v, stroke_of(&k));
        }
    }
}

fn stroke_of(k: &str) -> KeyStroke {
    if let Some(inner) = k.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        let mut st = KeyStroke::plain("");
        let mut parts: Vec<&str> = inner.split('-').collect();
        let base = parts.pop().unwrap();
        for m in parts {
            match m {
                "C" => st.ctrl = true,
                "A" => st.alt = true,
                "S" => st.shift = true,
                _ => {}
            }
        }
        st.code = match base {
            "Esc" => "escape".into(),
            "CR" => "enter".into(),
            "BS" => "backspace".into(),
            "Del" => "delete".into(),
            other => other.into(),
        };
        st
    } else {
        let mut st = KeyStroke::plain(k);
        st.text = Some(k.to_string());
        st
    }
}

#[test]
fn a_multibuffer_shows_the_lines_asked_for() {
    let t = two();
    // `b`'s last line has no newline: the multibuffer adds its own.
    assert_eq!(t.multi(), "A\na1\na2\nB\nb1\nb2\n");
    assert!(t.ed.is_multi(t.m));
    assert!(!t.ed.buffers[t.m].modified);
    // The gutter's numbers: the file's lines, none on a header.
    let lines = t.ed.multi_lines(t.m, 0..6);
    // Each header, the file it opens.
    use MultiLine::{File, Header};
    assert_eq!(
        lines,
        vec![
            Header(t.a),
            File(t.a, 1),
            File(t.a, 2),
            Header(t.b),
            File(t.b, 1),
            File(t.b, 2)
        ]
    );
    assert_eq!(t.ed.multi_at(t.m, 2), Some((t.a, 3)));
    assert_eq!(t.ed.multi_at(t.m, 0), None);
}

#[test]
fn typing_in_an_excerpt_is_in_the_source_at_once() {
    let mut t = two();
    t.keys("jA!<Esc>");
    assert_eq!(t.multi(), "A\na1!\na2\nB\nb1\nb2\n");
    assert_eq!(t.text(t.a), "a0\na1!\na2\na3\n");
    assert!(t.ed.buffers[t.a].modified);
    assert!(t.ed.buffers[t.m].modified, "modified while a source is");
    // The second file, whose last line is bare: it stays bare.
    t.keys("gg5jA?<Esc>");
    assert_eq!(t.text(t.b), "b0\nb1\nb2?");
    // Mid-insert, before `<Esc>`: live, key by key.
    t.keys("ggjjI>");
    assert_eq!(t.text(t.a), "a0\na1!\n>a2\na3\n");
    t.keys("<Esc>");
}

#[test]
fn lines_come_and_go_through_an_excerpt() {
    let mut t = two();
    // A line opened below an excerpt's last line is the file's, after
    // the same line.
    t.keys("jjonew<Esc>");
    assert_eq!(t.multi(), "A\na1\na2\nnew\nB\nb1\nb2\n");
    assert_eq!(t.text(t.a), "a0\na1\na2\nnew\na3\n");
    // A bare last line: one after it gets the newline between them.
    t.keys("gg6jomore<Esc>");
    assert_eq!(t.text(t.b), "b0\nb1\nb2\nmore");
    assert_eq!(t.multi(), "A\na1\na2\nnew\nB\nb1\nb2\nmore\n");
    // `dd` of an excerpt's lines, its last among them.
    t.keys("ggjdd");
    assert_eq!(t.text(t.a), "a0\na2\nnew\na3\n");
    t.keys("jdd");
    assert_eq!(t.text(t.a), "a0\na2\na3\n");
    assert_eq!(t.multi(), "A\na2\nB\nb1\nb2\nmore\n");
    t.keys("ggjdd");
    assert_eq!(t.text(t.a), "a0\na3\n");
    assert_eq!(t.multi(), "A\nB\nb1\nb2\nmore\n");
}

#[test]
fn the_gaps_take_no_edits() {
    let mut t = two();
    let before = t.multi();
    t.keys("ggdd");
    assert_eq!(t.multi(), before, "a header is not deleted");
    assert!(t.ed.message.contains("excerpt"), "{}", t.ed.message);
    t.keys("x");
    assert_eq!(t.multi(), before);
    // `J` on an excerpt's last line would join it to the header after.
    t.keys("jjJ");
    assert_eq!(t.multi(), before);
    assert!(t.ed.message.contains("line break"), "{}", t.ed.message);
    // `<BS>` at an excerpt's start would join it to the header before.
    t.keys("ggji<BS><Esc>");
    assert_eq!(t.multi(), before);
    // A whole-buffer delete takes none of it.
    t.keys("ggdG");
    assert_eq!(t.multi(), before);
    assert_eq!(t.text(t.a), "a0\na1\na2\na3\n");
    // A multicursor edit with one caret on a header is refused whole.
    t.keys("gg");
    let v = t.v;
    t.ed.views[v].sels = kawoosh_editor::Selections {
        items: vec![
            kawoosh_editor::Selection::point(0),
            kawoosh_editor::Selection::point(2),
        ],
        primary: 0,
    };
    t.keys("iz<Esc>");
    assert_eq!(t.multi(), before);
}

#[test]
fn an_edit_elsewhere_is_in_the_excerpt() {
    let mut t = two();
    let va = t.view_on(t.a);
    // On a line the excerpt shows.
    t.keys_on(va, "jA+<Esc>");
    assert_eq!(t.multi(), "A\na1+\na2\nB\nb1\nb2\n");
    // Above it: the excerpt's lines move, its text does not.
    t.keys_on(va, "ggOtop<Esc>");
    assert_eq!(t.text(t.a), "top\na0\na1+\na2\na3\n");
    assert_eq!(t.multi(), "A\na1+\na2\nB\nb1\nb2\n");
    assert_eq!(t.ed.multi_lines(t.m, 1..2), vec![MultiLine::File(t.a, 2)]);
    // Joined to the line after its last: the excerpt takes that line in.
    t.keys_on(va, "ggjjjJ");
    assert_eq!(t.text(t.a), "top\na0\na1+\na2 a3\n");
    assert_eq!(t.multi(), "A\na1+\na2 a3\nB\nb1\nb2\n");
    // A plugin's edits, outside any command.
    assert!(t.ed.apply_edits(t.b, &[(0..2, "B0".into()), (3..5, "B1".into())]));
    assert_eq!(t.multi(), "A\na1+\na2 a3\nB\nB1\nb2\n");
    // The multibuffer's own caret rides along.
    t.keys("gg5j$");
    let head = t.ed.views[t.v].sels.primary().head;
    t.ed.apply_edits(t.b, &[(0..0, "zz".into())]);
    assert_eq!(t.ed.views[t.v].sels.primary().head, head);
}

#[test]
fn undo_steps_the_sources_back() {
    let mut t = two();
    // One change reaching both files.
    t.keys(":%s/1/X/g<CR>");
    assert_eq!(t.text(t.a), "a0\naX\na2\na3\n");
    assert_eq!(t.text(t.b), "b0\nbX\nb2");
    t.keys("u");
    assert_eq!(t.text(t.a), "a0\na1\na2\na3\n");
    assert_eq!(t.text(t.b), "b0\nb1\nb2");
    assert_eq!(t.multi(), "A\na1\na2\nB\nb1\nb2\n");
    assert!(!t.ed.buffers[t.m].modified, "back to what was saved");
    t.keys("<C-r>");
    assert_eq!(t.text(t.a), "a0\naX\na2\na3\n");
    assert_eq!(t.multi(), "A\naX\na2\nB\nbX\nb2\n");
    // An insert session is one change, however many keys.
    t.keys("ggjjofoo<CR>bar<Esc>");
    assert_eq!(t.text(t.a), "a0\naX\na2\nfoo\nbar\na3\n");
    t.keys("u");
    assert_eq!(t.text(t.a), "a0\naX\na2\na3\n");
    // The file's own pane: the change made through the multibuffer is
    // one state of its tree.
    let va = t.view_on(t.a);
    t.keys_on(va, "u");
    assert_eq!(t.text(t.a), "a0\na1\na2\na3\n");
    assert_eq!(t.multi(), "A\na1\na2\nB\nbX\nb2\n");
    // Edited since, a source is left as it is; the others step back.
    t.keys("u");
    assert!(t.ed.message.contains("a"), "{}", t.ed.message);
    assert_eq!(t.text(t.b), "b0\nb1\nb2");
}

#[test]
fn substitute_leaves_the_headers() {
    let mut ed = Editor::new();
    let a = ed.add_buffer(Buffer::new("a", "x foo\n"));
    let m = ed.open_multi(
        "s",
        vec![Part::Gap("foo.rs\n".into()), Part::Lines(a, 0..1)],
    );
    let v = ed.add_view(m);
    for k in kawoosh_editor::keymap::parse_notation(":%s/foo/bar/g<CR>") {
        ed.key(v, stroke_of(&k));
    }
    assert_eq!(ed.buffers[a].text(), "x bar\n");
    assert_eq!(ed.buffers[m].text(), "foo.rs\nx bar\n");
    assert!(
        ed.message.contains("outside the excerpts"),
        "{}",
        ed.message
    );
}

#[test]
fn two_excerpts_of_one_file_move_together() {
    let mut ed = Editor::new();
    let a = ed.add_buffer(Buffer::new("a", "l0\nl1\nl2\nl3\nl4\n"));
    let m = ed.open_multi(
        "s",
        vec![
            Part::Gap("a\n".into()),
            Part::Lines(a, 0..1),
            Part::Gap("⋯\n".into()),
            Part::Lines(a, 3..5),
        ],
    );
    let v = ed.add_view(m);
    let keys = |ed: &mut Editor, s: &str| {
        for k in kawoosh_editor::keymap::parse_notation(s) {
            ed.key(v, stroke_of(&k));
        }
    };
    assert_eq!(ed.buffers[m].text(), "a\nl0\n⋯\nl3\nl4\n");
    // Two lines put in the first excerpt: the second one's lines are
    // two further down in the file, and still its own.
    keys(&mut ed, "jox<CR>y<Esc>");
    assert_eq!(ed.buffers[a].text(), "l0\nx\ny\nl1\nl2\nl3\nl4\n");
    assert_eq!(ed.buffers[m].text(), "a\nl0\nx\ny\n⋯\nl3\nl4\n");
    keys(&mut ed, "gg6jA!<Esc>");
    assert_eq!(ed.buffers[a].text(), "l0\nx\ny\nl1\nl2\nl3\nl4!\n");
    assert_eq!(
        ed.multi_lines(m, 5..7),
        vec![MultiLine::File(a, 5), MultiLine::File(a, 6)]
    );
    // A `⋯` between two of one file's excerpts is no header.
    assert_eq!(ed.multi_lines(m, 0..1), vec![MultiLine::Header(a)]);
    assert_eq!(ed.multi_lines(m, 4..5), vec![MultiLine::Gap]);
}

#[test]
fn a_file_still_opening_is_filled_in_when_it_lands() {
    let mut ed = Editor::new();
    let path = std::path::Path::new("/nowhere/f.txt");
    let a = ed.add_buffer(Buffer::opening(path, 10));
    let m = ed.open_multi("s", vec![Part::Gap("f\n".into()), Part::Lines(a, 1..2)]);
    assert_eq!(ed.buffers[m].text(), "f\n");
    ed.buffers[a].attach(text_buffer::Buffer::with_text(b"zero\none\ntwo\n"));
    ed.sync_multis();
    assert_eq!(ed.buffers[m].text(), "f\none\n");
    let v = ed.add_view(m);
    for k in kawoosh_editor::keymap::parse_notation("jA!<Esc>") {
        ed.key(v, stroke_of(&k));
    }
    assert_eq!(ed.buffers[a].text(), "zero\none!\ntwo\n");
}

#[test]
fn write_writes_the_files_it_shows() {
    let dir = std::env::temp_dir().join(format!("kawoosh-multi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (pa, pb) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&pa, "one\ntwo\n").unwrap();
    std::fs::write(&pb, "three\n").unwrap();
    let mut ed = Editor::new();
    let a = ed.add_buffer(Buffer::from_file(&pa).unwrap());
    let b = ed.add_buffer(Buffer::from_file(&pb).unwrap());
    let m = ed.open_multi(
        "s",
        vec![
            Part::Gap("a\n".into()),
            Part::Lines(a, 1..2),
            Part::Gap("b\n".into()),
            Part::Lines(b, 0..1),
        ],
    );
    // Borrowed: not listed until a pane shows them or they are edited.
    assert!(!ed.listed_buffers().contains(&a));
    let v = ed.add_view(m);
    for k in kawoosh_editor::keymap::parse_notation("jA!<Esc>:w<CR>") {
        ed.key(v, stroke_of(&k));
    }
    assert_eq!(std::fs::read_to_string(&pa).unwrap(), "one\ntwo!\n");
    assert_eq!(std::fs::read_to_string(&pb).unwrap(), "three\n");
    assert!(ed.listed_buffers().contains(&a), "edited, so listed");
    assert!(!ed.buffers[m].modified);
    assert!(ed.message.contains("1 file written"), "{}", ed.message);
    // The multibuffer gone: `b`, borrowed and untouched, is released.
    ed.remove_buffer(m);
    assert_eq!(ed.take_released(), vec![b]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A list made again (docs/design/lists.md Decision 5): the caret stays
/// on its file's place, and what was changed through the list is still
/// undone by `u`.
#[test]
fn made_again_the_caret_and_the_undo_stay() {
    let mut t = two();
    // On `b1`, and a change made through the multibuffer.
    t.keys("4j");
    assert_eq!(
        t.ed.multi_at(t.m, t.ed.views[t.v].sels.primary().head),
        Some((t.b, 3))
    );
    t.keys("xu<C-r>");
    assert_eq!(t.text(t.b), "b0\n1\nb2");
    // Made again with `a`'s excerpt gone and a header of another size.
    t.ed.fill_multi(
        t.m,
        vec![Part::Gap("the b file\n".into()), Part::Lines(t.b, 0..3)],
    );
    assert_eq!(t.multi(), "the b file\nb0\n1\nb2\n");
    let head = t.ed.views[t.v].sels.primary().head;
    assert_eq!(
        t.ed.multi_at(t.m, head),
        Some((t.b, 3)),
        "on the same place"
    );
    assert_eq!(head, t.ed.multi_offset(t.m, t.b, 3).unwrap());
    t.keys("u");
    assert_eq!(
        t.text(t.b),
        "b0\nb1\nb2",
        "undone through the list made again"
    );
    // A place no excerpt shows any more: the top.
    t.ed.fill_multi(t.m, vec![Part::Lines(t.a, 0..1)]);
    assert_eq!(t.ed.views[t.v].sels.primary().head, 0);
    assert_eq!(t.ed.multi_offset(t.m, t.b, 3), None);
}

/// A gap in a colour: where it is in the text, found again after an
/// edit in an excerpt before it moved it.
#[test]
fn painted_gaps_are_found_where_they_are() {
    let mut ed = Editor::new();
    let a = ed.add_buffer(Buffer::new("a", "a0\na1\na2\n"));
    let m = ed.open_multi(
        "list",
        vec![
            Part::Gap("A\n".into()),
            Part::Lines(a, 0..1),
            Part::Painted("error: boom\n".into(), "error".into()),
            Part::Lines(a, 1..2),
            Part::Painted("the end\n".into(), "dim".into()),
        ],
    );
    assert_eq!(ed.buffers[m].text(), "A\na0\nerror: boom\na1\nthe end\n");
    let text = ed.buffers[m].text();
    let spans: Vec<(String, String)> = ed
        .multi_paints(m)
        .into_iter()
        .map(|(r, c)| (text[r].to_string(), c.to_string()))
        .collect();
    assert_eq!(
        spans,
        [
            ("error: boom\n".to_string(), "error".to_string()),
            ("the end\n".to_string(), "dim".to_string())
        ]
    );
    // Typed into the first excerpt: the paint moves with its gap.
    let v = ed.add_view(m);
    for k in ["j", "A", "x", "x"] {
        let mut st = KeyStroke::plain(k);
        st.text = Some(k.to_string());
        ed.key(v, st);
    }
    ed.sync_multis();
    assert_eq!(ed.buffers[a].text(), "a0xx\na1\na2\n");
    let text = ed.buffers[m].text();
    let (r, _) = ed.multi_paints(m)[0].clone();
    assert_eq!(&text[r], "error: boom\n");
}

/// A source's layer as the multibuffer shows it: each run where its
/// excerpt puts it.
#[test]
fn a_sources_runs_are_found_in_its_excerpts() {
    let mut t = two();
    let b = &mut t.ed.buffers[t.b];
    let v = b.version();
    b.apply(kawoosh_doc::Update {
        layer: "places",
        version: v,
        span: 0..b.len(),
        runs: vec![
            kawoosh_doc::Run {
                range: 0..2,
                style: 0,
                tag: 0,
            },
            kawoosh_doc::Run {
                range: 4..5,
                style: 0,
                tag: 1,
            },
        ],
    })
    .unwrap();
    // `b0` is not shown; `b1`'s `1` is, at the multibuffer's 11.
    let runs = t.ed.multi_runs(t.m, "places");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, 11..12);
    assert_eq!(runs[0].1, t.b);
    assert_eq!(&t.multi()[11..12], "1");
}

/// A file of `n` lines `c0`…, and a multibuffer of `parts` over it.
fn long(n: usize, parts: impl Fn(BufferId) -> Vec<Part>) -> T {
    let mut ed = Editor::new();
    let text: String = (0..n).map(|i| format!("c{i}\n")).collect();
    let a = ed.add_buffer(Buffer::new("c", &text));
    let b = ed.add_buffer(Buffer::new("b", "b0\nb1\nb2"));
    let m = ed.open_multi("search", parts(a));
    let v = ed.add_view(m);
    T { ed, v, m, a, b }
}

/// `c5 c6 ⋯ c12 c13` under a header.
fn split_file() -> T {
    long(20, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 5..7),
            Part::Gap("⋯\n".into()),
            Part::Lines(c, 12..14),
        ]
    })
}

fn lines(from: usize, to: usize) -> String {
    (from..to).map(|i| format!("c{i}\n")).collect()
}

/// Growing an excerpt (search.md Decision 13): `zk` `zj` show more of
/// its file above and below, COUNT lines, and an excerpt that meets the
/// next of its file is one with it, the `⋯` gone.
#[test]
fn an_excerpt_grows_above_and_below() {
    let mut t = split_file();
    assert_eq!(t.multi(), "C\nc5\nc6\n⋯\nc12\nc13\n");
    t.keys("j2zk");
    assert_eq!(t.multi(), format!("C\n{}⋯\n{}", lines(3, 7), lines(12, 14)));
    assert_eq!(t.ed.message, "2 more lines");
    // The caret stays on its line of the file.
    let head = t.ed.views[t.v].sels.primary().head;
    let c5 = t.ed.buffers[t.a].line_start(5);
    assert_eq!(t.ed.multi_at(t.m, head), Some((t.a, c5)));
    // The gutter numbers the new lines as the file's.
    assert_eq!(
        t.ed.multi_lines(t.m, 1..3),
        vec![MultiLine::File(t.a, 3), MultiLine::File(t.a, 4)]
    );
    t.keys("2zj");
    assert_eq!(t.multi(), format!("C\n{}⋯\n{}", lines(3, 9), lines(12, 14)));
    // `multi.expand`'s 5 reach the next excerpt's first line: one
    // excerpt, the `⋯` gone.
    t.keys("zj");
    assert_eq!(t.multi(), format!("C\n{}", lines(3, 14)));
    assert_eq!(t.ed.message, "3 more lines");
    // To the file's start, and no further.
    t.keys("zk");
    assert_eq!(t.multi(), format!("C\n{}", lines(0, 14)));
    t.keys("zk");
    assert!(t.ed.message.contains("start"), "{}", t.ed.message);
    // To its end, from the command line too.
    let v = t.v;
    t.ed.execute(v, "multi more below 100");
    assert_eq!(t.multi(), format!("C\n{}", lines(0, 20)));
    t.keys("zj");
    assert!(t.ed.message.contains("end"), "{}", t.ed.message);
    // No lines asked for is not the file's end.
    t.ed.execute(v, "multi more above 0");
    assert_eq!(t.ed.message, "multi more: a number of lines, 1 or more");
    assert_eq!(t.text(t.a), lines(0, 20), "the file is not touched");
    assert!(!t.ed.buffers[t.a].modified);
}

/// The lines a growth brought in are the excerpt's like any other: an
/// edit there is in the file, and the file's is in them.
#[test]
fn grown_lines_are_mirrored() {
    let mut t = split_file();
    t.keys("jjzj");
    // c7 c8 c9 c10 c11 came in, and met c12: one excerpt.
    assert_eq!(t.multi(), format!("C\n{}", lines(5, 14)));
    // On c9, a line that came in.
    t.keys("gg5jA!<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(9), "c9!");
    // And c12, which was the other excerpt's.
    t.keys("3jA?<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(12), "c12?");
    // `u` in the multibuffer steps the file back; the growth stays.
    t.keys("u");
    assert_eq!(t.ed.buffers[t.a].line_text(12), "c12");
    assert_eq!(
        t.multi(),
        format!("C\n{}", lines(5, 14)).replace("c9\n", "c9!\n")
    );
    // An edit in the file is in the grown lines.
    let va = t.view_on(t.a);
    t.keys_on(va, "8GA+<Esc>");
    assert!(t.multi().starts_with("C\nc5\nc6\nc7+\n"), "{}", t.multi());
}

/// On a `⋯`, `zo` (and a click there, the shell's) grows the excerpts on
/// either side toward it; in an excerpt, `zo` and `<S-CR>` (Zed's) grow
/// it both ways.
#[test]
fn on_the_dots_both_sides_grow_toward_them() {
    let mut t = split_file();
    let dots = t.multi().find('⋯').unwrap();
    assert!(t.ed.multi_elided(t.m, dots));
    assert!(!t.ed.multi_elided(t.m, 0), "a header is not");
    assert!(!t.ed.multi_elided(t.m, 3), "nor a file's line");
    t.keys("3j2zo");
    assert_eq!(t.multi(), format!("C\n{}⋯\n{}", lines(5, 9), lines(10, 14)));
    assert_eq!(t.ed.message, "4 more lines");
    // On c10: 5 below, and up only as far as c9, where it meets the
    // excerpt before.
    t.keys("gg6j<S-CR>");
    assert_eq!(t.multi(), format!("C\n{}", lines(5, 19)));
    assert_eq!(t.ed.message, "6 more lines");
    assert!(!t.ed.multi_elided(t.m, dots));
}

/// A last line with no newline: grown to, it gets the multibuffer's
/// own, which is not written back; and a growth stops at its file.
#[test]
fn growth_stops_at_the_file() {
    let mut t = two();
    // `a`'s excerpt is a1 a2, the header `B` after it.
    t.keys("jzj");
    assert_eq!(t.multi(), "A\na1\na2\na3\nB\nb1\nb2\n");
    t.keys("zj");
    assert!(t.ed.message.contains("end"), "{}", t.ed.message);
    t.keys("zk");
    assert_eq!(t.multi(), "A\na0\na1\na2\na3\nB\nb1\nb2\n");
    let mut t = long(3, |_| Vec::new());
    let b = t.b;
    t.m =
        t.ed.open_multi("bare", vec![Part::Gap("B\n".into()), Part::Lines(b, 0..1)]);
    t.v = t.ed.add_view(t.m);
    t.keys("jzj");
    assert_eq!(t.multi(), "B\nb0\nb1\nb2\n");
    t.keys("jjA?<Esc>");
    assert_eq!(t.text(b), "b0\nb1\nb2?", "still bare");
    assert_eq!(t.multi(), "B\nb0\nb1\nb2?\n");
}

/// A diagnostic's message under its line cuts its run in two; the run
/// grows as one, and a gap the caller painted is kept when an excerpt
/// meets the next across it.
#[test]
fn a_run_cut_by_a_note_grows_as_one() {
    let mut t = long(20, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 3..6),
            Part::Painted("  error: boom\n".into(), "error".into()),
            Part::Lines(c, 6..8),
            Part::Gap("⋯\n".into()),
            Part::Lines(c, 15..16),
            Part::Painted("  note\n".into(), "info".into()),
            Part::Lines(c, 18..19),
        ]
    });
    // On c6, under the message: above is the run's first excerpt's.
    t.keys("5j2zk");
    assert_eq!(
        t.multi(),
        format!(
            "C\n{}  error: boom\n{}⋯\nc15\n  note\nc18\n",
            lines(1, 6),
            lines(6, 8)
        )
    );
    // Below is the run's last's: it meets c15 across the `⋯`, joined.
    t.keys("10zj");
    assert_eq!(
        t.multi(),
        format!(
            "C\n{}  error: boom\n{}  note\nc18\n",
            lines(1, 6),
            lines(6, 16)
        )
    );
    // Across the painted note: the two touch, the note kept.
    t.keys("G");
    let note = t.multi().find("  note").unwrap();
    assert!(!t.ed.multi_elided(t.m, note), "a note is not `⋯`");
    t.keys("gg16jzj");
    assert_eq!(
        t.multi(),
        format!(
            "C\n{}  error: boom\n{}  note\nc18\n",
            lines(1, 6),
            lines(6, 18)
        )
    );
    // The run now reaches c18: the whole of it grows to the file's end.
    t.keys("zj");
    assert!(t.multi().ends_with("  note\nc18\nc19\n"), "{}", t.multi());
}

/// `zo` on the `⋯` after a run cut by a note: the two sides meet.
#[test]
fn the_dots_after_a_note_close() {
    let mut t = long(30, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 2..5),
            Part::Painted("  error: boom\n".into(), "error".into()),
            Part::Lines(c, 5..7),
            Part::Gap("⋯\n".into()),
            Part::Lines(c, 17..22),
        ]
    });
    t.keys("7jzo");
    assert_eq!(
        t.multi(),
        format!("C\n{}  error: boom\n{}", lines(2, 5), lines(5, 22))
    );
    // Grown up to the excerpt over a note: they touch, the note kept.
    let mut t = long(30, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 2..4),
            Part::Painted("  note\n".into(), "info".into()),
            Part::Lines(c, 8..10),
        ]
    });
    t.keys("4jzk");
    assert_eq!(
        t.multi(),
        format!("C\n{}  note\n{}", lines(2, 4), lines(4, 10))
    );
    assert_eq!(t.ed.message, "4 more lines");
    // One run now: `zk` from its foot grows its head.
    t.keys("Gkzk");
    assert_eq!(
        t.multi(),
        format!("C\n{}  note\n{}", lines(0, 4), lines(4, 10))
    );
}

/// A `⋯` after a note — a list with no context, the note ending its
/// place's excerpt — is a `⋯` still: clicked it grows, and when the two
/// sides meet it goes, the note kept.
#[test]
fn the_dots_after_a_note_are_dots() {
    let mut t = long(12, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 3..4),
            Part::Painted("  error: boom\n".into(), "error".into()),
            Part::Gap("⋯\n".into()),
            Part::Lines(c, 9..10),
        ]
    });
    assert_eq!(t.multi(), "C\nc3\n  error: boom\n⋯\nc9\n");
    let dots = t.multi().find('⋯').unwrap();
    let note = t.multi().find("  error").unwrap();
    assert!(t.ed.multi_elided(t.m, dots));
    assert!(!t.ed.multi_elided(t.m, note), "the note is not `⋯`");
    t.keys("3j2zo");
    assert_eq!(
        t.multi(),
        format!("C\n{}  error: boom\n⋯\n{}", lines(3, 6), lines(7, 10))
    );
    let dots = t.multi().find('⋯').unwrap();
    assert!(t.ed.multi_elided(t.m, dots));
    // The sides meet: the `⋯` goes, the note stays where it was.
    t.keys("gg5jzo");
    assert_eq!(
        t.multi(),
        format!("C\n{}  error: boom\n{}", lines(3, 7), lines(7, 10))
    );
    assert!(!t.multi().contains('⋯'));
    // Its colour still on it.
    let note = t.multi().find("  error").unwrap();
    assert_eq!(
        t.ed.multi_paints(t.m),
        vec![(note..note + "  error: boom\n".len(), "error")]
    );
    // And the two a run: each a file's lines, the edits theirs.
    t.keys("GkA!<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(9), "c9!");
    t.keys("gg4jA?<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(6), "c6?");
}

/// `c3 c4 c5`, a note, `c6 c7`: two excerpts that touch across it.
fn noted() -> T {
    long(12, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 3..6),
            Part::Painted("  error: boom\n".into(), "error".into()),
            Part::Lines(c, 6..8),
        ]
    })
}

impl T {
    /// What the multibuffer's lines are, from its first: the empty one
    /// after its last line break left out.
    fn gutter(&self) -> Vec<MultiLine> {
        let n = self.ed.buffers[self.m].line_count() - 1;
        self.ed.multi_lines(self.m, 0..n)
    }
}

/// A line added after the last of an excerpt that touches the next
/// across a note is the first's: the second keeps its lines, its
/// numbers and its offsets, and the next edit there is its own.
#[test]
fn a_line_added_at_a_touching_excerpts_end_is_its_own() {
    use MultiLine::{File, Gap, Header};
    let mut t = noted();
    // `o` on c5, the first excerpt's last line.
    t.keys("3jonew<Esc>");
    assert_eq!(t.text(t.a), format!("{}new\n{}", lines(0, 6), lines(6, 12)));
    assert_eq!(
        t.multi(),
        format!("C\n{}new\n  error: boom\n{}", lines(3, 6), lines(6, 8))
    );
    let a = t.a;
    assert_eq!(
        t.gutter(),
        vec![
            Header(a),
            File(a, 3),
            File(a, 4),
            File(a, 5),
            File(a, 6),
            Gap,
            File(a, 7),
            File(a, 8),
        ]
    );
    // The caret on c6 is on c6 in the file.
    t.keys("2j0");
    let head = t.ed.views[t.v].sels.primary().head;
    let c6 = t.ed.buffers[t.a].line_start(7);
    assert_eq!(t.ed.multi_at(t.m, head), Some((t.a, c6)));
    // An edit there is c6's, the new line left in the file and the note
    // left a note.
    t.keys("A!<Esc>");
    assert_eq!(
        t.text(t.a),
        format!("{}new\nc6!\n{}", lines(0, 6), lines(7, 12))
    );
    assert_eq!(
        t.multi(),
        format!("C\n{}new\n  error: boom\nc6!\nc7\n", lines(3, 6))
    );
    // `u` and `<C-r>` step the file through both, the excerpts with it.
    t.keys("uu");
    assert_eq!(t.text(t.a), lines(0, 12));
    assert_eq!(
        t.multi(),
        format!("C\n{}  error: boom\n{}", lines(3, 6), lines(6, 8))
    );
    t.keys("<C-r>");
    assert_eq!(t.text(t.a), format!("{}new\n{}", lines(0, 6), lines(6, 12)));
    t.keys("gg6jA?<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(7), "c6?", "{}", t.multi());
}

/// The same through a replace that adds a line after one: `c5` → `c5`
/// and a new line, at the end of an excerpt touching the next.
#[test]
fn a_replace_that_adds_a_line_keeps_the_next_excerpt() {
    use kawoosh_editor::replace::{Find, Replace};
    let mut t = noted();
    let (m, v) = (t.m, t.v);
    let done = t.ed.multi_replace(
        m,
        v,
        &Replace {
            find: Find {
                pattern: "c5".into(),
                regex: true,
                ..Default::default()
            },
            with: r"$0\nnew".into(),
            ..Default::default()
        },
    );
    assert_eq!(done.map(|d| d.matches), Some(1));
    assert_eq!(t.text(t.a), format!("{}new\n{}", lines(0, 6), lines(6, 12)));
    assert_eq!(
        t.multi(),
        format!("C\n{}new\n  error: boom\n{}", lines(3, 6), lines(6, 8))
    );
    assert_eq!(t.gutter()[6], MultiLine::File(t.a, 7));
    // The next edit in the second excerpt is its own.
    t.keys("gg6jdd");
    assert_eq!(t.text(t.a), format!("{}new\n{}", lines(0, 6), lines(7, 12)));
    assert_eq!(
        t.multi(),
        format!("C\n{}new\n  error: boom\nc7\n", lines(3, 6))
    );
}

/// Grown to touch the excerpt after a note, then a line added at its
/// end: the line is the grown excerpt's.
#[test]
fn grown_to_touch_then_a_line_added() {
    let mut t = long(20, |c| {
        vec![
            Part::Gap("C\n".into()),
            Part::Lines(c, 2..4),
            Part::Painted("  note\n".into(), "info".into()),
            Part::Lines(c, 6..8),
        ]
    });
    t.keys("2jzj");
    assert_eq!(
        t.multi(),
        format!("C\n{}  note\n{}", lines(2, 6), lines(6, 8))
    );
    t.keys("gg4jonew<Esc>");
    assert_eq!(
        t.multi(),
        format!("C\n{}new\n  note\n{}", lines(2, 6), lines(6, 8))
    );
    t.keys("jjA!<Esc>");
    assert_eq!(t.ed.buffers[t.a].line_text(7), "c6!");
    assert_eq!(t.ed.buffers[t.a].line_text(6), "new");
}

#[test]
fn excerpt_undo_keeps_the_source_views_current_selection() {
    let mut t = two();
    let source = t.view_on(t.a);
    t.keys("ggjiZ<Esc>");
    t.keys_on(source, "gg3j0viw");
    t.keys("u");
    assert_eq!(t.ed.selection_ranges(source), vec![9..11]);
    t.keys_on(source, "d");
    assert_eq!(t.text(t.a), "a0\na1\na2\n\n");
}

#[test]
fn excerpt_undo_disarms_a_sibling_with_a_deleted_visual_selection() {
    for (addition, select) in [("XYZ", "ggj0v2l"), ("a1", "ggj0vl")] {
        let mut t = two();
        let other = t.view_on(t.m);
        let original = t.text(t.a);
        t.keys(&format!("ggji{addition}<Esc>"));
        t.keys_on(other, select);
        t.keys("u");
        assert_eq!(t.ed.mode(other), kawoosh_editor::Mode::Normal);
        t.keys_on(other, "d");
        assert_eq!(t.text(t.a), original);
    }
}

#[test]
fn forward_delete_disarms_only_overlapping_sibling_selections() {
    let mut t = two();
    let id = t.ed.add_buffer(Buffer::new("t", "fooTAIL"));
    let writer = t.view_on(id);
    let hit = t.view_on(id);
    let safe = t.view_on(id);
    t.keys_on(hit, "vll");
    t.keys_on(safe, "3lvll");
    t.keys_on(writer, "3x");
    assert_eq!(t.ed.mode(hit), kawoosh_editor::Mode::Normal);
    t.keys_on(hit, "d");
    assert_eq!(t.text(id), "TAIL");
    assert_eq!(t.ed.mode(safe), kawoosh_editor::Mode::Visual);
    t.keys_on(safe, "d");
    assert_eq!(t.text(id), "L");
}

#[test]
fn empty_edits_inside_a_sibling_selection_are_inert() {
    let mut t = two();
    let id = t.ed.add_buffer(Buffer::new("t", "abcXYZ"));
    let selected = t.view_on(id);
    let active = t.view_on(id);
    t.keys_on(selected, "vll");
    t.keys_on(active, "l");
    assert!(t.ed.apply_edits(id, &[(1..1, String::new()), (6..6, "!".into())]));
    assert_eq!(t.ed.mode(selected), kawoosh_editor::Mode::Visual);
    t.keys_on(selected, "d");
    assert_eq!(t.text(id), "XYZ!");
}

#[test]
fn ambiguous_excerpt_paste_cannot_arm_source_undo_or_its_draft() {
    let mut t = two();
    let source = t.view_on(t.a);
    let original = t.text(t.a);
    t.keys("ggji");
    t.ed.paste_text(t.v, "a1");
    let (draft, at) = t.ed.history_states(t.a);
    assert!(draft[at].edits.is_none());
    t.keys("<Esc>");
    t.keys_on(source, "ggj0vl");
    t.keys("u");
    assert_eq!(t.ed.mode(source), kawoosh_editor::Mode::Normal);
    t.keys_on(source, "d");
    assert_eq!(t.text(t.a), original);
}

#[test]
fn line_aligned_excerpt_deletion_cannot_invent_a_surviving_selection() {
    let mut t = two();
    let source = t.view_on(t.a);
    t.keys_on(source, "gg2j0vl");
    t.keys("ggj0lvjhd");
    assert_eq!(t.text(t.a), "a0\na2\na3\n");
    assert_eq!(t.ed.mode(source), kawoosh_editor::Mode::Normal);
}

#[test]
fn external_edits_disarm_the_last_keyed_view_too() {
    let mut t = two();
    let id = t.ed.add_buffer(Buffer::new("t", "fooTAIL"));
    let v = t.view_on(id);
    t.keys_on(v, "vll");
    t.ed.apply_edits(id, &[(0..3, String::new())]);
    assert_eq!(t.ed.mode(v), kawoosh_editor::Mode::Normal);
    t.keys_on(v, "d");
    assert_eq!(t.text(id), "TAIL");
}

#[test]
fn a_put_across_a_header_leaves_the_clipboard_and_selections_intact() {
    let mut t = two();
    t.ed.adopt_clipboard("new");
    t.keys("gg<C-j>V");
    let before = t.ed.views[t.v].sels.clone();
    t.ed.take_effects();
    t.keys("p");
    assert_eq!(t.ed.memory.head().unwrap().text, "new");
    assert_eq!(t.ed.views[t.v].sels, before);
    assert!(
        !t.ed
            .take_effects()
            .iter()
            .any(|e| matches!(e, kawoosh_editor::Effect::SetClipboard(_)))
    );
}

#[test]
fn cycling_an_identical_excerpt_put_does_not_undo_the_previous_file() {
    let mut t = two();
    t.keys("gg4jA!<Esc>");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("a1");
    t.keys("ggjVP[p");
    assert_eq!(t.text(t.a), "a0\nold\na2\na3\n");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
    t.keys("u");
    assert_eq!(t.text(t.a), "a0\na1\na2\na3\n");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
}

#[test]
fn refused_history_walk_keeps_the_original_put_and_undo() {
    let mut t = two();
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new\n");
    t.keys("ggp");
    let after = t.multi();
    assert!(after.contains("new\n"));
    t.keys("[p");
    assert_eq!(t.multi(), after);
    assert_eq!(t.ed.memory.head().unwrap().text, "new\n");
    assert!(!t.ed.message.starts_with("put 2"));
    t.keys("u");
    assert_eq!(t.text(t.a), "a0\na1\na2\na3\n");
}

#[test]
fn history_cycling_cannot_undo_a_now_read_only_source() {
    let mut t = two();
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys("ggjVP");
    let after = t.text(t.a);
    t.ed.buffers[t.a].read_only = true;
    t.keys("[p");
    assert_eq!(t.text(t.a), after);
    assert_eq!(t.ed.memory.head().unwrap().text, "new");
}

#[test]
fn history_cycling_leaves_an_open_source_insert_alone() {
    let mut t = two();
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys("ggjp");
    let source = t.view_on(t.a);
    t.keys_on(source, "iX");
    let after = t.text(t.a);
    assert!(after.starts_with("Xa0") && after.contains("new"));
    t.keys("[p");
    assert_eq!(t.text(t.a), after);
    assert_eq!(t.ed.memory.head().unwrap().text, "new");
}

#[test]
fn a_source_already_in_insert_cannot_redirect_excerpt_undo() {
    let mut t = two();
    t.keys("gg4jA!<Esc>");
    let source = t.view_on(t.a);
    t.keys_on(source, "iX");
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys("ggjVP[p");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
    assert_eq!(t.text(t.a), "Xa0\nold\na2\na3\n");
    t.keys("u");
    assert_eq!(t.text(t.a), "Xa0\na1\na2\na3\n");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
}

#[test]
fn a_direct_source_edit_outside_an_excerpt_ends_put_cycling() {
    let mut t = two();
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys("ggjp");
    t.ed.buffers[t.a].replace(0..0, "X");
    t.ed.sync_multis();
    let after = t.text(t.a);
    t.keys("[p");
    assert_eq!(t.text(t.a), after);
    assert_eq!(t.ed.memory.head().unwrap().text, "new");
}

#[test]
fn excerpt_undo_and_redo_leave_direct_source_edits_intact() {
    for redo in [false, true] {
        let mut t = two();
        t.ed.adopt_clipboard("old");
        t.ed.adopt_clipboard("new");
        t.keys("ggjp");
        if redo {
            t.keys("u");
        }
        t.ed.buffers[t.a].replace(0..0, "X");
        t.ed.sync_multis();
        let after = t.text(t.a);
        t.keys(if redo { "<C-r>" } else { "[pu" });
        assert_eq!(t.text(t.a), after);
        assert!(t.ed.message.contains("changed since"));
    }
}

#[test]
fn pruning_source_history_does_not_hide_the_excerpt_put() {
    let mut t = two();
    for i in 0..999 {
        let text = if i % 2 == 0 { "X" } else { "a" };
        assert!(t.ed.apply_edits(t.a, &[(0..1, text.to_owned())]));
    }
    t.keys("gg4jA!<Esc>");
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys("ggjVP[p");
    assert_eq!(t.text(t.b), "b0\nb1!\nb2");
    assert_eq!(t.text(t.a), "X0\nold\na2\na3\n");
    t.keys("u");
    assert_eq!(t.text(t.a), "X0\na1\na2\na3\n");
}
#[test]
fn resumed_source_insert_after_excerpt_is_one_undo() {
    let mut t = two();
    let source = t.view_on(t.a);
    t.keys_on(source, "iX");
    t.keys("ggjA!<Esc>");
    t.keys_on(source, "YZ<Esc>u");
    assert_eq!(t.text(t.a), "Xa0\na1!\na2\na3\n");
}
#[test]
fn interleaved_results_panes_keep_their_own_undo_transactions() {
    let mut t = two();
    let other = t.ed.open_multi("more", vec![Part::Lines(t.a, 2..3)]);
    let v2 = t.ed.add_view(other);
    t.keys("gg4jA!<Esc>ggjiX");
    t.keys_on(v2, "iY<Esc>");
    t.keys("Z<Esc>");
    let before = t.text(t.a);
    t.keys("u");
    assert_eq!(
        (t.text(t.b), t.text(t.a), before),
        (
            "b0\nb1!\nb2".to_string(),
            "a0\nXa1\nYa2\na3\n".to_string(),
            "a0\nXZa1\nYa2\na3\n".to_string()
        )
    );
}
#[test]
fn cycling_a_visual_put_preserves_sibling_typing() {
    let mut t = two();
    let source = t.view_on(t.a);
    let peer = t.view_on(t.a);
    t.keys_on(peer, "jV");
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys_on(source, "iX");
    t.keys_on(peer, "P[p");
    assert_eq!(t.text(t.a), "Xa0\nold\na2\na3\n");
}

#[test]
fn cycling_a_menu_paste_preserves_sibling_typing() {
    let mut t = two();
    let source = t.view_on(t.a);
    let peer = t.view_on(t.a);
    t.keys_on(peer, "jV");
    t.ed.adopt_clipboard("old");
    t.ed.adopt_clipboard("new");
    t.keys_on(source, "iX");
    t.ed.paste_text(peer, "new");
    t.keys_on(peer, "[p");
    assert_eq!(t.text(t.a), "Xa0\nold\na2\na3\n");
}

#[test]
fn two_dirty_results_publish_before_either_finishes_refreshing() {
    let mut t = two();
    let other = t.ed.open_multi(
        "other",
        vec![
            Part::Gap("A\n".into()),
            Part::Lines(t.a, 1..3),
            Part::Gap("B\n".into()),
            Part::Lines(t.b, 1..3),
        ],
    );
    t.ed.buffers[t.m].replace(2..3, "X");
    t.ed.buffers[other].replace(10..11, "Y");
    t.ed.sync_multis();
    assert_eq!(t.multi(), t.text(other));
    assert!(t.multi().contains("X1") && t.multi().contains("Y1"));
}

#[test]
fn repeat_uses_only_the_text_typed_since_resuming_a_split() {
    let mut t = two();
    let a = t.view_on(t.a);
    let b = t.view_on(t.b);
    t.keys_on(a, "iX");
    t.keys_on(b, "iY<Esc>.");
    assert_eq!(t.text(t.b), "YYb0\nb1\nb2");
    t.keys_on(a, "Z<Esc>.");
    assert_eq!(t.text(t.a), "XZZa0\na1\na2\na3\n");
}
