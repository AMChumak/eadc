use eadc_usb_bench_analysis::Tracker;
use eadc_usb_bench_protocol::{Decoder, HEADER_LEN, PAYLOAD_LEN, START, STOP};
use serde_json::json;
use std::fmt::Write;
use wasm_bindgen::prelude::*;

/// Общий декодер и учёт целостности для WebSerial и WebUSB.
#[wasm_bindgen]
pub struct BenchDecoder {
    decoder: Decoder,
    tracker: Tracker,
    stream_id: u32,
    warmup_frames: u64,
    measuring: bool,
    wire_bytes: u64,
    read_calls: u64,
    base_header_errors: u64,
    base_payload_errors: u64,
    base_discarded_bytes: u64,
}

#[wasm_bindgen]
impl BenchDecoder {
    #[wasm_bindgen(constructor)]
    pub fn new(stream_id: u32) -> Self {
        Self {
            decoder: Decoder::new(),
            tracker: Tracker::new(stream_id),
            stream_id,
            warmup_frames: 0,
            measuring: false,
            wire_bytes: 0,
            read_calls: 0,
            base_header_errors: 0,
            base_payload_errors: 0,
            base_discarded_bytes: 0,
        }
    }

    pub fn feed(&mut self, input: &[u8]) {
        if self.measuring {
            self.wire_bytes += input.len() as u64;
            self.read_calls += 1;
        }
        let id = self.stream_id;
        let measuring = self.measuring;
        let seen = &mut self.warmup_frames;
        let tracker = &mut self.tracker;
        self.decoder.feed(input, |header| {
            if header.stream_id == id {
                *seen += 1;
            }
            if measuring {
                tracker.accept(header);
            }
        });
    }

    /// Начать окно замера; первый полный кадр после границы исключается.
    pub fn begin(&mut self) {
        self.tracker = Tracker::new(self.stream_id);
        self.base_header_errors = self.decoder.header_errors;
        self.base_payload_errors = self.decoder.payload_errors;
        self.base_discarded_bytes = self.decoder.discarded_bytes;
        self.wire_bytes = 0;
        self.read_calls = 0;
        self.measuring = true;
    }

    pub fn end(&mut self) {
        self.measuring = false;
    }

    pub fn warmup_frames(&self) -> f64 {
        self.warmup_frames as f64
    }

    pub fn snapshot_json(&self) -> String {
        let counts = &self.tracker.counts;
        let first = self.tracker.first.as_ref();
        let last = self.tracker.last.as_ref();
        let (would_block_delta, write_calls_delta, device_progress_bps) =
            if let (Some(a), Some(b)) = (first, last) {
                let elapsed_us = b.device_us.saturating_sub(a.device_us);
                (
                    b.would_block.wrapping_sub(a.would_block),
                    b.write_calls.wrapping_sub(a.write_calls),
                    if elapsed_us > 0 {
                        Some(
                            (b.payload_before.saturating_sub(a.payload_before)) as f64
                                * 1_000_000.0
                                / elapsed_us as f64,
                        )
                    } else {
                        None
                    },
                )
            } else {
                (0, 0, None)
            };
        let header_errors = self.decoder.header_errors - self.base_header_errors;
        let payload_errors = self.decoder.payload_errors - self.base_payload_errors;
        let discarded_bytes = self.decoder.discarded_bytes - self.base_discarded_bytes;
        json!({
            "stream_id": self.stream_id,
            "warmup_frames": self.warmup_frames,
            "payload_bytes": counts.payload_bytes(),
            "wire_bytes": self.wire_bytes,
            "read_calls": self.read_calls,
            "counts": counts,
            "device": self.tracker.device,
            "header_errors": header_errors,
            "payload_errors": payload_errors,
            "discarded_bytes": discarded_bytes,
            "trailing_partial_bytes": self.decoder.pending_bytes(),
            "device_would_block_delta": would_block_delta,
            "device_write_calls_delta": write_calls_delta,
            "device_max_poll_gap_us": last.map(|h| h.max_poll_gap_us).unwrap_or(0),
            "device_payload_progress_bytes_per_s": device_progress_bps,
            "integrity_ok": counts.frames > 0 && counts.missing_frames == 0
                && counts.duplicates == 0 && counts.discontinuities == 0
                && counts.offset_errors == 0 && counts.stale_frames == 0
                && counts.config_changes == 0 && header_errors == 0
                && payload_errors == 0 && discarded_bytes == 0,
        })
        .to_string()
    }
}

#[wasm_bindgen]
pub fn start_command(stream_id: u32) -> Vec<u8> {
    [START.as_slice(), &stream_id.to_le_bytes()].concat()
}

