//! Warm-cache save latency. Run with `cargo test -p kawoosh-editor --test publication_cost -- --ignored --nocapture`.
use kawoosh_doc::Buffer;
use kawoosh_editor::Editor;
use std::time::Instant;

#[test]
#[ignore = "manual disk benchmark"]
fn publication_cost() {
    let dir = std::env::temp_dir().join(format!("kawoosh-cost-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("target");
    for kib in [4, 1024, 65536] {
        let mut ed = Editor::new();
        ed.background_writes = true;
        std::fs::write(&path, vec![b'x'; kib * 1024]).unwrap();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        let text = ed.buffers[id].text_root();
        for force in [false, true] {
            for i in 0..7 {
                let start = Instant::now();
                let target = ed.plan_write(id, path.clone(), force).unwrap();
                let planned = start.elapsed();
                target.save_snapshot(&text, false).unwrap();
                let saved = start.elapsed();
                ed.commit_write(&target, text.clone(), kawoosh_doc::Stamp::of(&path))
                    .unwrap();
                if i > 0 {
                    println!(
                        "sample {kib} {force} {} {}",
                        planned.as_nanos(),
                        saved.as_nanos()
                    );
                }
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
