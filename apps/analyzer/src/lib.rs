//! Browser adapter. Framing/statistics live in reusable ordinary Rust crates.
mod render;

use eadc_analysis::Analyzer;
use eadc_protocol::{Decoder, Header, Packet, Source, MAX_SAMPLES};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Session {
    decoder: Decoder,
    analyzer: Analyzer,
    bytes: u64,
    previous_bytes: u64,
    previous_samples: u64,
    previous_ms: f64,
    started_ms: f64,
    max_processing_us: u32,
    peak_processing_us: u32,
    peak_observed_service_us: u16,
    demo_ms: f64,
    demo_fraction: f64,
    demo_index: u64,
    demo_sequence: u32,
    demo_dropped: u32,
    rng: u32,
}

#[wasm_bindgen]
impl Session {
    #[wasm_bindgen(constructor)]
    pub fn new(now_ms: f64) -> Self {
        Self {
            decoder: Decoder::new(),
            analyzer: Analyzer::new(16_384),
            bytes: 0,
            previous_bytes: 0,
            previous_samples: 0,
            previous_ms: now_ms,
            started_ms: now_ms,
            max_processing_us: 0,
            peak_processing_us: 0,
            peak_observed_service_us: 0,
            demo_ms: now_ms,
            demo_fraction: 0.0,
            demo_index: 0,
            demo_sequence: 0,
            demo_dropped: 0,
            rng: 0xeadc1234,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.bytes += bytes.len() as u64;
        let analyzer = &mut self.analyzer;
        let max_processing_us = &mut self.max_processing_us;
        let peak_processing_us = &mut self.peak_processing_us;
        let peak_observed_service_us = &mut self.peak_observed_service_us;
        self.decoder.feed(bytes, |frame| {
            *max_processing_us = (*max_processing_us).max(frame.header.processing_us);
            *peak_processing_us = (*peak_processing_us).max(frame.header.processing_us);
            if let Some(timing) = frame.header.service_timing {
                *peak_observed_service_us = (*peak_observed_service_us).max(timing.previous_us);
            }
            analyzer.accept(frame);
        });
    }

    /// Simulates a noisy DC source at 500 kS/s. Uses exactly the same framing and
    /// decoder as hardware. Browser scheduling delays are reflected as demo drops.
    pub fn demo_tick(&mut self, now_ms: f64) {
        self.demo_fraction += (now_ms - self.demo_ms).max(0.0) * 500.0;
        self.demo_ms = now_ms;
        let blocks = (self.demo_fraction / MAX_SAMPLES as f64) as u32;
        self.demo_fraction -= blocks as f64 * MAX_SAMPLES as f64;
        let skipped = blocks.saturating_sub(32);
        self.demo_sequence = self.demo_sequence.wrapping_add(skipped);
        self.demo_index += skipped as u64 * MAX_SAMPLES as u64;
        self.demo_dropped = self.demo_dropped.saturating_add(skipped);
        let mut packet = Packet::new();
        let mut samples = [0u16; MAX_SAMPLES];
        for _ in 0..blocks.min(32) {
            for value in &mut samples {
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 17;
                self.rng ^= self.rng << 5;
                *value = (2046 + self.rng % 5) as u16;
            }
            packet
                .encode(
                    Header {
                        source: Source::Synthetic,
                        sequence: self.demo_sequence,
                        first_sample: self.demo_index,
                        sample_rate: 500_000,
                        dropped_blocks: self.demo_dropped,
                        ..Header::default()
                    },
                    &samples,
                )
                .unwrap();
            // Deliberately split header/payload: demo also exercises stream framing.
            self.feed(&packet.as_bytes()[..19]);
            self.feed(&packet.as_bytes()[19..]);
            self.demo_index += MAX_SAMPLES as u64;
            self.demo_sequence = self.demo_sequence.wrapping_add(1);
        }
    }

    pub fn report(&mut self, now_ms: f64) -> Report {
        let seconds = ((now_ms - self.previous_ms) / 1000.0).max(0.001);
        let s = self.analyzer.take_interval();
        let cumulative = self.analyzer.recording;
        let mode_cumulative = self.analyzer.mode_recording;
        let h = self.analyzer.last_header.unwrap_or_default();
        let report = Report {
            elapsed_s: (now_ms - self.started_ms) / 1000.0,
            bytes_per_s: (self.bytes - self.previous_bytes) as f64 / seconds,
            samples_per_s: (self.analyzer.samples - self.previous_samples) as f64 / seconds,
            average_samples_per_s: self.analyzer.samples as f64
                / ((now_ms - self.started_ms) / 1000.0).max(0.001),
            average_bytes_per_s: self.bytes as f64
                / ((now_ms - self.started_ms) / 1000.0).max(0.001),
            frames: self.analyzer.frames as f64,
            samples: self.analyzer.samples as f64,
            bytes: self.bytes as f64,
            missing_samples: self.analyzer.missing_samples as f64,
            missing_frames: self.analyzer.missing_frames as f64,
            discontinuities: self.analyzer.discontinuities as f64,
            mode_changes: self.analyzer.mode_changes as f64,
            duplicates: self.analyzer.duplicate_frames as f64,
            rejected: self.decoder.rejected as f64,
            discarded_bytes: self.decoder.discarded_bytes as f64,
            mean: s.mean,
            stddev: s.stddev(),
            peak_to_peak: s.peak_to_peak(),
            interval_samples: s.count as f64,
            recording_mean: cumulative.mean,
            recording_stddev: cumulative.stddev(),
            recording_peak_to_peak: cumulative.peak_to_peak(),
            mode_samples: mode_cumulative.count as f64,
            mode_mean: mode_cumulative.mean,
            mode_stddev: mode_cumulative.stddev(),
            mode_peak_to_peak: mode_cumulative.peak_to_peak(),
            source: if self.analyzer.last_header.is_some() {
                h.source as u8
            } else {
                255
            },
            nominal_rate: h.sample_rate,
            sample_format_version: if self.analyzer.last_header.is_some() {
                h.sample_format.version()
            } else {
                0
            },
            protocol_version: if h.service_timing.is_some() {
                eadc_protocol::TIMED_PACKED12_VERSION
            } else if self.analyzer.last_header.is_some() {
                h.sample_format.version()
            } else {
                0
            },
            service_previous_us: h.service_timing.unwrap_or_default().previous_us,
            service_peak_us: h.service_timing.unwrap_or_default().peak_us,
            peak_observed_service_us: self.peak_observed_service_us,
            device_dropped: h.dropped_blocks,
            adc_overflows: h.adc_overflows,
            flags: h.flags,
            queue_high_water: h.queue_high_water,
            max_processing_us: self.max_processing_us,
            peak_processing_us: self.peak_processing_us,
        };
        self.max_processing_us = 0;
        self.previous_ms = now_ms;
        self.previous_bytes = self.bytes;
        self.previous_samples = self.analyzer.samples;
        report
    }

    pub fn envelope(&self, columns: usize) -> Vec<u16> {
        self.analyzer
            .envelope(columns.min(2048))
            .into_iter()
            .flat_map(|(min, max)| [min, max])
            .collect()
    }

    pub fn histogram(&self) -> Vec<u32> {
        self.analyzer.histogram()
    }
}

#[wasm_bindgen]
pub struct Report {
    pub elapsed_s: f64,
    pub bytes_per_s: f64,
    pub samples_per_s: f64,
    pub average_samples_per_s: f64,
    pub average_bytes_per_s: f64,
    pub frames: f64,
    pub samples: f64,
    pub bytes: f64,
    pub missing_samples: f64,
    pub missing_frames: f64,
    pub discontinuities: f64,
    pub mode_changes: f64,
    pub duplicates: f64,
    pub rejected: f64,
    pub discarded_bytes: f64,
    pub mean: f64,
    pub stddev: f64,
    pub peak_to_peak: u16,
    pub interval_samples: f64,
    pub recording_mean: f64,
    pub recording_stddev: f64,
    pub recording_peak_to_peak: u16,
    pub mode_samples: f64,
    pub mode_mean: f64,
    pub mode_stddev: f64,
    pub mode_peak_to_peak: u16,
    pub source: u8,
    pub nominal_rate: u32,
    pub sample_format_version: u8,
    pub protocol_version: u8,
    pub service_previous_us: u16,
    pub service_peak_us: u16,
    pub peak_observed_service_us: u16,
    pub device_dropped: u32,
    pub adc_overflows: u32,
    pub flags: u16,
    pub queue_high_water: u16,
    pub max_processing_us: u32,
    pub peak_processing_us: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_runs_through_wire_decoder_and_reports_known_noise() {
        let mut s = Session::new(0.0);
        for i in 1..=100 {
            s.demo_tick(i as f64 * 10.0);
        }
        let r = s.report(1000.0);
        assert_eq!(r.source, Source::Synthetic as u8);
        assert_eq!(r.sample_format_version, 1);
        assert!(r.samples_per_s > 499_000.0);
        assert_eq!(r.rejected, 0.0);
        assert_eq!(r.missing_samples, 0.0);
        assert!((r.mean - 2048.0).abs() < 0.02);
        assert!((r.stddev - 2.0_f64.sqrt()).abs() < 0.02);
        assert_eq!(r.peak_to_peak, 4);
    }

