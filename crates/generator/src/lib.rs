//! Формы сигнала и управление кнопкой без зависимости от MCU, DAC или таймера.
#![no_std]

mod config;
pub use config::{AMPLITUDE, MID_CODE, TABLE_LEN};

pub const LOW_CODE: u16 = MID_CODE - AMPLITUDE;
pub const HIGH_CODE: u16 = MID_CODE + AMPLITUDE;
pub const DEBOUNCE_MS: u32 = 30;

include!(concat!(env!("OUT_DIR"), "/sine.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    #[default]
    DcMid,
    Sine,
    Triangle,
    Sawtooth,
    Square,
    DcLow,
    DcHigh,
}

impl Mode {
    pub const ALL: [Self; 7] = [
        Self::DcMid,
        Self::Sine,
        Self::Triangle,
        Self::Sawtooth,
        Self::Square,
        Self::DcLow,
        Self::DcHigh,
    ];

    pub const fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    pub const fn number(self) -> usize {
        self as usize + 1
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::DcMid => "DC mid",
            Self::Sine => "Sine",
            Self::Triangle => "Triangle",
            Self::Sawtooth => "Sawtooth",
            Self::Square => "Square",
            Self::DcLow => "DC low",
            Self::DcHigh => "DC high",
        }
    }

    pub const fn is_dc(self) -> bool {
        matches!(self, Self::DcMid | Self::DcLow | Self::DcHigh)
    }

    /// Целый период без повторения его конечной точки. Резкие переходы пилы и
    /// прямоугольника преднамеренны. ЦАП/ADC должны учитывать время установления.
    pub const fn table(self) -> [u16; TABLE_LEN] {
        if matches!(self, Self::Sine) {
            return SINE;
        }
        let mut table = [MID_CODE; TABLE_LEN];
        let mut i = 0;
        let half = TABLE_LEN / 2;
        let span = HIGH_CODE as usize - LOW_CODE as usize;
        while i < TABLE_LEN {
            table[i] = match self {
                Self::DcMid | Self::Sine => MID_CODE,
                Self::DcLow => LOW_CODE,
                Self::DcHigh => HIGH_CODE,
                Self::Square => {
                    if i < half {
                        LOW_CODE
                    } else {
                        HIGH_CODE
                    }
                }
                Self::Triangle => {
                    if i < half {
                        LOW_CODE + (span * i / half) as u16
                    } else {
                        HIGH_CODE - (span * (i - half) / half) as u16
                    }
                }
                Self::Sawtooth => LOW_CODE + (span * i / (TABLE_LEN - 1)) as u16,
            };
            i += 1;
        }
        table
    }
}

/// Общий контракт выхода: форма не знает, как данные попадут в DAC/PWM/файл.
/// Таблица неизменяема и живёт всё время, пока выход (включая DMA) её использует.
pub trait SignalOutput {
    type Error;
    fn select(&mut self, table: &'static [u16; TABLE_LEN]) -> Result<(), Self::Error>;
}

pub struct Debouncer {
    stable: bool,
    candidate: bool,
    changed_at: u32,
}

impl Debouncer {
    /// Нажатая при запуске кнопка не порождает событие до отпускания и нового нажатия.
    pub const fn new(initial_pressed: bool, now_ms: u32) -> Self {
        Self {
            stable: initial_pressed,
            candidate: initial_pressed,
            changed_at: now_ms,
        }
    }

