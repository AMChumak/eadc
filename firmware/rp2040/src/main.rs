#![no_std]
#![no_main]

#[cfg(all(feature = "runtime-filters", feature = "moving-average-16"))]
compile_error!("runtime-filters and moving-average-16 select different strategy configurations");

#[cfg(not(feature = "process-on-usb-core"))]
mod capture;
#[cfg(feature = "process-on-usb-core")]
mod capture_raw;
mod config;
mod transport;
#[cfg(feature = "process-on-usb-core")]
mod usb_core;

use cortex_m::singleton;
use eadc_protocol::Packet;
#[cfg(feature = "runtime-filters")]
use embedded_hal::digital::v2::InputPin;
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

#[cfg(all(not(feature = "runtime-filters"), not(feature = "process-on-usb-core")))]
fn no_mode_control<S: eadc_pipeline::Strategy>(_: u32, _: &mut S) {}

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
    #[cfg(feature = "runtime-filters")]
    let user_button = pins.gpio24.into_pull_up_input();
    #[cfg(feature = "runtime-filters")]
    let mut debouncer =
        eadc_pipeline::ButtonDebouncer::new(user_button.is_low().unwrap(), timer.get_counter_low());
    let mut adc = hal::Adc::new(p.ADC, &mut p.RESETS);
    let dma = p.DMA.split(&mut p.RESETS);

    let allocator = UsbBusAllocator::new(hal::usb::UsbBus::new(
        p.USBCTRL_REGS,
        p.USBCTRL_DPRAM,
        clocks.usb_clock,
        true,
        &mut p.RESETS,
    ));
    let serial = SerialPort::new(&allocator);
    let usb = UsbDeviceBuilder::new(&allocator, UsbVidPid(0x1209, 0x0001))
        .strings(&[StringDescriptors::default()
            .manufacturer("EADC laboratory")
            .product("EADC RP2040 CDC")
            .serial_number("EADC-001")])
        .unwrap()
        .device_class(usbd_serial::USB_CLASS_CDC)
        .build();

    let pool = singleton!(: [Packet; config::PACKET_POOL] = [const { Packet::new() }; config::PACKET_POOL]).unwrap();
    #[cfg(not(feature = "process-on-usb-core"))]
    {
        let mut serial = serial;
        let mut usb = usb;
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
                #[cfg(feature = "runtime-filters")]
                let strategy = eadc_pipeline::SwitchableFilter::default();
                #[cfg(all(not(feature = "runtime-filters"), feature = "moving-average-16"))]
                let strategy = eadc_pipeline::MovingAverage16::default();
                #[cfg(all(not(feature = "runtime-filters"), not(feature = "moving-average-16")))]
                let strategy = eadc_pipeline::Passthrough;
                #[cfg(feature = "runtime-filters")]
                let control = move |now_us: u32, filter: &mut eadc_pipeline::SwitchableFilter| {
                    if debouncer.poll(user_button.is_low().unwrap(), now_us) {
                        filter.cycle();
                    }
                };
                #[cfg(not(feature = "runtime-filters"))]
                let control = no_mode_control;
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
                    control,
                    (free, ready),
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

    #[cfg(feature = "process-on-usb-core")]
    {
        let raw_pool = singleton!(: [[u16; config::BLOCK_SAMPLES]; config::RAW_POOL] = [[0; config::BLOCK_SAMPLES]; config::RAW_POOL]).unwrap();
        let raw_free_queue =
            singleton!(: Queue<capture_raw::RawBuffer, {config::RAW_QUEUE_SLOTS}> = Queue::new())
                .unwrap();
        let raw_ready_queue =
            singleton!(: Queue<capture_raw::RawBlock, {config::RAW_QUEUE_SLOTS}> = Queue::new())
                .unwrap();
        let (mut raw_return, raw_free) = raw_free_queue.split();
        let (raw_ready, raw_received) = raw_ready_queue.split();
        let mut buffers = raw_pool.iter_mut();
        let a = buffers.next().unwrap();
        let b = buffers.next().unwrap();
        for buffer in buffers {
            assert!(raw_return.enqueue(buffer).is_ok());
        }

        let mut multicore = Multicore::new(&mut p.PSM, &mut p.PPB, &mut sio.fifo);
        let capture_timer = timer;
        multicore.cores()[1]
            .spawn(CORE1_STACK.take().unwrap(), move || {
                let fifo = adc
                    .build_fifo()
                    .clock_divider(config::ADC_DIV_INT, 0)
                    .set_channel(&mut adc_pin)
                    .enable_dma()
                    .start_paused();
                capture_raw::run(
                    fifo,
                    (dma.ch0, dma.ch1),
                    (a, b),
                    capture_timer,
                    raw_free,
                    raw_ready,
                );
            })
            .unwrap();

        usb_core::run(usb, serial, timer, pool, raw_return, raw_received);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        cortex_m::asm::bkpt();
    }
}
