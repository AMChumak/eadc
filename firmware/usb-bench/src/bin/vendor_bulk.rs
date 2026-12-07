#![no_std]
#![no_main]

use cortex_m::singleton;
use eadc_usb_bench_protocol::{
    crc32, payload, Header, StartDecoder, BOOT, FRAME_LEN, HEADER_LEN, PAYLOAD_LEN, STOP,
};
use rp2040_hal::{self as hal, clocks::Clock, pac};
use usb_device::{class_prelude::*, prelude::*, UsbError};

#[link_section = ".boot2"]
#[used]
#[no_mangle]
pub static BOOT2_FIRMWARE: [u8; 256] = rp2040_boot2::BOOT_LOADER_GENERIC_03H;

struct VendorBulk<'a, B: UsbBus> {
    interface: InterfaceNumber,
    input: EndpointIn<'a, B>,
    output: EndpointOut<'a, B>,
}
impl<'a, B: UsbBus> VendorBulk<'a, B> {
    fn new(alloc: &'a UsbBusAllocator<B>) -> Self {
        Self {
            interface: alloc.interface(),
            input: alloc.bulk(64),
            output: alloc.bulk(64),
        }
    }
    fn write(&self, bytes: &[u8]) -> usb_device::Result<usize> {
        self.input.write(bytes)
    }
    fn read(&self, bytes: &mut [u8]) -> usb_device::Result<usize> {
        self.output.read(bytes)
    }
}
impl<B: UsbBus> UsbClass<B> for VendorBulk<'_, B> {
    fn get_configuration_descriptors(
        &self,
        writer: &mut DescriptorWriter,
    ) -> usb_device::Result<()> {
        writer.interface(self.interface, 0xff, 0, 0)?;
        writer.endpoint(&self.input)?;
        writer.endpoint(&self.output)?;
        Ok(())
    }
}

fn match_command(byte: u8, command: &[u8; 8], matched: &mut usize) -> bool {
    *matched = if byte == command[*matched] {
        *matched + 1
    } else {
        usize::from(byte == command[0])
    };
    if *matched == command.len() {
        *matched = 0;
        true
    } else {
        false
    }
}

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
    let data = singleton!(: [u8; PAYLOAD_LEN] = payload()).unwrap();
    let payload_crc = crc32(data);
    let mut bulk = VendorBulk::new(&allocator);
    let mut usb = UsbDeviceBuilder::new(&allocator, UsbVidPid(0x1209, 0x0002))
        .strings(&[StringDescriptors::default()
            .manufacturer("EADC laboratory")
            .product("EADC USB Bulk Bench")
            .serial_number("EADC-BULK-001")])
        .unwrap()
        .device_class(0)
        .build();
    let mut h = Header {
        payload_crc,
        tx_buffer: 64, // Один USB endpoint-буфер; нет CDC-очереди.
        system_hz: clocks.system_clock.freq().to_Hz(),
        write_chunk: 64,
        firmware_commit: env!("FIRMWARE_COMMIT").as_bytes().try_into().unwrap(),
        firmware_dirty: env!("FIRMWARE_DIRTY") == "true",
        ..Header::default()
    };
    let mut start = StartDecoder::default();
    let mut boot_matched = 0;
    let mut stop_matched = 0;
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
        usb.poll(&mut [&mut bulk]);
        let connected = usb.state() == UsbDeviceState::Configured;
        if !connected {
            active = false;
            start = StartDecoder::default();
            boot_matched = 0;
            stop_matched = 0;
        }
        let mut input = [0; 64];
        if let Ok(n) = bulk.read(&mut input) {
            for &byte in &input[..n] {
                if match_command(byte, BOOT, &mut boot_matched) && connected {
                    hal::rom_data::reset_to_usb_boot(0, 0);
                    loop {
                        cortex_m::asm::wfi();
                    }
                }
                if match_command(byte, STOP, &mut stop_matched) {
                    active = false;
                }
                if let Some(id) = start.push(byte) {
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
        let bytes = if offset < HEADER_LEN {
            &header[offset..]
        } else {
            &data[offset - HEADER_LEN..]
        };
        let bytes = &bytes[..bytes.len().min(64)];
        h.write_calls = h.write_calls.wrapping_add(1);
        match bulk.write(bytes) {
            Ok(n) => offset += n,
            Err(UsbError::WouldBlock) => h.would_block = h.would_block.wrapping_add(1),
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
