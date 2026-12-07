use eadc_generator_core::TABLE_LEN;

pub const SYSTEM_HZ: u32 = 16_000_000;
pub const UPDATE_HZ: u32 = 100_000;
pub const SIGNAL_HZ: u32 = UPDATE_HZ / TABLE_LEN as u32;
pub const TIMER_RELOAD: u16 = (SYSTEM_HZ / UPDATE_HZ - 1) as u16;

const _: () = assert!(SYSTEM_HZ.is_multiple_of(UPDATE_HZ));
const _: () = assert!(SYSTEM_HZ / UPDATE_HZ <= 65536);
const _: () = assert!(UPDATE_HZ.is_multiple_of(TABLE_LEN as u32));
