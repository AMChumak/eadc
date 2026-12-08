//! Core 0 processes raw blocks, encodes packets, and services USB. Core 1
//! never waits for either the DSP or the host; bounded queues expose overload.
use crate::{
    capture_raw::{RawBlock, RawBuffer},
    config::{PACKET_POOL, RAW_QUEUE_SLOTS},
    transport::Pending,
};
use eadc_pipeline::{Continuity, MovingAverage16, Strategy};
use eadc_protocol::Packet;
use heapless::{
    spsc::{Consumer, Producer},
    Deque, Vec,
};
use rp2040_hal::{usb::UsbBus, Timer};
use usb_device::{device::UsbDevice, prelude::UsbDeviceState};
use usbd_serial::SerialPort;

type PacketRef = &'static mut Packet;

pub fn run(
    mut usb: UsbDevice<'_, UsbBus>,
    mut serial: SerialPort<'_, UsbBus>,
    timer: Timer,
    packets: &'static mut [Packet; PACKET_POOL],
    mut raw_free: Producer<'static, RawBuffer, RAW_QUEUE_SLOTS>,
    mut raw_ready: Consumer<'static, RawBlock, RAW_QUEUE_SLOTS>,
) -> ! {
    let mut packet_free: Vec<PacketRef, PACKET_POOL> = Vec::new();
    let mut packet_ready: Deque<PacketRef, PACKET_POOL> = Deque::new();
    for packet in packets.iter_mut() {
        assert!(packet_free.push(packet).is_ok());
    }
    let mut strategy = MovingAverage16::default();
    let mut continuity = Continuity::default();
    let mut output_dropped = 0u32;
    let mut pending: Option<Pending> = None;
    let mut transport_faulted = false;

    loop {
        usb.poll(&mut [&mut serial]);
        let mut ignored = [0u8; 64];
        let _ = serial.read(&mut ignored);
        let connected = usb.state() == UsbDeviceState::Configured && serial.dtr();

        if !connected || transport_faulted {
            if let Some(p) = pending.take() {
                assert!(packet_free.push(p.packet).is_ok());
            }
            if let Some(packet) = packet_ready.pop_front() {
                assert!(packet_free.push(packet).is_ok());
            }
            if !connected {
                transport_faulted = false;
            }
        }

        if let Some(mut block) = raw_ready.dequeue() {
            if continuity.requires_reset(&block.header) {
                strategy.discontinuity();
            }

            let start = timer.get_counter_low();
            strategy.process(block.buffer);
            block.header.processing_us = timer.get_counter_low().wrapping_sub(start);
            if connected && !transport_faulted {
                if let Some(packet) = packet_free.pop() {
                    block.header.dropped_blocks =
                        block.header.dropped_blocks.saturating_add(output_dropped);
                    packet.encode(block.header, block.buffer).unwrap();
                    assert!(packet_ready.push_back(packet).is_ok());
                } else {
                    // Strategy has consumed this block, preserving its state.
                    // The later packet reports the resulting sequence gap.
                    output_dropped = output_dropped.saturating_add(1);
                }
            }
            assert!(raw_free.enqueue(block.buffer).is_ok());
        }

        if connected && !transport_faulted {
            if pending.is_none() {
                pending = packet_ready.pop_front().map(Pending::new);
            }
            if let Some(p) = &mut pending {
                match p.step(&mut serial) {
                    Ok(true) => {
                        let p = pending.take().unwrap();
                        assert!(packet_free.push(p.packet).is_ok());
                    }
                    Ok(false) => {}
                    // CDC may already have buffered part of this write. A
                    // fatal error makes retry unsafe until DTR is reset.
                    Err(_) => transport_faulted = true,
                }
            }
        }
    }
}
