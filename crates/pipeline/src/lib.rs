//! Hardware-independent processing stage and overload accounting.
#![no_std]

use eadc_protocol::{Header, Source, FLAG_TIMELINE_UNCERTAIN};

/// A strategy owns its history. Called exactly once for EVERY captured block,
/// even if transport has no free packet. Future strategies must preserve length
/// or introduce a new protocol format/rate contract explicitly.
pub trait Strategy {
    fn process(&mut self, samples: &mut [u16]);
    fn discontinuity(&mut self) {}
}

#[derive(Default)]
pub struct Passthrough;
impl Strategy for Passthrough {
    #[inline]
    fn process(&mut self, _: &mut [u16]) {}
}

#[derive(Default)]
pub struct Timeline {
    sequence: u32,
    sample: u64,
    dropped_blocks: u32,
    overflows: u32,
}

impl Timeline {
    pub fn overflow(&mut self) {
        self.overflows = self.overflows.saturating_add(1);
    }

    pub fn drop_block(&mut self) {
        self.dropped_blocks = self.dropped_blocks.saturating_add(1);
    }

    pub fn next(&mut self, count: usize, rate: u32, source: Source) -> Header {
        let header = Header {
            source,
            flags: if self.overflows != 0 {
                FLAG_TIMELINE_UNCERTAIN
            } else {
                0
            },
            sequence: self.sequence,
            sample_rate: rate,
            first_sample: self.sample,
            dropped_blocks: self.dropped_blocks,
            adc_overflows: self.overflows,
            sample_count: count as u16,
            ..Header::default()
        };
        self.sequence = self.sequence.wrapping_add(1);
        self.sample += count as u64;
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_block_preserves_sample_and_sequence_gaps() {
        let mut t = Timeline::default();
        assert_eq!(t.next(512, 500_000, Source::Adc).first_sample, 0);
        t.next(512, 500_000, Source::Adc);
        t.drop_block();
        let h = t.next(512, 500_000, Source::Adc);
        assert_eq!((h.sequence, h.first_sample, h.dropped_blocks), (2, 1024, 1));
        t.overflow();
        assert_ne!(
            t.next(512, 500_000, Source::Adc).flags & FLAG_TIMELINE_UNCERTAIN,
            0
        );
    }
}
