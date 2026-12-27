//! A rejection filter for literal searches of the original file mapping.
//! Each 4 MiB region records three- and five-byte sequences sampled every fourth byte.
//! A match can start at any of four alignments. At least one alignment
//! must have every sampled sequence present, otherwise the region can be skipped.

use super::{Block, Buffer, INDEX_STRIDE, Node};
use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};

pub const REGION: usize = 4 << 20;
pub const MAX_LITERAL: usize = 64;
// Unicode case folding can match one ASCII letter with a multibyte character.
const LOOKAHEAD: usize = 4 * MAX_LITERAL;
const SAMPLE: usize = 4;
pub const MIN_LITERAL: usize = SAMPLE + 2;
const _: () = assert!(INDEX_STRIDE.is_multiple_of(REGION));

// Group the digits so changing timestamps and hexadecimal IDs don't fill
// the filter with combinations that also look like words. Case variants
// share a symbol. Collisions only cause an extra scan.
const SYMBOL: [u8; 256] = {
    let mut symbols = [0; 256];
    let mut i = 0;
    while i < 256 {
        let b = i as u8;
        symbols[i] = if b.is_ascii_alphabetic() {
            b & 15
        } else if b.is_ascii_digit() {
            1 + (b & 3)
        } else {
            0
        };
        i += 1;
    }
    symbols
};

#[derive(Clone, Debug)]
struct RegionFilter {
    triples: [u16; 256],
    longer: [u64; 8],
}

impl Default for RegionFilter {
    fn default() -> Self {
        Self {
            triples: [0; 256],
            longer: [0; 8],
        }
    }
}

impl RegionFilter {
    fn from_bytes(bytes: &[u8]) -> Self {
        // Unicode simple folding adds just two non-ASCII members to ASCII
        // letter classes: long s (S) and the Kelvin sign (K). Only those
        // spellings can match an ASCII query across different byte widths.
        if !bytes.is_ascii()
            && (memchr::memmem::find(bytes, "ſ".as_bytes()).is_some()
                || memchr::memmem::find(bytes, "K".as_bytes()).is_some())
        {
            return Self {
                triples: [u16::MAX; 256],
                longer: [u64::MAX; 8],
            };
        }
        // Independent accumulators let runs of repeated characters update
        // in parallel. Each group needs the first byte of the next group.
        let mut lanes: [Self; 4] = Default::default();
        let mut rest = bytes;
        while let Some(group) = rest.first_chunk::<17>() {
            for (i, lane) in lanes.iter_mut().enumerate() {
                let gram = &group[SAMPLE * i..SAMPLE * i + 5];
                lane.add_triple(gram);
                lane.add_longer(gram);
            }
            rest = &rest[16..];
        }
        let mut summary = Self::default();
        for lane in lanes {
            for (all, bits) in summary.triples.iter_mut().zip(lane.triples) {
                *all |= bits;
            }
            for (all, bits) in summary.longer.iter_mut().zip(lane.longer) {
                *all |= bits;
            }
        }
        for gram in rest.windows(3).step_by(SAMPLE) {
            summary.add_triple(gram);
        }
        for gram in rest.windows(5).step_by(SAMPLE) {
            summary.add_longer(gram);
        }
        summary
    }

    fn add_triple(&mut self, p: &[u8]) {
        self.triples[Self::row(p[0], p[1])] |= 1 << SYMBOL[p[2] as usize];
    }

    fn row(a: u8, b: u8) -> usize {
        ((SYMBOL[a as usize] << 4) | SYMBOL[b as usize]) as usize
    }

    // A short fingerprint distinguishes joins between otherwise common
    // fragments. Folding ASCII case here must match the query-side hash.
    fn fingerprint(p: &[u8]) -> usize {
        let low = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        let folded = (u64::from(low) | (u64::from(p[4]) << 32)) | 0x2020202020;
        (folded.wrapping_mul(0x9e3779b97f4a7c15) >> 55) as usize
    }

