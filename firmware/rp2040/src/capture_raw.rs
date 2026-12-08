//! Core 1 owns ADC/DMA. A completed raw buffer moves to Core 0 only after a
//! different free buffer is secured for DMA; the queue transfers ownership.
use crate::config::{BLOCK_SAMPLES, RAW_QUEUE_SLOTS, SAMPLE_FORMAT, SAMPLE_RATE};
use eadc_pipeline::Timeline;
use eadc_protocol::{
    Header, ServiceTiming, Source, FLAG_PROCESS_ON_USB_CORE, STRATEGY_MOVING_AVERAGE_16,
};
use heapless::spsc::{Consumer, Producer};
use rp2040_hal::{
    adc::AdcFifo,
    dma::{double_buffer, Channel, CH0, CH1},
    Timer,
};

pub type RawBuffer = &'static mut [u16; BLOCK_SAMPLES];

pub struct RawBlock {
    pub buffer: RawBuffer,
    pub header: Header,
}

pub fn run(
    mut fifo: AdcFifo<'_, u16>,
    channels: (Channel<CH0>, Channel<CH1>),
    buffers: (RawBuffer, RawBuffer),
    timer: Timer,
    mut free: Consumer<'static, RawBuffer, RAW_QUEUE_SLOTS>,
    mut ready: Producer<'static, RawBlock, RAW_QUEUE_SLOTS>,
) -> ! {
    let (a, b) = buffers;
    let mut transfer = double_buffer::Config::new(channels, fifo.dma_read_target(), a)
        .start()
        .write_next(b);
    let mut timeline = Timeline::default();
    let mut service_timing = ServiceTiming::default();
    let mut high_water = 0;
    fifo.resume();

    loop {
        let (completed, next) = transfer.wait();
        let capture_end_us = timer.get_counter_low();
        if fifo.is_over() {
            timeline.overflow();
        }
        let mut header = timeline.next(BLOCK_SAMPLES, SAMPLE_RATE, Source::Adc);
        header.sample_format = SAMPLE_FORMAT;
        header.flags |= STRATEGY_MOVING_AVERAGE_16 | FLAG_PROCESS_ON_USB_CORE;
        header.capture_end_us = capture_end_us;
        header.service_timing = Some(service_timing);

        if let Some(replacement) = free.dequeue() {
            high_water = high_water.max(ready.len() + 1);
            header.queue_high_water = high_water as u16;
            // Holding a replacement before enqueueing the completed buffer
            // guarantees that DMA cannot overwrite data owned by Core 0.
            assert!(ready
                .enqueue(RawBlock {
                    buffer: completed,
                    header
                })
                .is_ok());
            transfer = next.write_next(replacement);
        } else {
            // Keep DMA running by recycling this completed buffer. Its samples
            // are not processed; Core 0 detects the sequence gap and resets the
            // stateful strategy before processing the next received block.
            timeline.drop_block();
            transfer = next.write_next(completed);
        }

        let service_us = timer
            .get_counter_low()
            .wrapping_sub(capture_end_us)
            .min(u16::MAX as u32) as u16;
        service_timing.previous_us = service_us;
        service_timing.peak_us = service_timing.peak_us.max(service_us);
    }
}
