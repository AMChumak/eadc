//! Отдельный синтетический USB-бенчмарк; не формат отсчётов ADC.
#![no_std]
pub use eadc_protocol::crc32;

pub const MAGIC: &[u8; 8] = b"EADCUSB1";
pub const START: &[u8; 8] = b"EADCGO1\n";
pub const BOOT: &[u8; 8] = b"EADCBOOT";
pub const STOP: &[u8; 8] = b"EADCSTOP";
pub const HEADER_LEN: usize = 128;
pub const PAYLOAD_LEN: usize = 4096;
pub const FRAME_LEN: usize = HEADER_LEN + PAYLOAD_LEN;

pub const fn payload() -> [u8; PAYLOAD_LEN] {
    let mut b = [0; PAYLOAD_LEN];
    let mut i = 0;
    while i < PAYLOAD_LEN {
        b[i] = ((i * 73 + 19) ^ (i >> 8)) as u8;
        i += 1;
    }
    b
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub stream_id: u32,
    pub sequence: u32,
    pub payload_before: u64,
    pub device_us: u64,
    pub would_block: u32,
    pub max_poll_gap_us: u32,
    pub tx_buffer: u32,
    pub system_hz: u32,
    pub payload_crc: u32,
    pub write_chunk: u32,
    pub firmware_commit: [u8; 40],
    pub firmware_dirty: bool,
    pub write_calls: u32,
}

impl Default for Header {
    fn default() -> Self {
        Self {
            stream_id: 0,
            sequence: 0,
            payload_before: 0,
            device_us: 0,
            would_block: 0,
            max_poll_gap_us: 0,
            tx_buffer: 0,
            system_hz: 0,
            payload_crc: 0,
            write_chunk: 0,
            firmware_commit: [0; 40],
            firmware_dirty: false,
            write_calls: 0,
        }
    }
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0; HEADER_LEN];
        b[..8].copy_from_slice(MAGIC);
        b[8..10].copy_from_slice(&1u16.to_le_bytes());
        b[10..12].copy_from_slice(&(HEADER_LEN as u16).to_le_bytes());
        b[12..16].copy_from_slice(&(PAYLOAD_LEN as u32).to_le_bytes());
        for (i, v) in [
            (16, self.stream_id),
            (20, self.sequence),
            (40, self.would_block),
            (44, self.max_poll_gap_us),
            (48, self.tx_buffer),
            (52, self.system_hz),
            (56, self.payload_crc),
            (60, self.write_chunk),
            (116, self.write_calls),
        ] {
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[24..32].copy_from_slice(&self.payload_before.to_le_bytes());
        b[32..40].copy_from_slice(&self.device_us.to_le_bytes());
        b[64..104].copy_from_slice(&self.firmware_commit);
        b[104] = self.firmware_dirty as u8;
        b[108..110].copy_from_slice(&64u16.to_le_bytes());
        b[112..116].copy_from_slice(&1u32.to_le_bytes()); // версия тестового шаблона
        let crc = crc32(&b[..124]);
        b[124..].copy_from_slice(&crc.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8; HEADER_LEN]) -> Option<Self> {
        if &b[..8] != MAGIC
            || b[8..12] != [1, 0, 128, 0]
            || u32_at(b, 12) != PAYLOAD_LEN as u32
            || crc32(&b[..124]) != u32_at(b, 124)
            || b[104] > 1
            || b[105..108] != [0; 3]
            || b[108..112] != [64, 0, 0, 0]
            || u32_at(b, 112) != 1
            || u32_at(b, 120) != 0
        {
            return None;
        }
        Some(Self {
            stream_id: u32_at(b, 16),
            sequence: u32_at(b, 20),
            payload_before: u64::from_le_bytes(b[24..32].try_into().unwrap()),
            device_us: u64::from_le_bytes(b[32..40].try_into().unwrap()),
            would_block: u32_at(b, 40),
            max_poll_gap_us: u32_at(b, 44),
            tx_buffer: u32_at(b, 48),
            system_hz: u32_at(b, 52),
            payload_crc: u32_at(b, 56),
            write_chunk: u32_at(b, 60),
            firmware_commit: b[64..104].try_into().unwrap(),
            firmware_dirty: b[104] != 0,
            write_calls: u32_at(b, 116),
        })
    }
}

/// START + little-endian nonce. Разрешение USB/read chunks произвольное.
#[derive(Default)]
pub struct StartDecoder {
    matched: usize,
    nonce: [u8; 4],
}
impl StartDecoder {
    pub fn push(&mut self, byte: u8) -> Option<u32> {
        if self.matched < START.len() {
            self.matched = if byte == START[self.matched] {
                self.matched + 1
            } else {
                usize::from(byte == START[0])
            };
        } else {
            self.nonce[self.matched - START.len()] = byte;
            self.matched += 1;
            if self.matched == 12 {
                self.matched = 0;
                return Some(u32::from_le_bytes(self.nonce));
            }
        }
        None
    }
}

