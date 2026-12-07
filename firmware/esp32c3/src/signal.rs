//! Waveforms know nothing about PWM, sigma-delta, pins, or a particular HAL.
pub trait Signal {
    /// Normalized unipolar amplitude, evaluated at a logical waveform sample index.
    fn sample(&mut self, index: u64) -> u16;
}

pub struct Constant(pub u16);

impl Signal for Constant {
    fn sample(&mut self, _: u64) -> u16 {
        self.0
    }
}
