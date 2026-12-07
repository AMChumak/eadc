#![no_std]
#![no_main]

use cortex_m::singleton;
use eadc_usb_bench_protocol::{
    crc32, payload, Header, StartDecoder, BOOT, FRAME_LEN, HEADER_LEN, PAYLOAD_LEN,
};
use rp2040_hal::{self as hal, clocks::Clock, pac};
use usb_device::{bus::UsbBusAllocator, prelude::*, UsbError};
use usbd_serial::SerialPort;

#[cfg(any(
    all(feature = "tx-64", feature = "tx-256"),
    all(feature = "tx-64", feature = "tx-1024"),
    all(feature = "tx-64", feature = "tx-4096"),
    all(feature = "tx-256", feature = "tx-1024"),
    all(feature = "tx-256", feature = "tx-4096"),
    all(feature = "tx-1024", feature = "tx-4096"),
))]
compile_error!("select only one tx-* feature");

#[cfg(feature = "tx-64")]
const TX_BUFFER: usize = 64;
#[cfg(feature = "tx-256")]
const TX_BUFFER: usize = 256;
#[cfg(feature = "tx-1024")]
const TX_BUFFER: usize = 1024;
#[cfg(feature = "tx-4096")]
const TX_BUFFER: usize = 4096;
#[cfg(not(any(
    feature = "tx-64",
    feature = "tx-256",
    feature = "tx-1024",
    feature = "tx-4096"
)))]
const TX_BUFFER: usize = 128;
#[cfg(feature = "chunk-64")]
const WRITE_CHUNK: usize = 64;
#[cfg(not(feature = "chunk-64"))]
const WRITE_CHUNK: usize = 4096;

#[link_section = ".boot2"]
#[used]
#[no_mangle]
pub static BOOT2_FIRMWARE: [u8; 256] = rp2040_boot2::BOOT_LOADER_GENERIC_03H;

#[hal::entry]
fn main() -> ! {
    let mut p = pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(p.WATCHDOG);
    let clocks = hal::clocks::init_clocks_and_plls(
        12_000_000,
        p.XOSC,
        p.CLOCKS,
        p.PLL_SYS,
        p.PLL_USB,
        &mut p.RESETS,
        &mut watchdog,
    )
    .ok()
    .unwrap();
    let timer = hal::Timer::new(p.TIMER, &mut p.RESETS, &clocks);
    let allocator = UsbBusAllocator::new(hal::usb::UsbBus::new(
        p.USBCTRL_REGS,
        p.USBCTRL_DPRAM,
        clocks.usb_clock,
        true,
        &mut p.RESETS,
    ));
    let tx = singleton!(: [u8; TX_BUFFER] = [0; TX_BUFFER]).unwrap();
    let rx = singleton!(: [u8; 128] = [0; 128]).unwrap();
    let data = singleton!(: [u8; PAYLOAD_LEN] = payload()).unwrap();
    let payload_crc = crc32(data); // Один раз до измерения, не в каждом блоке.
    let mut serial = SerialPort::new_with_store(&allocator, &mut rx[..], &mut tx[..]);
    let mut usb = UsbDeviceBuilder::new(&allocator, UsbVidPid(0x1209, 0x0001))
        .strings(&[StringDescriptors::default()
            .manufacturer("EADC laboratory")
            .product("EADC USB CDC Bench")
            .serial_number("EADC-BENCH-001")])
        .unwrap()
        .device_class(usbd_serial::USB_CLASS_CDC)
        .build();
    let mut h = Header {
        payload_crc,
        tx_buffer: TX_BUFFER as u32,
        system_hz: clocks.system_clock.freq().to_Hz(),
        write_chunk: WRITE_CHUNK as u32,
        firmware_commit: env!("FIRMWARE_COMMIT").as_bytes().try_into().unwrap(),
        firmware_dirty: env!("FIRMWARE_DIRTY") == "true",
        ..Header::default()
    };
    let mut command = StartDecoder::default();
    let mut boot_matched = 0;
    let mut header = [0; HEADER_LEN];
    let mut active = false;
    let mut offset = 0;
    let mut last_poll = timer.get_counter_low();
    loop {
        let now = timer.get_counter_low();
        if active {
            h.max_poll_gap_us = h.max_poll_gap_us.max(now.wrapping_sub(last_poll));
        }
        last_poll = now;
        usb.poll(&mut [&mut serial]);
        let connected = usb.state() == UsbDeviceState::Configured && serial.dtr();
        if !connected {
            active = false;
            command = StartDecoder::default();
            boot_matched = 0;
        }
        let mut input = [0; 64];
        if let Ok(n) = serial.read(&mut input) {
            for &byte in &input[..n] {
                boot_matched = if byte == BOOT[boot_matched] {
                    boot_matched + 1
                } else {
                    usize::from(byte == BOOT[0])
                };
                if boot_matched == BOOT.len() {
                    boot_matched = 0;
                    if connected {
                        hal::rom_data::reset_to_usb_boot(0, 0);
                        loop {
                            cortex_m::asm::wfi();
                        }
                    }
                }
                if let Some(id) = command.push(byte) {
                    if connected {
                        h.stream_id = id;
                        h.sequence = 0;
                        h.payload_before = 0;
                        h.would_block = 0;
                        h.max_poll_gap_us = 0;
                        h.write_calls = 0;
                        h.device_us = timer.get_counter().ticks();
                        header = h.encode();
                        offset = 0;
                        active = true;
                    }
                }
            }
        }
        if !active {
            continue;
        }
        // Нет ADC, DMA, очередей или второго ядра. Только один заранее
        // заполненный SRAM-буфер и корректная обработка частичных write.
        let bytes = if offset < HEADER_LEN {
            &header[offset..]
        } else {
            &data[offset - HEADER_LEN..]
        };
        let bytes = &bytes[..bytes.len().min(WRITE_CHUNK)];
        h.write_calls = h.write_calls.wrapping_add(1);
        match serial.write(bytes) {
            Ok(n) => offset += n,
            Err(UsbError::WouldBlock) => h.would_block = h.would_block.wrapping_add(1),
            // Buffered write мог принять часть bytes до fatal error. Повтора
            // нет: нужен новый START, иначе можно продублировать байты.
            Err(_) => active = false,
        }
        if offset == FRAME_LEN {
            h.sequence = h.sequence.wrapping_add(1);
            h.payload_before += PAYLOAD_LEN as u64;
            h.device_us = timer.get_counter().ticks();
            header = h.encode();
            offset = 0;
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        cortex_m::asm::bkpt();
    }
}