    fn add_longer(&mut self, p: &[u8]) {
        let hash = Self::fingerprint(p);
        self.longer[hash / 64] |= 1 << (hash % 64);
    }

    fn may_contain(&self, needle: &[u8]) -> bool {
        (0..SAMPLE).any(|alignment| {
            let suffix = &needle[alignment..];
            suffix
                .windows(3)
                .step_by(SAMPLE)
                .all(|p| self.triples[Self::row(p[0], p[1])] & (1 << SYMBOL[p[2] as usize]) != 0)
                && suffix.windows(5).step_by(SAMPLE).all(|p| {
                    let hash = Self::fingerprint(p);
                    self.longer[hash / 64] & (1 << (hash % 64)) != 0
                })
        })
    }
}

#[derive(Debug)]
pub struct LiteralIndex {
    root: Weak<Node>,
    block: Weak<Block>,
    regions: Vec<RegionFilter>,
}

impl LiteralIndex {
    fn candidates(&self, starts: Range<usize>, needle: &[u8]) -> Option<Range<usize>> {
        if starts.is_empty() {
            return None;
        }
        let mut regions = (starts.start / REGION..starts.end.div_ceil(REGION))
            .filter(|&i| self.may_contain(i, needle));
        let first = regions.next()?;
        let last = regions.next_back().unwrap_or(first);
        Some(starts.start.max(first * REGION)..starts.end.min((last + 1) * REGION))
    }

    /// Called with a plain ASCII literal of at least six bytes.
    pub fn may_contain(&self, region: usize, needle: &[u8]) -> bool {
        needle.len() < MIN_LITERAL
            || needle.len() > MAX_LITERAL
            || self.regions[region].may_contain(needle)
    }
}

impl Buffer {
    /// Validates a mapping and builds its line and literal indexes while the
    /// same pages are resident. Returns the mapping for repair on invalid UTF-8.
    pub fn index_mapping(
        map: impl Into<Arc<memmap2::Mmap>>,
        progress: impl Fn(&[u8], Range<usize>, usize) + Sync,
    ) -> Result<Self, Arc<memmap2::Mmap>> {
        let map = map.into();
        #[cfg(unix)]
        let _ = map.advise(memmap2::Advice::Sequential);
        let mut regions = if map.len() >= REGION {
            vec![RegionFilter::default(); map.len().div_ceil(REGION)]
        } else {
            Vec::new()
        };
        let slots: Vec<_> = regions
            .chunks_mut(INDEX_STRIDE / REGION)
            .map(Mutex::new)
            .collect();
        let counts = super::index_with_strides(&map, &|stride, done| {
            if let Some(slot) = slots.get(stride.start / INDEX_STRIDE) {
                for (region, start) in slot
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .zip(stride.clone().step_by(REGION))
                {
                    let end = (start + REGION + LOOKAHEAD).min(map.len());
                    *region = RegionFilter::from_bytes(&map[start..end]);
                }
            }
            progress(&map, stride, done);
        });
        drop(slots);
        #[cfg(unix)]
        let _ = map.advise(memmap2::Advice::Normal);
        let Some(counts) = counts else {
            return Err(map);
        };
        let mut text = Self::from_mapped(map, &counts);
        if !regions.is_empty() {
            text.literal_index = Some(Arc::new(LiteralIndex {
                root: Arc::downgrade(text.root.node().unwrap()),
                block: Arc::downgrade(&text.root.node().unwrap().piece.block),
                regions,
            }));
        }
        Ok(text)
    }

    pub fn has_literal_index(&self) -> bool {
        self.literal_index.is_some()
    }

