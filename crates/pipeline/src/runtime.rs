//! Runtime-selectable fixed-point filters and a block-polled button debouncer.
use crate::{MovingAverage16, Strategy};
use eadc_protocol::{STRATEGY_EMA_QUARTER, STRATEGY_EMA_SIXTEENTH, STRATEGY_MOVING_AVERAGE_16};

pub const DEBOUNCE_US: u32 = 20_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FilterMode {
    #[default]
    Raw = 0,
    MovingAverage16 = 1,
    EmaQuarter = 2,
    EmaSixteenth = 3,
}

impl FilterMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Raw => Self::MovingAverage16,
            Self::MovingAverage16 => Self::EmaQuarter,
            Self::EmaQuarter => Self::EmaSixteenth,
            Self::EmaSixteenth => Self::Raw,
        }
    }

    pub const fn flag(self) -> u16 {
        match self {
            Self::Raw => 0,
            Self::MovingAverage16 => STRATEGY_MOVING_AVERAGE_16,
            Self::EmaQuarter => STRATEGY_EMA_QUARTER,
            Self::EmaSixteenth => STRATEGY_EMA_SIXTEENTH,
        }
    }
}

/// Q12 state avoids floating point and keeps sub-code precision for small
/// changes. The first sample initializes the state to avoid a boot transient.
#[derive(Default)]
struct Ema<const SHIFT: u32> {
    state_q12: Option<i32>,
}

impl<const SHIFT: u32> Strategy for Ema<SHIFT> {
    fn process(&mut self, samples: &mut [u16]) {
        for sample in samples {
            let target = (*sample as i32) << 12;
            let state = self.state_q12.get_or_insert(target);
            *state += (target - *state) >> SHIFT;
            *sample = ((*state + (1 << 11)) >> 12) as u16;
        }
    }

    fn discontinuity(&mut self) {
        self.state_q12 = None;
    }
}

#[derive(Default)]
pub struct SwitchableFilter {
    mode: FilterMode,
    moving_average: MovingAverage16,
    ema_quarter: Ema<2>,
    ema_sixteenth: Ema<4>,
}

impl SwitchableFilter {
    pub const fn mode(&self) -> FilterMode {
        self.mode
    }

    /// Switch only at a block boundary. Every mode starts with fresh history.
    pub fn cycle(&mut self) -> FilterMode {
        self.mode = self.mode.next();
        self.discontinuity();
        self.mode
    }
}

impl Strategy for SwitchableFilter {
    fn process(&mut self, samples: &mut [u16]) {
        match self.mode {
            FilterMode::Raw => {}
            FilterMode::MovingAverage16 => self.moving_average.process(samples),
            FilterMode::EmaQuarter => self.ema_quarter.process(samples),
            FilterMode::EmaSixteenth => self.ema_sixteenth.process(samples),
        }
    }

    fn discontinuity(&mut self) {
        self.moving_average.discontinuity();
        self.ema_quarter.discontinuity();
        self.ema_sixteenth.discontinuity();
    }

    fn strategy_flag(&self) -> u16 {
        self.mode.flag()
    }
}

pub struct ButtonDebouncer {
    stable_pressed: bool,
    candidate_pressed: bool,
    changed_at_us: u32,
}

impl ButtonDebouncer {
    /// A button held at boot does not switch mode until released and pressed.
    pub const fn new(initial_pressed: bool, now_us: u32) -> Self {
        Self {
            stable_pressed: initial_pressed,
            candidate_pressed: initial_pressed,
            changed_at_us: now_us,
        }
    }

    /// Returns one event per debounced press, including across timer wrap.
    pub fn poll(&mut self, pressed: bool, now_us: u32) -> bool {
        if pressed != self.candidate_pressed {
            self.candidate_pressed = pressed;
            self.changed_at_us = now_us;
        }
        if self.candidate_pressed != self.stable_pressed
            && now_us.wrapping_sub(self.changed_at_us) >= DEBOUNCE_US
        {
            self.stable_pressed = self.candidate_pressed;
            return self.stable_pressed;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn ema_matches_reference_and_block_splits() {
        let input: Vec<u16> = (0..1100)
            .map(|i| {
                if i < 100 {
                    300
                } else {
                    ((i * 73) % 4096) as u16
                }
            })
            .collect();
        for (shift, alpha) in [(2, 0.25), (4, 0.0625)] {
            let mut expected = input[0] as f64;
            let reference: Vec<u16> = input
                .iter()
                .map(|&value| {
                    expected += alpha * (value as f64 - expected);
                    expected.round() as u16
                })
                .collect();
            let mut whole = input.clone();
            let mut split = input.clone();
            if shift == 2 {
                Ema::<2>::default().process(&mut whole);
                let mut filter = Ema::<2>::default();
                filter.process(&mut split[..511]);
                filter.process(&mut split[511..1023]);
                filter.process(&mut split[1023..]);
            } else {
                Ema::<4>::default().process(&mut whole);
                let mut filter = Ema::<4>::default();
                filter.process(&mut split[..511]);
                filter.process(&mut split[511..1023]);
                filter.process(&mut split[1023..]);
            }
            assert_eq!(whole, split);
            assert!(whole
                .iter()
                .zip(reference)
                .all(|(actual, reference)| { (*actual as i32 - reference as i32).abs() <= 1 }));
        }
    }

    #[test]
    fn switching_resets_history_and_preserves_mode_on_gap() {
        let mut filter = SwitchableFilter::default();
        assert_eq!(filter.mode(), FilterMode::Raw);
        let mut raw = [160u16; 2];
        filter.process(&mut raw);
        assert_eq!(raw, [160; 2]);

        assert_eq!(filter.cycle(), FilterMode::MovingAverage16);
        let mut moving = [160u16; 2];
        filter.process(&mut moving);
        assert_eq!(moving, [10, 20]);

        assert_eq!(filter.cycle(), FilterMode::EmaQuarter);
        let mut ema = [1000, 0];
        filter.process(&mut ema);
        assert_eq!(ema, [1000, 750]);
        filter.discontinuity();
        assert_eq!(filter.mode(), FilterMode::EmaQuarter);
        let mut after_gap = [0u16; 1];
        filter.process(&mut after_gap);
        assert_eq!(after_gap, [0]);

        assert_eq!(filter.cycle(), FilterMode::EmaSixteenth);
        assert_eq!(filter.cycle(), FilterMode::Raw);
    }

    #[test]
    fn debounce_ignores_bounce_hold_and_initial_press() {
        let start = u32::MAX - 10_000;
        let mut button = ButtonDebouncer::new(true, start);
        assert!(!button.poll(true, start.wrapping_add(30_000)));
        assert!(!button.poll(false, start.wrapping_add(31_000)));
        assert!(!button.poll(true, start.wrapping_add(32_000)));
        assert!(!button.poll(false, start.wrapping_add(33_000)));
        assert!(!button.poll(false, start.wrapping_add(52_000)));
        assert!(!button.poll(false, start.wrapping_add(53_000)));
        assert!(!button.poll(true, start.wrapping_add(54_000)));
        assert!(!button.poll(false, start.wrapping_add(55_000)));
        assert!(!button.poll(true, start.wrapping_add(56_000)));
        assert!(!button.poll(true, start.wrapping_add(75_000)));
        assert!(button.poll(true, start.wrapping_add(76_000)));
        assert!(!button.poll(true, start.wrapping_add(100_000)));
    }
}