    #[test]
    fn demo_scheduler_stall_is_visible_as_loss() {
        let mut s = Session::new(0.0);
        s.demo_tick(10.0);
        s.demo_tick(1000.0);
        let r = s.report(1000.0);
        assert!(r.missing_samples > 400_000.0);
        assert!(r.device_dropped > 0);
    }

    #[test]
    fn packed_frame_reports_its_format_and_codes() {
        let mut s = Session::new(0.0);
        let mut packet = Packet::new();
        packet
            .encode(
                Header {
                    sample_rate: 500_000,
                    sample_format: eadc_protocol::SampleFormat::Packed12,
                    ..Header::default()
                },
                &[0, 2048, 4095, 1234],
            )
            .unwrap();
        s.feed(packet.as_bytes());
        let r = s.report(1000.0);
        assert_eq!(r.sample_format_version, 2);
        assert_eq!(r.samples, 4.0);
        assert_eq!(r.rejected, 0.0);
        assert_eq!(r.recording_peak_to_peak, 4095);
    }

    #[test]
    fn timed_frame_reports_service_and_cumulative_processing_peak() {
        let mut s = Session::new(0.0);
        let mut packet = Packet::new();
        packet
            .encode(
                Header {
                    sample_rate: 500_000,
                    sample_format: eadc_protocol::SampleFormat::Packed12,
                    processing_us: 24,
                    service_timing: Some(eadc_protocol::ServiceTiming {
                        previous_us: 145,
                        peak_us: 180,
                    }),
                    ..Header::default()
                },
                &[1024, 2048],
            )
            .unwrap();
        s.feed(packet.as_bytes());
        let r = s.report(1000.0);
        assert_eq!(r.protocol_version, 3);
        assert_eq!(r.sample_format_version, 2);
        assert_eq!((r.service_previous_us, r.service_peak_us), (145, 180));
        assert_eq!(r.peak_observed_service_us, 145);
        assert_eq!(r.peak_processing_us, 24);
    }

    #[test]
    fn report_separates_current_filter_from_whole_recording() {
        let mut session = Session::new(0.0);
        let mut packet = Packet::new();
        for (sequence, first_sample, flags, code) in [
            (0, 0, 0, 100),
            (1, 2, eadc_protocol::STRATEGY_EMA_QUARTER, 200),
        ] {
            packet
                .encode(
                    Header {
                        sequence,
                        first_sample,
                        flags,
                        sample_rate: 500_000,
                        sample_format: eadc_protocol::SampleFormat::Packed12,
                        service_timing: Some(eadc_protocol::ServiceTiming::default()),
                        ..Header::default()
                    },
                    &[code, code],
                )
                .unwrap();
            session.feed(packet.as_bytes());
        }
        let report = session.report(1000.0);
        assert_eq!(report.mode_changes, 1.0);
        assert_eq!(report.mode_samples, 2.0);
        assert_eq!(report.mode_mean, 200.0);
        assert_eq!(report.recording_mean, 150.0);
        assert_eq!(
            report.flags & eadc_protocol::STRATEGY_MASK,
            eadc_protocol::STRATEGY_EMA_QUARTER
        );
    }
}