    /// Bounds the possible starts of a plain ASCII literal in logical
    /// buffer coordinates. Inserted bytes and starts close enough to
    /// cross an edit are candidates regardless of the original index.
    pub fn literal_candidates(&self, starts: Range<usize>, needle: &[u8]) -> Option<Range<usize>> {
        let starts = starts.start..starts.end.min(self.len());
        if starts.is_empty() {
            return None;
        }
        let Some(index) = &self.literal_index else {
            return Some(starts);
        };
        if !(MIN_LITERAL..=MAX_LITERAL).contains(&needle.len()) {
            return Some(starts);
        }
        if self.indexed_mapping().is_some() {
            return index.candidates(starts, needle);
        }
        let tail = needle.len() * 4 - 1;
        let limit = self.len().min(starts.end.saturating_add(tail));
        let mut at = starts.start;
        let mut first = starts.end;
        let mut last = starts.start;
        while at < starts.end {
            let (block, source) = self.storage_run(at..limit);
            let end = at + source.len();
            let stop = end.min(starts.end);
            let mut seam = at;
            if std::ptr::eq(block, index.block.as_ptr()) {
                seam = if end == limit {
                    stop
                } else {
                    end.saturating_sub(tail).max(at).min(stop)
                };
                if let Some(hit) =
                    index.candidates(source.start..source.start + (seam - at), needle)
                {
                    first = first.min(at + (hit.start - source.start));
                    last = last.max(at + (hit.end - source.start));
                }
            }
            if seam < stop {
                first = first.min(seam);
                last = last.max(stop);
            }
            at = end;
        }
        (first < last).then_some(first..last)
    }

    /// Direct byte access to the pristine mapping. An edited snapshot
    /// translates through its own piece tree in `literal_candidates`.
    pub fn indexed_mapping(&self) -> Option<(&[u8], &LiteralIndex)> {
        let index = self.literal_index.as_ref()?;
        let root = self.root.node()?;
        (Arc::as_ptr(root) == index.root.as_ptr())
            .then(|| (root.piece.block.bytes(), index.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_text_skips_absent_literals_but_keeps_unicode_case_folds() {
        let mixed = RegionFilter::from_bytes("some λ text with RareMarker".as_bytes());
        assert!(!mixed.may_contain(b"absent_marker"));
        assert!(mixed.may_contain(b"raremarker"));
        for (text, query) in [("é worKing!", "working"), ("λ ſearch!", "search")] {
            assert!(RegionFilter::from_bytes(text.as_bytes()).may_contain(query.as_bytes()));
        }
    }

    #[test]
    fn an_edit_still_skips_unchanged_mapped_regions() {
        let bytes = memmap2::MmapMut::map_anon(4 * REGION)
            .unwrap()
            .make_read_only()
            .unwrap();
        let mut buf = Buffer::index_mapping(bytes, |_, _, _| {}).unwrap();
        let original = buf.clone();
        buf.insert(7, b"RareFindMarker");
        assert_eq!(
            buf.literal_candidates(REGION..3 * REGION, b"RareFindMarker"),
            None
        );
        assert!(
            buf.literal_candidates(0..100, b"RareFindMarker")
                .unwrap()
                .contains(&7)
        );
        assert_eq!(original.literal_candidates(0..100, b"RareFindMarker"), None);
    }

    #[test]
    fn a_new_join_between_common_fragments_can_skip_the_original_records() {
        let mut line = b"2026-12-07T12:00:00Z INFO worker=search-test sequence active".to_vec();
        line.resize(255, b'.');
        line.push(b'\n');
        let summary = RegionFilter::from_bytes(&line.repeat(3));
        assert!(summary.may_contain(b"worker=search-test"));
        assert!(!summary.may_contain(b"workertest"));
    }

    #[test]
    fn filter_accepts_every_alignment_and_partial_final_group() {
        for prefix in 0..16 {
            for len in MIN_LITERAL..=MAX_LITERAL {
                let query =
                    &b"The-Quick_Brown.Fox-Jumped.Over-The_Lazy-Dog.0123456789-abcdefgh"[..len];
                let mut bytes = vec![b' '; prefix];
                bytes.extend(query.iter().map(u8::to_ascii_lowercase));
                let summary = RegionFilter::from_bytes(&bytes);
                assert!(summary.may_contain(query), "prefix {prefix}, length {len}");
            }
        }
        assert!(!RegionFilter::from_bytes(b"aaaaaaaaaaaaaaaaaaaa").may_contain(b"BBBBBBBB"));
    }
}
