//! Hardware-independent processing stage and overload accounting.
#![no_std]

use eadc_protocol::{Header, Source, FLAG_TIMELINE_UNCERTAIN};

mod runtime;
pub use runtime::{ButtonDebouncer, FilterMode, SwitchableFilter};

/// A strategy owns its history. Called exactly once for EVERY captured block,
/// even if transport has no free packet. Future strategies must preserve length
/// or introduce a new protocol format/rate contract explicitly.
pub trait Strategy {
    fn process(&mut self, samples: &mut [u16]);
    fn discontinuity(&mut self) {}
    fn strategy_flag(&self) -> u16 {
        0
    }
}

#[derive(Default)]
pub struct Passthrough;
impl Strategy for Passthrough {
    #[inline]
    fn process(&mut self, _: &mut [u16]) {}
}

/// Causal 16-sample boxcar FIR with zero initial history and nearest-integer
/// rounding. State crosses block boundaries; no floating-point operations.
#[derive(Default)]
pub struct MovingAverage16 {
    history: [u16; 16],
    next: usize,
    sum: u32,
}

impl Strategy for MovingAverage16 {
    fn process(&mut self, samples: &mut [u16]) {
        for sample in samples {
            let input = *sample;
            self.sum += input as u32;
            self.sum -= self.history[self.next] as u32;
            self.history[self.next] = input;
            self.next = (self.next + 1) & 15;
            *sample = ((self.sum + 8) >> 4) as u16;
        }
    }

    fn discontinuity(&mut self) {
        *self = Self::default();
    }

    fn strategy_flag(&self) -> u16 {
        eadc_protocol::STRATEGY_MOVING_AVERAGE_16
    }
}

/// Tracks whether a stateful consumer missed captured input or the ADC FIFO
/// overflowed. A USB-only output drop does not interrupt the consumer state.
#[derive(Default)]
pub struct Continuity {
    last_sequence: Option<u32>,
    last_overflows: u32,
}

impl Continuity {
    pub fn requires_reset(&mut self, header: &Header) -> bool {
        let reset = self.last_sequence.is_some_and(|previous| {
            header.sequence != previous.wrapping_add(1)
                || header.adc_overflows != self.last_overflows
        });
        self.last_sequence = Some(header.sequence);
        self.last_overflows = header.adc_overflows;
        reset
    }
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
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn moving_average_matches_reference_across_block_boundaries() {
        let input: Vec<u16> = (0..1050).map(|i| ((i * 193) % 4096) as u16).collect();
        let expected: Vec<u16> = input
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let start = i.saturating_sub(15);
                let sum: u32 = input[start..=i].iter().map(|&v| v as u32).sum();
                ((sum + 8) / 16) as u16
            })
            .collect();
        let mut whole = input.clone();
        MovingAverage16::default().process(&mut whole);
        assert_eq!(whole, expected);

        for sizes in [[512, 512, 26], [1, 15, 1034], [500, 7, 543]] {
            let mut blocks = input.clone();
            let mut filter = MovingAverage16::default();
            let mut offset = 0;
            for size in sizes {
                filter.process(&mut blocks[offset..offset + size]);
                offset += size;
            }
            assert_eq!(blocks, expected);
        }
    }

    #[test]
    fn moving_average_keeps_state_on_usb_drop_and_resets_on_adc_gap() {
        let mut filter = MovingAverage16::default();
        let mut first = [160u16; 16];
        filter.process(&mut first);
        assert_eq!(
            first,
            [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160]
        );
        // A block omitted by USB is still processed before the next block.
        let mut dropped = [0u16; 16];
        filter.process(&mut dropped);
        let mut next = [0u16; 1];
        filter.process(&mut next);
        assert_eq!(next, [0]);

        filter.discontinuity();
        let mut after_gap = [160u16; 1];
        filter.process(&mut after_gap);
        assert_eq!(after_gap, [10]);
    }

    #[test]
    fn continuity_distinguishes_input_gap_from_output_drop() {
        let mut c = Continuity::default();
        let header = |sequence, adc_overflows| Header {
            sequence,
            adc_overflows,
            ..Header::default()
        };
        assert!(!c.requires_reset(&header(u32::MAX, 0)));
        assert!(!c.requires_reset(&header(0, 0))); // Sequence wrap.
        assert!(!c.requires_reset(&header(1, 0))); // USB may omit this output.
        assert!(c.requires_reset(&header(3, 0))); // Raw input block was missed.
        assert!(c.requires_reset(&header(4, 1))); // FIFO overflow is uncertain.
        assert!(!c.requires_reset(&header(5, 1)));
    }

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
