//! Host-side analysis without any dependency on browser, serial API, or plotting.
use eadc_protocol::{Frame, Header, FLAG_PROCESS_ON_USB_CORE, STRATEGY_MASK};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Default)]
pub struct Statistics {
    pub count: u64,
    pub mean: f64,
    m2: f64,
    pub min: u16,
    pub max: u16,
}

impl Statistics {
    pub fn push(&mut self, sample: u16) {
        if self.count == 0 {
            self.min = sample;
            self.max = sample;
        }
        self.min = self.min.min(sample);
        self.max = self.max.max(sample);
        self.count += 1;
        let delta = sample as f64 - self.mean;
        self.mean += delta / self.count as f64;
        self.m2 += delta * (sample as f64 - self.mean);
    }

    /// Population standard deviation, including noise AND residual ripple.
    pub fn stddev(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            (self.m2 / self.count as f64).max(0.0).sqrt()
        }
    }

    pub fn peak_to_peak(&self) -> u16 {
        self.max - self.min
    }
}

pub struct Analyzer {
    pub frames: u64,
    pub samples: u64,
    pub missing_samples: u64,
    pub missing_frames: u64,
    pub discontinuities: u64,
    pub duplicate_frames: u64,
    pub mode_changes: u64,
    pub last_header: Option<Header>,
    pub interval: Statistics,
    pub recording: Statistics,
    pub mode_recording: Statistics,
    recent: VecDeque<u16>,
    recent_capacity: usize,
}

impl Analyzer {
    pub fn new(recent_capacity: usize) -> Self {
        Self {
            frames: 0,
            samples: 0,
            missing_samples: 0,
            missing_frames: 0,
            discontinuities: 0,
            duplicate_frames: 0,
            mode_changes: 0,
            last_header: None,
            interval: Statistics::default(),
            recording: Statistics::default(),
            mode_recording: Statistics::default(),
            recent: VecDeque::with_capacity(recent_capacity),
            recent_capacity,
        }
    }

    pub fn accept(&mut self, frame: Frame<'_>) {
        let h = frame.header;
        if let Some(last) = self.last_header {
            if h.sequence == last.sequence && h.first_sample == last.first_sample {
                self.duplicate_frames += 1;
                return;
            }
            let expected = last.first_sample + last.sample_count as u64;
            let seq_delta = h.sequence.wrapping_sub(last.sequence);
            let mode_changed = h.flags & STRATEGY_MASK != last.flags & STRATEGY_MASK;
            if mode_changed {
                self.mode_changes += 1;
                self.mode_recording = Statistics::default();
                self.interval = Statistics::default();
            }
            if h.first_sample < expected
                || seq_delta >= 0x80000000
                || h.source != last.source
                || h.sample_rate != last.sample_rate
                || h.sample_format != last.sample_format
                || h.flags & (STRATEGY_MASK | FLAG_PROCESS_ON_USB_CORE)
                    != last.flags & (STRATEGY_MASK | FLAG_PROCESS_ON_USB_CORE)
            {
                self.discontinuities += 1;
                self.recent.clear();
                if !mode_changed {
                    self.mode_recording = Statistics::default();
                }
            } else {
                self.missing_samples += h.first_sample - expected;
                self.missing_frames += seq_delta.saturating_sub(1) as u64;
                if h.first_sample != expected || h.adc_overflows != last.adc_overflows {
                    self.recent.clear();
                }
            }
        }
        self.frames += 1;
        self.samples += h.sample_count as u64;
        for sample in frame.samples() {
            self.interval.push(sample);
            self.recording.push(sample);
            self.mode_recording.push(sample);
            if self.recent_capacity > 0 {
                if self.recent.len() == self.recent_capacity {
                    self.recent.pop_front();
                }
                self.recent.push_back(sample);
            }
        }
        self.last_header = Some(h);
    }

    pub fn take_interval(&mut self) -> Statistics {
        std::mem::take(&mut self.interval)
    }

    /// Per-pixel min/max envelope, retaining spikes instead of selecting every nth point.
    /// Returns only display data; all samples still contribute to statistics.
    pub fn envelope(&self, columns: usize) -> Vec<(u16, u16)> {
        let columns = columns.min(self.recent.len());
        if columns == 0 {
            return Vec::new();
        }
        (0..columns)
            .map(|x| {
                let start = x * self.recent.len() / columns;
                let end = (x + 1) * self.recent.len() / columns;
                self.recent
                    .range(start..end)
                    .fold((u16::MAX, 0), |(min, max), &v| (min.min(v), max.max(v)))
            })
            .collect()
    }

