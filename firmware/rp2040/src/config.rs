//! These board assumptions must be confirmed before flashing.
pub const XOSC_HZ: u32 = 12_000_000;
pub const BLOCK_SAMPLES: usize = eadc_protocol::MAX_SAMPLES;
pub const PACKET_POOL: usize = 8;
pub const QUEUE_SLOTS: usize = PACKET_POOL + 1;

#[cfg(not(feature = "rate-500k"))]
pub const SAMPLE_RATE: u32 = 100_000;
#[cfg(feature = "rate-500k")]
pub const SAMPLE_RATE: u32 = 500_000;

pub const ADC_DIV_INT: u16 = (48_000_000 / SAMPLE_RATE - 1) as u16;

/// GPIO26 / ADC0 is an example pin until the actual board has been identified.
macro_rules! adc_pin {
    ($pins:ident) => {
        $pins.gpio26
    };
}
pub(crate) use adc_pin;