#[wasm_bindgen]
pub fn stop_command() -> Vec<u8> {
    STOP.to_vec()
}

#[wasm_bindgen]
pub fn frame_bytes() -> usize {
    HEADER_LEN + PAYLOAD_LEN
}

/// Компактный график секундной скорости для сохранённого отчёта.
#[wasm_bindgen]
pub fn render_svg(payload_rates: &[f64], wire_rates: &[f64]) -> String {
    let len = payload_rates.len().min(wire_rates.len());
    let maximum = payload_rates
        .iter()
        .chain(wire_rates)
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .fold(1_000_000.0f64, f64::max)
        * 1.1;
    let mut svg = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1100\" height=\"390\" viewBox=\"0 0 1100 390\"><rect width=\"1100\" height=\"390\" fill=\"#0e1e2c\"/><g stroke=\"#294459\" fill=\"none\">",
    );
    for y in [50, 125, 200, 275, 350] {
        let _ = write!(svg, "<path d=\"M60 {y}H1080\"/>");
    }
    svg.push_str("</g><g fill=\"#a9c5de\" font-family=\"sans-serif\" font-size=\"14\"><text x=\"60\" y=\"30\">Скорость, МБ/с (полные интервалы ~1 с)</text>");
    for (i, y) in [50, 125, 200, 275, 350].iter().enumerate() {
        let label = maximum * (1.0 - i as f64 / 4.0) / 1e6;
        let _ = write!(svg, "<text x=\"5\" y=\"{}\">{label:.2}</text>", y + 5);
    }
    svg.push_str("<text x=\"820\" y=\"30\" fill=\"#45dbc0\">Payload</text><text x=\"930\" y=\"30\" fill=\"#69a9ff\">API bytes</text></g>");
    for (rates, color) in [(payload_rates, "#45dbc0"), (wire_rates, "#69a9ff")] {
        let mut path = String::new();
        for (i, rate) in rates.iter().take(len).enumerate() {
            if !rate.is_finite() || *rate < 0.0 {
                continue;
            }
            let x = 60.0 + i as f64 * 1020.0 / (len.saturating_sub(1).max(1)) as f64;
            let y = 350.0 - rate.min(maximum) * 300.0 / maximum;
            let _ = write!(
                path,
                "{}{:0.2},{:0.2}",
                if path.is_empty() { 'M' } else { 'L' },
                x,
                y
            );
        }
        let _ = write!(
            svg,
            "<path d=\"{path}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\"/>"
        );
    }
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use eadc_usb_bench_protocol::{crc32, payload, Header};

    fn frame(id: u32, seq: u32) -> Vec<u8> {
        let h = Header {
            stream_id: id,
            sequence: seq,
            payload_before: seq as u64 * PAYLOAD_LEN as u64,
            device_us: seq as u64 * 1000 + 1,
            payload_crc: crc32(&payload()),
            firmware_commit: *b"0123456789012345678901234567890123456789",
            ..Header::default()
        };
        [h.encode().as_slice(), &payload()].concat()
    }

    #[test]
    fn warmup_boundary_fragmentation_and_gap_are_counted() {
        let mut d = BenchDecoder::new(7);
        d.feed(&frame(7, 0));
        assert_eq!(d.warmup_frames(), 1.0);
        d.begin();
        let f = frame(7, 1);
        d.feed(&f[..100]);
        d.feed(&f[100..]); // Первый кадр после границы не учитывается.
        d.feed(&frame(7, 3));
        let snap: serde_json::Value = serde_json::from_str(&d.snapshot_json()).unwrap();
        assert_eq!(snap["counts"]["frames"], 1);
        assert_eq!(snap["counts"]["missing_frames"], 1);
        assert_eq!(snap["integrity_ok"], false);
        assert_eq!(snap["wire_bytes"], (2 * frame_bytes()) as u64);
    }

    #[test]
    fn wrong_nonce_and_corruption_invalidate_run() {
        let mut d = BenchDecoder::new(9);
        d.begin();
        d.feed(&frame(8, 0));
        d.feed(&frame(9, 0));
        d.feed(&frame(9, 1));
        let mut bad = frame(9, 2);
        bad[HEADER_LEN + 10] ^= 1;
        d.feed(&bad);
        let snap: serde_json::Value = serde_json::from_str(&d.snapshot_json()).unwrap();
        assert_eq!(snap["counts"]["stale_frames"], 1);
        assert_eq!(snap["payload_errors"], 1);
        assert_eq!(snap["integrity_ok"], false);
    }
}
