use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use text_buffer::Buffer;

fn bench_lookup(c: &mut Criterion) {
    // A Rust file with varied line lengths, before and after scattered edits.
    let source = include_bytes!("../src/literal_index.rs").repeat(32);
    let original = Buffer::from_bytes(source);
    let mut edited = original.clone();
    for line in (0..original.line_count()).step_by(20).rev() {
        edited.insert(original.get_line_range(line).unwrap().start, b"    ");
    }

    for (name, buffer) in [("original", original), ("edited", edited)] {
        let mut group = c.benchmark_group(name);
        let offsets: Vec<_> = (0..buffer.line_count())
            .map(|line| buffer.get_line_range(line).unwrap().start)
            .collect();
        group.bench_function("byte_at", |b| {
            b.iter(|| {
                for &offset in &offsets {
                    black_box(buffer.byte_at(offset));
                }
            });
        });
        group.bench_function("line_of_offset", |b| {
            b.iter(|| {
                for &offset in &offsets {
                    black_box(buffer.line_of_offset(offset));
                }
            });
        });
        group.bench_function("get_line_range", |b| {
            b.iter(|| {
                for line in 0..buffer.line_count() {
                    black_box(buffer.get_line_range(line));
                }
            });
        });
        group.finish();
    }
}

criterion_group!(benches, bench_lookup);
criterion_main!(benches);
