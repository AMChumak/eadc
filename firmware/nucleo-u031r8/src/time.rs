use core::cell::Cell;
use cortex_m::peripheral::{syst::SystClkSource, SYST};
use cortex_m_rt::exception;
use critical_section::Mutex;

// Cortex-M0+: счётчик защищён короткой critical section, CAS не требуется.
static MILLIS: Mutex<Cell<u32>> = Mutex::new(Cell::new(0));

pub fn init(mut systick: SYST) {
    systick.set_clock_source(SystClkSource::Core);
    systick.set_reload(super::config::SYSTEM_HZ / 1000 - 1);
    systick.clear_current();
    systick.enable_interrupt();
    systick.enable_counter();
}

pub fn now_ms() -> u32 {
    critical_section::with(|cs| MILLIS.borrow(cs).get())
}

#[exception]
fn SysTick() {
    critical_section::with(|cs| {
        let millis = MILLIS.borrow(cs);
        millis.set(millis.get().wrapping_add(1));
    });
}
