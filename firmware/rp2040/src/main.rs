#![no_std]
#![no_main]

mod capture;
mod config;
mod transport;

use cortex_m::singleton;
use eadc_protocol::Packet;
use heapless::spsc::Queue;
use rp2040_hal::{
    self as hal,
    adc::AdcPin,
    dma::DMAExt,
    multicore::{Multicore, Stack},
    pac,
};
use usb_device::{bus::UsbBusAllocator, prelude::*};
use usbd_serial::SerialPort;

#[link_section = ".boot2"]
#[used]
#[no_mangle]
pub static BOOT2_FIRMWARE: [u8; 256] = rp2040_boot2::BOOT_LOADER_GENERIC_03H;

static CORE1_STACK: Stack<4096> = Stack::new();

// HAL entry releases hardware spinlocks before the first critical section,
// including when launched from a debugger or a previous firmware image.
#[hal::entry]
fn main() -> ! {
    let mut p = pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(p.WATCHDOG);
    let clocks = hal::clocks::init_clocks_and_plls(
        config::XOSC_HZ,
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
    let mut sio = hal::Sio::new(p.SIO);
    let pins = hal::gpio::Pins::new(p.IO_BANK0, p.PADS_BANK0, sio.gpio_bank0, &mut p.RESETS);
    let mut adc_pin = AdcPin::new(config::adc_pin!(pins)).unwrap();
    let mut adc = hal::Adc::new(p.ADC, &mut p.RESETS);
    let dma = p.DMA.split(&mut p.RESETS);

    let allocator = UsbBusAllocator::new(hal::usb::UsbBus::new(
        p.USBCTRL_REGS,
        p.USBCTRL_DPRAM,
        clocks.usb_clock,
        true,
        &mut p.RESETS,
    ));
    let mut serial = SerialPort::new(&allocator);
    let mut usb = UsbDeviceBuilder::new(&allocator, UsbVidPid(0x1209, 0x0001))
        .strings(&[StringDescriptors::default()
            .manufacturer("EADC laboratory")
            .product("EADC RP2040 CDC")
            .serial_number("EADC-001")])
        .unwrap()
        .device_class(usbd_serial::USB_CLASS_CDC)
        .build();

    let pool = singleton!(: [Packet; config::PACKET_POOL] = [const { Packet::new() }; config::PACKET_POOL]).unwrap();
    let free_queue =
        singleton!(: Queue<capture::PacketRef, {config::QUEUE_SLOTS}> = Queue::new()).unwrap();
    let ready_queue =
        singleton!(: Queue<capture::PacketRef, {config::QUEUE_SLOTS}> = Queue::new()).unwrap();
    let (mut return_packet, free) = free_queue.split();
    let (ready, mut received) = ready_queue.split();
    for packet in pool.iter_mut() {
        assert!(return_packet.enqueue(packet).is_ok());
    }
    let a = singleton!(: [u16; config::BLOCK_SAMPLES] = [0; config::BLOCK_SAMPLES]).unwrap();
    let b = singleton!(: [u16; config::BLOCK_SAMPLES] = [0; config::BLOCK_SAMPLES]).unwrap();

    // ADC and its pin are moved into the core-1 closure. FIFO's borrow remains
    // entirely inside that closure; no stolen peripheral or aliased DMA memory.
    let mut multicore = Multicore::new(&mut p.PSM, &mut p.PPB, &mut sio.fifo);
    multicore.cores()[1]
        .spawn(CORE1_STACK.take().unwrap(), move || {
            #[cfg(feature = "moving-average-16")]
            let strategy = eadc_pipeline::MovingAverage16::default();
            #[cfg(not(feature = "moving-average-16"))]
            let strategy = eadc_pipeline::Passthrough;
            let fifo = adc
                .build_fifo()
                .clock_divider(config::ADC_DIV_INT, 0)
                .set_channel(&mut adc_pin)
                .enable_dma()
                .start_paused();
            capture::run(
                fifo,
                (dma.ch0, dma.ch1),
                (a, b),
                timer,
                strategy,
                free,
                ready,
            );
        })
        .unwrap();

    let mut pending: Option<transport::Pending> = None;
    let mut transport_faulted = false;
    loop {
        usb.poll(&mut [&mut serial]);
        // No host commands yet. Drain OUT so an accidental write cannot clog CDC.
        let mut ignored = [0u8; 64];
        let _ = serial.read(&mut ignored);
        let connected = usb.state() == UsbDeviceState::Configured && serial.dtr();
        if !connected || transport_faulted {
            if let Some(p) = pending.take() {
                assert!(return_packet.enqueue(p.packet).is_ok());
            }
            if let Some(packet) = received.dequeue() {
                assert!(return_packet.enqueue(packet).is_ok());
            }
            if !connected {
                transport_faulted = false;
            }
            continue;
        }
        if pending.is_none() {
            pending = received.dequeue().map(transport::Pending::new);
        }
        if let Some(p) = &mut pending {
            match p.step(&mut serial) {
                Ok(true) => {
                    let p = pending.take().unwrap();
                    assert!(return_packet.enqueue(p.packet).is_ok());
                }
                Ok(false) => {}
                // SerialPort::write may buffer data BEFORE returning a fatal
                // flush error. Retrying that slice could duplicate bytes.
                // Stop delivery until DTR/connection is reset; acquisition and
                // USB polling continue. Only WouldBlock is safe to retry.
                Err(_) => transport_faulted = true,
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        cortex_m::asm::bkpt();
    }
}
