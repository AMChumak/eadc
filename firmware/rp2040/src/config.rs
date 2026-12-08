//! These board assumptions must be confirmed before flashing.
pub const XOSC_HZ: u32 = 12_000_000;
pub const BLOCK_SAMPLES: usize = eadc_protocol::MAX_SAMPLES;
pub const PACKET_POOL: usize = 8;
#[cfg(not(feature = "process-on-usb-core"))]
pub const QUEUE_SLOTS: usize = PACKET_POOL + 1;
#[cfg(feature = "process-on-usb-core")]
pub const RAW_POOL: usize = 8;
#[cfg(feature = "process-on-usb-core")]
pub const RAW_QUEUE_SLOTS: usize = RAW_POOL + 1;

#[cfg(not(feature = "moving-average-16"))]
pub const STRATEGY_FLAG: u16 = 0;
#[cfg(feature = "moving-average-16")]
pub const STRATEGY_FLAG: u16 = eadc_protocol::STRATEGY_MOVING_AVERAGE_16;

#[cfg(not(feature = "packed12"))]
pub const SAMPLE_FORMAT: eadc_protocol::SampleFormat = eadc_protocol::SampleFormat::U16;
#[cfg(feature = "packed12")]
pub const SAMPLE_FORMAT: eadc_protocol::SampleFormat = eadc_protocol::SampleFormat::Packed12;

#[cfg(not(feature = "rate-500k"))]
pub const SAMPLE_RATE: u32 = 100_000;
#[cfg(feature = "rate-500k")]
pub const SAMPLE_RATE: u32 = 500_000;

#[cfg(not(feature = "rate-500k"))]
pub const ADC_DIV_INT: u16 = (48_000_000 / SAMPLE_RATE - 1) as u16;
// На максимуме ADC должен сразу начинать следующую конверсию. DIV=95
// попадает на границу 96-тактовой конверсии и на стенде дал ~250 kS/s.
#[cfg(feature = "rate-500k")]
pub const ADC_DIV_INT: u16 = 0;

/// GPIO26 / ADC0 is an example pin until the actual board has been identified.
macro_rules! adc_pin {
    ($pins:ident) => {
        $pins.gpio26
    };
}
pub(crate) use adc_pin;