    /// Exact histogram of retained raw samples, not the decimated display envelope.
    pub fn histogram(&self) -> Vec<u32> {
        let mut bins = vec![0; 4096];
        for &v in &self.recent {
            bins[v as usize] += 1;
        }
        bins
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eadc_protocol::{decode, Packet, SampleFormat, ServiceTiming, STRATEGY_MOVING_AVERAGE_16};

    #[test]
    fn known_dc_noise_statistics() {
        let mut s = Statistics::default();
        for value in [999, 1001, 999, 1001] {
            s.push(value);
        }
        assert_eq!(s.mean, 1000.0);
        assert!((s.stddev() - 1.0).abs() < 1e-10);
        assert_eq!(s.peak_to_peak(), 2);
    }

    #[test]
    fn loss_restart_duplicates_and_sequence_wrap() {
        let mut a = Analyzer::new(8);
        let mut p = Packet::new();
        for (sequence, first_sample) in [(u32::MAX, 0), (0, 2), (2, 6), (2, 6), (0, 0)] {
            p.encode(
                Header {
                    sequence,
                    first_sample,
                    sample_rate: 1,
                    ..Header::default()
                },
                &[1000, 1001],
            )
            .unwrap();
            a.accept(decode(p.as_bytes()).unwrap());
        }
        assert_eq!(
            (a.frames, a.samples, a.missing_frames, a.missing_samples),
            (4, 8, 1, 2)
        );
        assert_eq!((a.discontinuities, a.duplicate_frames), (1, 1));
    }

    #[test]
    fn plotting_retains_spike_and_does_not_change_metrics() {
        let mut a = Analyzer::new(8);
        let mut p = Packet::new();
        p.encode(
            Header {
                sample_rate: 1,
                ..Header::default()
            },
            &[1000, 1000, 4095, 1000],
        )
        .unwrap();
        a.accept(decode(p.as_bytes()).unwrap());
        assert_eq!(a.envelope(1), [(1000, 4095)]);
        assert_eq!(a.recording.count, 4);
        assert_eq!(a.histogram()[1000], 3);
        assert_eq!(a.take_interval().count, 4);
        assert_eq!(a.interval.count, 0);
    }

    #[test]
    fn packed_and_u16_frames_produce_the_same_statistics() {
        let samples = [0, 2048, 4095, 1234];
        let mut results = Vec::new();
        for sample_format in [SampleFormat::U16, SampleFormat::Packed12] {
            let mut analyzer = Analyzer::new(8);
            let mut packet = Packet::new();
            packet
                .encode(
                    Header {
                        sample_rate: 500_000,
                        sample_format,
                        ..Header::default()
                    },
                    &samples,
                )
                .unwrap();
            analyzer.accept(decode(packet.as_bytes()).unwrap());
            results.push((
                analyzer.samples,
                analyzer.recording.mean,
                analyzer.recording.stddev(),
                analyzer.histogram(),
            ));
        }
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn strategy_change_resets_recent_signal_without_counting_loss() {
        let mut analyzer = Analyzer::new(8);
        let mut packet = Packet::new();
        for (sequence, first_sample, flags, value) in
            [(0, 0, 0, 100), (1, 2, STRATEGY_MOVING_AVERAGE_16, 200)]
        {
            packet
                .encode(
                    Header {
                        sequence,
                        first_sample,
                        flags,
                        sample_rate: 500_000,
                        sample_format: SampleFormat::Packed12,
                        service_timing: Some(ServiceTiming::default()),
                        ..Header::default()
                    },
                    &[value, value],
                )
                .unwrap();
            analyzer.accept(decode(packet.as_bytes()).unwrap());
        }
        assert_eq!((analyzer.discontinuities, analyzer.missing_samples), (1, 0));
        assert_eq!(analyzer.mode_changes, 1);
        assert_eq!(analyzer.recording.mean, 150.0);
        assert_eq!(
            (analyzer.mode_recording.count, analyzer.mode_recording.mean),
            (2, 200.0)
        );
        assert_eq!(analyzer.histogram()[100], 0);
        assert_eq!(analyzer.histogram()[200], 2);
    }
}