    /// `pressed` — логическое состояние; активный уровень GPIO задаёт адаптер платы.
    pub fn update(&mut self, pressed: bool, now_ms: u32) -> bool {
        if pressed != self.candidate {
            self.candidate = pressed;
            self.changed_at = now_ms;
        }
        if self.candidate != self.stable && now_ms.wrapping_sub(self.changed_at) >= DEBOUNCE_MS {
            self.stable = self.candidate;
            return self.stable;
        }
        false
    }
}

pub struct Controller {
    mode: Mode,
    button: Debouncer,
}

impl Controller {
    pub const fn new(initial_pressed: bool, now_ms: u32) -> Self {
        Self {
            mode: Mode::DcMid,
            button: Debouncer::new(initial_pressed, now_ms),
        }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub fn poll(&mut self, pressed: bool, now_ms: u32) -> Option<Mode> {
        if self.button.update(pressed, now_ms) {
            self.mode = self.mode.next();
            Some(self.mode)
        } else {
            None
        }
    }
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveforms_stay_in_range_and_dc_is_constant() {
        for mode in Mode::ALL {
            let table = mode.table();
            assert!(table.iter().all(|&x| (LOW_CODE..=HIGH_CODE).contains(&x)));
            if mode.is_dc() {
                assert!(table.iter().all(|&x| x == table[0]));
            } else {
                assert_eq!(
                    (*table.iter().min().unwrap(), *table.iter().max().unwrap()),
                    (LOW_CODE, HIGH_CODE)
                );
            }
        }
        assert_eq!(Mode::DcMid.table(), [2048; TABLE_LEN]);
    }

    #[test]
    fn sine_matches_reference_with_half_lsb_rounding_error_and_closes_periodically() {
        let table = Mode::Sine.table();
        for (i, &sample) in table.iter().enumerate() {
            let expected = MID_CODE as f64
                + AMPLITUDE as f64 * (std::f64::consts::TAU * i as f64 / TABLE_LEN as f64).sin();
            assert!((sample as f64 - expected).abs() <= 0.500001);
            let next = table[(i + 1) % TABLE_LEN];
            assert!(sample.abs_diff(next) <= 79);
        }
    }

    #[test]
    fn shape_slopes_and_square_duty_are_correct() {
        let t = Mode::Triangle.table();
        assert_eq!(t[0], LOW_CODE);
        assert_eq!(t[TABLE_LEN / 2], HIGH_CODE);
        assert!(t[..=TABLE_LEN / 2].windows(2).all(|p| p[0] < p[1]));
        assert!(t[TABLE_LEN / 2..].windows(2).all(|p| p[0] > p[1]));
        let saw = Mode::Sawtooth.table();
        assert!(saw.windows(2).all(|p| p[0] < p[1]));
        let square = Mode::Square.table();
        assert_eq!(
            square.iter().filter(|&&x| x == LOW_CODE).count(),
            TABLE_LEN / 2
        );
        assert_eq!(
            square.iter().filter(|&&x| x == HIGH_CODE).count(),
            TABLE_LEN / 2
        );
    }

    #[test]
    fn bouncing_press_release_and_hold_emit_one_change_per_press() {
        let mut c = Controller::new(false, 0);
        for (time, down) in [(1, true), (2, false), (3, true), (20, false), (21, true)] {
            assert_eq!(c.poll(down, time), None);
        }
        assert_eq!(c.poll(true, 50), None);
        assert_eq!(c.poll(true, 51), Some(Mode::Sine));
        assert_eq!(c.poll(true, 3000), None);
        for (time, down) in [
            (3001, false),
            (3002, true),
            (3003, false),
            (3033, false),
            (3034, true),
        ] {
            assert_eq!(c.poll(down, time), None);
        }
        assert_eq!(c.poll(true, 3064), Some(Mode::Triangle));
    }

    #[test]
    fn held_at_boot_and_millisecond_wrap_do_not_create_spurious_presses() {
        let mut c = Controller::new(true, u32::MAX - 40);
        assert_eq!(c.poll(true, u32::MAX - 10), None);
        assert_eq!(c.poll(false, u32::MAX - 9), None);
        assert_eq!(c.poll(false, 21), None);
        assert_eq!(c.poll(true, 22), None);
        assert_eq!(c.poll(true, 52), Some(Mode::Sine));
    }

    #[test]
    fn all_modes_cycle_once_and_return_to_default() {
        let mut c = Controller::new(false, 0);
        for press in 0..Mode::ALL.len() {
            let t = press as u32 * 100;
            assert_eq!(c.poll(true, t), None);
            assert_eq!(
                c.poll(true, t + 30),
                Some(Mode::ALL[(press + 1) % Mode::ALL.len()])
            );
            assert_eq!(c.poll(false, t + 40), None);
            assert_eq!(c.poll(false, t + 70), None);
        }
        assert_eq!(c.mode(), Mode::DcMid);
    }
}
