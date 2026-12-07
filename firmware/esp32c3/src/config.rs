//! Compile-only defaults until the exact board and its display pins are identified.
pub const PWM_HZ: u32 = 100_000;
/// Normalized amplitude: 0..65535. Actual voltage depends on GPIO rail and filter.
pub const CONSTANT_LEVEL: u16 = 32768;

/// GPIO4 is an EXAMPLE, not a confirmed wiring instruction for the user's board.
/// Keep pin selection separate from signal and output implementation.
macro_rules! output_pin {
    ($peripherals:ident) => {
        $peripherals.GPIO4
    };
}
pub(crate) use output_pin;
