#![no_std]
#![no_main]

mod config;
mod output;
mod signal;

use esp_hal::{
    gpio::DriveMode,
    ledc::{
        channel::{self, ChannelIFace},
        timer::{self, TimerIFace},
        LSGlobalClkSource, Ledc, LowSpeed,
    },
    time::Rate,
};
use output::LevelOutput;
use signal::Signal;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut ledc = Ledc::new(peripherals.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut timer = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    timer
        .configure(timer::config::Config {
            duty: timer::config::Duty::Duty8Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency: Rate::from_hz(config::PWM_HZ),
        })
        .unwrap();
    let mut output = ledc.channel(channel::Number::Channel0, config::output_pin!(peripherals));
    output
        .configure(channel::config::Config {
            timer: &timer,
            duty_pct: 50,
            drive_mode: DriveMode::PushPull,
        })
        .unwrap();
    let mut signal = signal::Constant(config::CONSTANT_LEVEL);
    output.set_level(signal.sample(0));

    // The peripheral holds this constant level autonomously. No software update
    // timer is required until a time-varying Signal is introduced.
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
