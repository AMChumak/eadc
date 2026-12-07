#![no_std]
#![no_main]

mod board;
mod config;
mod output;
mod time;

use cortex_m_rt::entry;
use eadc_generator_core::{Controller, Mode, SignalOutput, TABLE_LEN};
use rtt_target::{rprintln, rtt_init_print};

static TABLES: [[u16; TABLE_LEN]; Mode::ALL.len()] = [
    Mode::DcMid.table(),
    Mode::Sine.table(),
    Mode::Triangle.table(),
    Mode::Sawtooth.table(),
    Mode::Square.table(),
    Mode::DcLow.table(),
    Mode::DcHigh.table(),
];

fn report(mode: Mode) {
    let (low, high) = match mode {
        Mode::DcMid => (eadc_generator_core::MID_CODE, eadc_generator_core::MID_CODE),
        Mode::DcLow => (eadc_generator_core::LOW_CODE, eadc_generator_core::LOW_CODE),
        Mode::DcHigh => (
            eadc_generator_core::HIGH_CODE,
            eadc_generator_core::HIGH_CODE,
        ),
        _ => (
            eadc_generator_core::LOW_CODE,
            eadc_generator_core::HIGH_CODE,
        ),
    };
    rprintln!(
        "mode {}/{}: {}; update={} Hz; AC={} Hz; DAC codes={}..{}",
        mode.number(),
        Mode::ALL.len(),
        mode.name(),
        config::UPDATE_HZ,
        if mode.is_dc() { 0 } else { config::SIGNAL_HZ },
        low,
        high,
    );
}

fn failed(output: &mut output::DacOutput, fault: output::Fault) -> ! {
    output.hold_mid();
    board::set_led(true);
    rprintln!("generator stopped: {:?}; reset board to restart", fault);
    loop {
        cortex_m::asm::wfi();
    }
}

#[entry]
fn main() -> ! {
    let core = cortex_m::Peripherals::take().unwrap();
    // RTT по умолчанию NoBlockSkip: отсутствие отладчика не тормозит сигнал.
    rtt_init_print!();
    board::init();
    let mut output = output::DacOutput::init();
    let mut controller = Controller::new(board::button_pressed(), 0);
    if let Err(fault) = output.select(&TABLES[controller.mode() as usize]) {
        failed(&mut output, fault);
    }
    report(controller.mode());
    time::init(core.SYST);
    let mut mode_since = 0;
    loop {
        if let Err(fault) = output.check() {
            failed(&mut output, fault);
        }
        let now = time::now_ms();
        if let Some(mode) = controller.poll(board::button_pressed(), now) {
            if let Err(fault) = output.select(&TABLES[mode as usize]) {
                failed(&mut output, fault);
            }
            mode_since = now;
            report(mode);
        }
        // Номер режима: 1..7 коротких вспышек, затем пауза до конца 2-сек. цикла.
        let phase = now.wrapping_sub(mode_since) % 2000;
        board::set_led(phase < controller.mode().number() as u32 * 200 && phase % 200 < 100);
        cortex_m::asm::wfi();
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Остановить аппаратный источник без попытки получить повторно периферию.
    // Паника необратимо завершает main; другие обработчики RCC/DAC не используют.
    stm32_metapac::TIM6.cr1().modify(|w| w.set_cen(false));
    stm32_metapac::DAC1.cr().modify(|w| w.set_dmaen(0, false));
    rprintln!("panic: {}", info);
    loop {
        cortex_m::asm::wfi();
    }
}
