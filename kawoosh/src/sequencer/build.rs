//! Split a visual range into editable, inclusive selections. Empty CSV
//! fields still occupy a column, but cannot be represented in Visual mode.
use std::ops::Range;
use std::time::{Duration, Instant};

use kawoosh_doc::Buffer;
use kawoosh_editor::{Selection, Selections};
use regex::RegexBuilder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Existing,
    Choose,
    Words,
    Numbers,
    Lines,
    Csv,
    Pattern,
    Prompt,
}

pub(super) struct Pieces {
    pub selections: Selections,
    // One-based column for each nonempty CSV field, in document order.
    pub columns: Vec<usize>,
    pub column_count: usize,
}

pub(super) fn build(
    b: &Buffer,
    range: Range<usize>,
    source: Source,
    custom: &str,
) -> Result<Pieces, &'static str> {
    if range.len() > 2 * 1024 * 1024 {
        return Err("Select a smaller range (2 MiB max)");
    }
    let text = b.slice(range.clone());
    if source == Source::Csv
        && (range.start != b.line_start(b.line_of(range.start))
            || range.end < b.line_range(b.line_of(range.end)).end
                && range.end != b.line_start(b.line_of(range.end)))
    {
        return Err("Select complete CSV rows");
    }
    // A physical line may begin inside a quoted record. Escaped
    // quotes occur in pairs, so parity determines whether we are inside.
    // Scan borrowed chunks to avoid copying the prefix of a mapped file.
    let start_time = Instant::now();
    let budget = Duration::from_millis(75);
    if source == Source::Csv {
        let mut inside = false;
        for start in (0..range.start).step_by(65536) {
            b.visit_range(start..(start + 65536).min(range.start), |chunk| {
                inside ^= chunk.iter().filter(|&&c| c == b'"').count() % 2 != 0;
            });
            if start_time.elapsed() > budget {
                return Err("Could not verify CSV row boundary");
            }
        }
        if inside {
            return Err("Select complete CSV rows");
        }
    }
    let mut items = Vec::new();
    let mut columns = Vec::new();
    let mut column_count = 0;
    let mut add = |r: Range<usize>, column: usize| {
        column_count = column_count.max(column);
        if r.is_empty() {
            return Ok(());
        }
        if items.len() >= 10000 {
            return Err("Over 10,000 matches · narrow the selection");
        }
        let start = range.start + r.start;
        let end = range.start + r.end;
        // A split inside a grapheme must not select the delimiter as well.
        if b.floor_char(start) != start || b.floor_char(end) != end {
            return Err("Match splits a character");
        }
        items.push(Selection::new(start, b.prev_char(end)));
        if source == Source::Csv {
            columns.push(column);
        }
        Ok(())
    };
    if source == Source::Csv {
        let bom = if range.start == 0 && text.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        csv(&text[bom..], &mut |r, c| add(r.start + bom..r.end + bom, c))?;
    } else {
        let pattern = match source {
            Source::Pattern if custom.is_empty() => return Err("Enter a pattern"),
            Source::Pattern => custom,
            Source::Words => r"\w+",
            Source::Numbers => r"[+-]?(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?",
            Source::Lines => r"[^\r\n]+",
            _ => unreachable!(),
        };
        let regex = RegexBuilder::new(pattern)
            .case_insensitive(source == Source::Pattern)
            .build()
            .map_err(|_| "Invalid pattern")?;
        // A failing alternative may scan the entire remaining text at
        // each position. Count empty matches and discard a partial preview.
        for (i, m) in regex.find_iter(&text).enumerate() {
            if i >= 10000 {
                return Err("Over 10,000 matches · narrow the selection");
            }
            if source == Source::Pattern && start_time.elapsed() > budget {
                return Err("Pattern too slow · narrow the selection");
            }
            add(m.range(), 0)?;
        }
    }
    if items.is_empty() {
        return Err("No matches · try another choice");
    }
    Ok(Pieces {
        selections: Selections { items, primary: 0 },
        columns,
        column_count,
    })
}

// CSV is read from the start of the selected fragment. Keep commas,
// padding and enclosing quotes outside each editable span. A doubled
// quote is part of the cell. Quoted newlines don't start a new row.
fn csv(
    text: &str,
    add: &mut impl FnMut(Range<usize>, usize) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut col = 1;
    while i < bytes.len() {
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'"') {
            i += 1;
            let start = i;
            loop {
                match bytes.get(i) {
                    None => return Err("Unclosed CSV quote · select complete rows"),
                    Some(b'"') if bytes.get(i + 1) == Some(&b'"') => i += 2,
                    Some(b'"') => break,
                    _ => i += 1,
                }
            }
            add(start..i, col)?;
            i += 1;
            while matches!(bytes.get(i), Some(b' ' | b'\t')) {
                i += 1;
            }
            if !matches!(bytes.get(i), None | Some(b',' | b'\n' | b'\r')) {
                return Err("Unexpected text after CSV quote");
            }
        } else {
            let start = i;
            while i < bytes.len() && !matches!(bytes[i], b',' | b'\n' | b'\r') {
                if bytes[i] == b'"' {
                    return Err("Unexpected CSV quote · select complete rows");
                }
                i += 1;
            }
            let field = text[start..i].trim_end_matches([' ', '\t']);
            add(start..start + field.len(), col)?;
        }
        match bytes.get(i) {
            None => break,
            Some(b',') => {
                col += 1;
                if i + 1 == bytes.len() {
                    add(i + 1..i + 1, col)?;
                }
            }
            _ => col = 1,
        }
        i += 1;
    }
    Ok(())
}
