//! Only this adapter depends on the PWM amplitude representation.
use embedded_hal::pwm::SetDutyCycle;
use esp_hal::ledc::{channel::Channel, LowSpeed};

pub trait LevelOutput {
    fn set_level(&mut self, normalized: u16);
}

impl LevelOutput for Channel<'_, LowSpeed> {
    fn set_level(&mut self, normalized: u16) {
        let duty = (normalized as u32 * self.max_duty_cycle() as u32 + 32767) / 65535;
        self.set_duty_cycle(duty as u16).unwrap();
    }
}