/// Ограниченный буфер, bulk-copy в нормальном пути; CRC payload только на хосте.
pub struct Decoder {
    bytes: [u8; FRAME_LEN],
    len: usize,
    header: Option<Header>,
    pub header_errors: u64,
    pub payload_errors: u64,
    pub discarded_bytes: u64,
    expected_crc: u32,
}
impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}
impl Decoder {
    pub fn new() -> Self {
        Self {
            bytes: [0; FRAME_LEN],
            len: 0,
            header: None,
            header_errors: 0,
            payload_errors: 0,
            discarded_bytes: 0,
            expected_crc: crc32(&payload()),
        }
    }
    pub fn pending_bytes(&self) -> usize {
        self.len
    }
    pub fn feed(&mut self, mut input: &[u8], mut on_frame: impl FnMut(Header)) {
        while !input.is_empty() {
            let target = if self.header.is_some() {
                FRAME_LEN
            } else {
                HEADER_LEN
            };
            let take = input.len().min(target - self.len);
            self.bytes[self.len..self.len + take].copy_from_slice(&input[..take]);
            self.len += take;
            input = &input[take..];
            if self.header.is_none() && self.len == HEADER_LEN {
                let raw: &[u8; HEADER_LEN] = (&self.bytes[..HEADER_LEN]).try_into().unwrap();
                if let Some(h) = Header::decode(raw) {
                    self.header = Some(h);
                } else {
                    if &self.bytes[..8] == MAGIC {
                        self.header_errors += 1;
                    }
                    // Сохранить последний возможный префикс magic, в том числе
                    // если корректный заголовок начинается внутри повреждённого.
                    let shift = (1..=self.len - 8)
                        .find(|&i| &self.bytes[i..i + 8] == MAGIC)
                        .unwrap_or(self.len - 7);
                    self.bytes.copy_within(shift..self.len, 0);
                    self.len -= shift;
                    self.discarded_bytes += shift as u64;
                }
            }
            if self.header.is_some() && self.len == FRAME_LEN {
                let h = self.header.take().unwrap();
                if h.payload_crc == self.expected_crc
                    && crc32(&self.bytes[HEADER_LEN..]) == h.payload_crc
                {
                    on_frame(h);
                } else {
                    self.payload_errors += 1;
                }
                self.len = 0;
            }
        }
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};
    fn frame(seq: u32) -> Vec<u8> {
        let h = Header {
            sequence: seq,
            stream_id: 17,
            payload_crc: crc32(&payload()),
            firmware_commit: *b"0123456789012345678901234567890123456789",
            ..Header::default()
        };
        [h.encode().as_slice(), &payload()].concat()
    }
    #[test]
    fn header_roundtrip_and_crc_cover_configuration() {
        let h = Header::decode(frame(3)[..HEADER_LEN].try_into().unwrap()).unwrap();
        assert_eq!(h.sequence, 3);
        let mut raw = h.encode();
        raw[48] ^= 1;
        assert!(Header::decode(&raw).is_none());
    }
    #[test]
    fn every_split_coalescing_and_partial_tail() {
        let f = frame(7);
        for split in 0..=f.len() {
            let mut d = Decoder::new();
            let mut seq = Vec::new();
            d.feed(&f[..split], |h| seq.push(h.sequence));
            d.feed(&f[split..], |h| seq.push(h.sequence));
            d.feed(&f, |h| seq.push(h.sequence));
            d.feed(&f[..37], |_| panic!());
            assert_eq!(seq, [7, 7]);
            assert_eq!(d.pending_bytes(), 37);
        }
    }
    #[test]
    fn corruption_noise_truncation_and_resynchronization() {
        let f = frame(4);
        let mut bad = f.clone();
        bad[HEADER_LEN + 10] ^= 1;
        let mut bad_header = f.clone();
        bad_header[20] ^= 1;
        let mut stream = vec![12; 13];
        stream.extend_from_slice(&bad_header);
        stream.extend_from_slice(&bad);
        stream.extend_from_slice(&f[..50]);
        stream.extend_from_slice(&f);
        stream.extend_from_slice(&f);
        let mut d = Decoder::new();
        let mut seq = Vec::new();
        for chunk in stream.chunks(17) {
            d.feed(chunk, |h| seq.push(h.sequence));
        }
        assert_eq!(seq, [4, 4]);
        assert!(d.header_errors > 0);
        assert_eq!(d.payload_errors, 1);
        assert!(d.discarded_bytes > 0);
    }
    #[test]
    fn start_command_survives_noise_and_can_repeat() {
        let mut d = StartDecoder::default();
        let mut ids = Vec::new();
        for b in [
            b"noiseE".as_slice(),
            START,
            &17u32.to_le_bytes(),
            START,
            &8u32.to_le_bytes(),
        ]
        .concat()
        {
            if let Some(id) = d.push(b) {
                ids.push(id);
            }
        }
        assert_eq!(ids, [17, 8]);
    }
}
