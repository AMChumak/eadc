use eadc_usb_bench_protocol::{Header, PAYLOAD_LEN};
use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Counters {
    pub wire_bytes: u64,
    pub frames: u64,
    pub missing_frames: u64,
    pub duplicates: u64,
    pub discontinuities: u64,
    pub offset_errors: u64,
    pub stale_frames: u64,
    pub config_changes: u64,
}
impl Counters {
    pub fn payload_bytes(&self) -> u64 {
        self.frames * PAYLOAD_LEN as u64
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub firmware_commit: String,
    pub firmware_dirty: bool,
    pub system_hz: u32,
    pub tx_buffer: u32,
    pub write_chunk: u32,
    pub payload_bytes: usize,
    pub header_bytes: usize,
}
impl From<&Header> for Device {
    fn from(h: &Header) -> Self {
        Self {
            firmware_commit: String::from_utf8_lossy(&h.firmware_commit).into_owned(),
            firmware_dirty: h.firmware_dirty,
            system_hz: h.system_hz,
            tx_buffer: h.tx_buffer,
            write_chunk: h.write_chunk,
            payload_bytes: PAYLOAD_LEN,
            header_bytes: eadc_usb_bench_protocol::HEADER_LEN,
        }
    }
}

pub struct Tracker {
    pub counts: Counters,
    pub device: Option<Device>,
    pub first: Option<Header>,
    pub last: Option<Header>,
    stream: u32,
    skip_first: bool,
}
impl Tracker {
    pub fn new(stream: u32) -> Self {
        Self {
            counts: Counters::default(),
            device: None,
            first: None,
            last: None,
            stream,
            skip_first: true,
        }
    }
    pub fn accept(&mut self, h: Header) {
        if h.stream_id != self.stream {
            self.counts.stale_frames += 1;
            return;
        }
        let config = Device::from(&h);
        if let Some(device) = &self.device {
            if device != &config {
                self.counts.config_changes += 1;
            }
        } else {
            self.device = Some(config);
        }
        if self.skip_first {
            self.skip_first = false;
            self.last = Some(h);
            return;
        }
        if let Some(last) = &self.last {
            let delta = h.sequence.wrapping_sub(last.sequence);
            if delta == 0 {
                self.counts.duplicates += 1;
                return;
            }
            if delta >= 0x80000000 || h.device_us <= last.device_us {
                self.counts.discontinuities += 1;
            } else {
                self.counts.missing_frames += delta.saturating_sub(1) as u64;
                if last
                    .payload_before
                    .checked_add(delta as u64 * PAYLOAD_LEN as u64)
                    != Some(h.payload_before)
                {
                    self.counts.offset_errors += 1;
                }
            }
        }
        if self.first.is_none() {
            self.first = Some(h.clone());
        }
        self.counts.frames += 1;
        self.last = Some(h);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Interval {
    pub trial: usize,
    pub elapsed_s: f64,
    pub interval_s: f64,
    pub payload_bytes: u64,
    pub wire_bytes: u64,
    pub payload_bytes_per_s: f64,
    pub wire_bytes_per_s: f64,
    pub frames: u64,
    pub missing_frames: u64,
    pub partial_interval: bool,
}
pub fn interval(
    trial: usize,
    elapsed: f64,
    previous_time: f64,
    current: &Counters,
    previous: &Counters,
    partial: bool,
) -> Interval {
    let seconds = (elapsed - previous_time).max(1e-9);
    let payload = current.payload_bytes() - previous.payload_bytes();
    let wire = current.wire_bytes - previous.wire_bytes;
    Interval {
        trial,
        elapsed_s: elapsed,
        interval_s: seconds,
        payload_bytes: payload,
        wire_bytes: wire,
        payload_bytes_per_s: payload as f64 / seconds,
        wire_bytes_per_s: wire as f64 / seconds,
        frames: current.frames - previous.frames,
        missing_frames: current.missing_frames - previous.missing_frames,
        partial_interval: partial,
    }
}

#[derive(Debug, Serialize)]
pub struct Trial {
    pub trial: usize,
    pub stream_id: u32,
    pub elapsed_s: f64,
    pub complete: bool,
    pub integrity_ok: bool,
    pub error: Option<String>,
    pub counts: Counters,
    pub device: Option<Device>,
    pub payload_bytes_per_s: f64,
    pub wire_bytes_per_s: f64,
    pub minimum_full_interval_payload_bytes_per_s: Option<f64>,
    pub header_errors: u64,
    pub payload_errors: u64,
    pub discarded_bytes: u64,
    pub trailing_partial_bytes: usize,
    pub read_calls: u64,
    pub read_timeouts: u64,
    pub maximum_read_gap_ms: f64,
    pub validation_wall_fraction: f64,
    pub device_would_block_delta: u32,
    pub device_write_calls_delta: u32,
    pub device_max_poll_gap_us: u32,
    pub device_payload_progress_bytes_per_s: Option<f64>,
    pub intervals: Vec<Interval>,
}
impl Trial {
    pub fn valid(&self) -> bool {
        self.complete && self.integrity_ok && self.error.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn h(seq: u32) -> Header {
        Header {
            stream_id: 7,
            sequence: seq,
            payload_before: seq as u64 * PAYLOAD_LEN as u64,
            device_us: seq as u64 * 1000 + 1,
            ..Header::default()
        }
    }
    #[test]
    fn gaps_duplicates_streams_offsets_and_configuration_are_distinct() {
        let mut t = Tracker::new(7);
        t.accept(h(0));
        t.accept(h(1));
        t.accept(h(3));
        t.accept(h(3));
        let mut stale = h(4);
        stale.stream_id = 8;
        t.accept(stale);
        let mut broken = h(4);
        broken.payload_before += 1;
        broken.tx_buffer = 999;
        t.accept(broken);
        t.accept(h(0));
        assert_eq!(
            (
                t.counts.frames,
                t.counts.missing_frames,
                t.counts.duplicates
            ),
            (4, 1, 1)
        );
        assert_eq!(
            (
                t.counts.stale_frames,
                t.counts.offset_errors,
                t.counts.config_changes
            ),
            (1, 1, 1)
        );
        assert_eq!(t.counts.discontinuities, 1);
    }
    #[test]
    fn rates_use_actual_elapsed_and_count_payload_separately() {
        let before = Counters::default();
        let after = Counters {
            frames: 10,
            wire_bytes: 42_240,
            ..Counters::default()
        };
        let row = interval(1, 2.0, 0.0, &after, &before, false);
        assert_eq!(row.payload_bytes_per_s, 20_480.0);
        assert_eq!(row.wire_bytes_per_s, 21_120.0);
    }
}
