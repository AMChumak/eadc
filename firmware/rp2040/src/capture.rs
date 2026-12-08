//! Source-specific DMA scheduling. Processing and transport queues are independent.
use crate::config::{BLOCK_SAMPLES, QUEUE_SLOTS, SAMPLE_FORMAT, SAMPLE_RATE};
use eadc_pipeline::{Strategy, Timeline};
use eadc_protocol::{Packet, ServiceTiming, Source};
use heapless::spsc::{Consumer, Producer};
use rp2040_hal::{
    adc::AdcFifo,
    dma::{double_buffer, Channel, CH0, CH1},
    Timer,
};

pub type PacketRef = &'static mut Packet;

pub fn run<S: Strategy>(
    mut fifo: AdcFifo<'_, u16>,
    channels: (Channel<CH0>, Channel<CH1>),
    buffers: (
        &'static mut [u16; BLOCK_SAMPLES],
        &'static mut [u16; BLOCK_SAMPLES],
    ),
    timer: Timer,
    mut strategy: S,
    mut control: impl FnMut(u32, &mut S),
    queues: (
        Consumer<'static, PacketRef, QUEUE_SLOTS>,
        Producer<'static, PacketRef, QUEUE_SLOTS>,
    ),
) -> ! {
    let (mut free, mut ready) = queues;
    let (a, b) = buffers;
    let mut transfer = double_buffer::Config::new(channels, fifo.dma_read_target(), a)
        .start()
        .write_next(b);
    let mut timeline = Timeline::default();
    let mut high_water = 0;
    let mut service_timing = ServiceTiming::default();
    fifo.resume();

    loop {
        let (completed, next) = transfer.wait();
        let capture_end_us = timer.get_counter_low();
        if fifo.is_over() {
            timeline.overflow();
            strategy.discontinuity();
        }
        control(capture_end_us, &mut strategy);
        let start = timer.get_counter_low();
        strategy.process(completed);
        let processing_us = timer.get_counter_low().wrapping_sub(start);
        let mut header = timeline.next(BLOCK_SAMPLES, SAMPLE_RATE, Source::Adc);
        header.sample_format = SAMPLE_FORMAT;
        header.flags |= strategy.strategy_flag();
        header.capture_end_us = capture_end_us;
        header.processing_us = processing_us;
        if SAMPLE_FORMAT == eadc_protocol::SampleFormat::Packed12 {
            header.service_timing = Some(service_timing);
        }
        if let Some(packet) = free.dequeue() {
            high_water = high_water.max(ready.len() + 1);
            header.queue_high_water = high_water as u16;
            // Samples are copied once into an explicit LE wire representation.
            // The packet itself then moves between cores only as an owned pointer.
            packet.encode(header, completed).unwrap();
            // Capacity equals the entire packet pool, so dequeueing a free packet
            // guarantees room in ready. A failure is an invariant violation.
            assert!(ready.enqueue(packet).is_ok());
        } else {
            // Drop this complete block; never block acquisition behind a slow host.
            // Strategy has still consumed it, so recursive state stays current.
            timeline.drop_block();
        }
        // The other DMA channel has been collecting while this block was serviced.
        // Requeue only the buffer whose transfer has finished; HAL adds DMA fences.
        transfer = next.write_next(completed);
        let service_us = timer
            .get_counter_low()
            .wrapping_sub(capture_end_us)
            .min(u16::MAX as u32) as u16;
        service_timing.previous_us = service_us;
        service_timing.peak_us = service_timing.peak_us.max(service_us);
    }
}
