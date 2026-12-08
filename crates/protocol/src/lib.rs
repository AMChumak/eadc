//! Allocation-free, versioned framing shared by firmware and host.
#![no_std]

pub const MAGIC: [u8; 4] = *b"EADC";
pub const VERSION: u8 = 1;
pub const PACKED12_VERSION: u8 = 2;
pub const TIMED_PACKED12_VERSION: u8 = 3;
pub const HEADER_LEN: usize = 48;
pub const MAX_SAMPLES: usize = 512;
pub const MAX_FRAME_LEN: usize = HEADER_LEN + 2 * MAX_SAMPLES + 4;
pub const FLAG_TIMELINE_UNCERTAIN: u16 = 1;
pub const FLAG_PROCESS_ON_USB_CORE: u16 = 2;
/// Bits 8..15 encode the processing strategy in timed v3 frames.
pub const STRATEGY_MASK: u16 = 0xff00;
pub const STRATEGY_MOVING_AVERAGE_16: u16 = 0x0100;
pub const STRATEGY_EMA_QUARTER: u16 = 0x0200;
pub const STRATEGY_EMA_SIXTEENTH: u16 = 0x0300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    #[default]
    Adc = 0,
    Synthetic = 1,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SampleFormat {
    #[default]
    U16,
    Packed12,
}

impl SampleFormat {
    pub const fn version(self) -> u8 {
        match self {
            Self::U16 => VERSION,
            Self::Packed12 => PACKED12_VERSION,
        }
    }

    pub const fn payload_len(self, samples: usize) -> usize {
        match self {
            Self::U16 => samples * 2,
            Self::Packed12 => samples / 2 * 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub source: Source,
    pub sample_format: SampleFormat,
    pub flags: u16,
    pub sequence: u32,
    pub sample_rate: u32,
    /// Counts samples successfully captured by DMA, including dropped whole blocks.
    /// After an ADC FIFO overflow this is NOT an exact physical time coordinate.
    pub first_sample: u64,
    pub dropped_blocks: u32,
    /// Number of observations of the sticky overflow bit; not lost sample count.
    pub adc_overflows: u32,
    pub processing_us: u32,
    /// Device-local microsecond clock, modulo 2^32. Not a host timestamp.
    pub capture_end_us: u32,
    pub sample_count: u16,
    pub queue_high_water: u16,
    /// Version 3: duration of the preceding DMA block's full service and
    /// cumulative peak since boot, in microseconds. The current block cannot
    /// contain its own service time because it is encoded before DMA rearm.
    pub service_timing: Option<ServiceTiming>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceTiming {
    pub previous_us: u16,
    pub peak_us: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Length,
    Header,
    Checksum,
    Sample,
}

/// IEEE CRC-32, reflected polynomial 0xedb88320, init/final XOR 0xffffffff.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc = (crc >> 8) ^ CRC_TABLE[((crc as u8) ^ byte) as usize];
    }
    !crc
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub struct Packet {
    bytes: [u8; MAX_FRAME_LEN],
    len: usize,
}

impl Default for Packet {
    fn default() -> Self {
        Self::new()
    }
}

impl Packet {
    pub const fn new() -> Self {
        Self {
            bytes: [0; MAX_FRAME_LEN],
            len: 0,
        }
    }

    pub fn encode(&mut self, mut header: Header, samples: &[u16]) -> Result<(), Error> {
        if samples.is_empty() || samples.len() > MAX_SAMPLES || header.sample_rate == 0 {
            return Err(Error::Length);
        }
        if header.sample_format == SampleFormat::Packed12 && !samples.len().is_multiple_of(2) {
            return Err(Error::Length);
        }
        if header.service_timing.is_some() && header.sample_format != SampleFormat::Packed12 {
            return Err(Error::Header);
        }
        if samples.iter().any(|&v| v > 4095) {
            return Err(Error::Sample);
        }
        header.sample_count = samples.len() as u16;
        let b = &mut self.bytes;
        b[..4].copy_from_slice(&MAGIC);
        b[4] = if header.service_timing.is_some() {
            TIMED_PACKED12_VERSION
        } else {
            header.sample_format.version()
        };
        b[5] = header.source as u8;
        b[6..8].copy_from_slice(&header.flags.to_le_bytes());
        b[8..12].copy_from_slice(&header.sequence.to_le_bytes());
        b[12..16].copy_from_slice(&header.sample_rate.to_le_bytes());
        b[16..24].copy_from_slice(&header.first_sample.to_le_bytes());
        b[24..28].copy_from_slice(&header.dropped_blocks.to_le_bytes());
        b[28..32].copy_from_slice(&header.adc_overflows.to_le_bytes());
        b[32..36].copy_from_slice(&header.processing_us.to_le_bytes());
        b[36..40].copy_from_slice(&header.capture_end_us.to_le_bytes());
        b[40..42].copy_from_slice(&header.sample_count.to_le_bytes());
        b[42..44].copy_from_slice(&header.queue_high_water.to_le_bytes());
        if let Some(timing) = header.service_timing {
            b[44..46].copy_from_slice(&timing.previous_us.to_le_bytes());
            b[46..48].copy_from_slice(&timing.peak_us.to_le_bytes());
        } else {
            b[44..48].fill(0);
        }
        match header.sample_format {
            SampleFormat::U16 => {
                for (dst, sample) in b[HEADER_LEN..].chunks_exact_mut(2).zip(samples) {
                    dst.copy_from_slice(&sample.to_le_bytes());
                }
            }
            SampleFormat::Packed12 => {
                for (dst, pair) in b[HEADER_LEN..]
                    .chunks_exact_mut(3)
                    .zip(samples.chunks_exact(2))
                {
                    let a = pair[0];
                    let c = pair[1];
                    dst[0] = a as u8;
                    dst[1] = ((a >> 8) as u8) | ((c as u8) << 4);
                    dst[2] = (c >> 4) as u8;
                }
            }
        }
        let end = HEADER_LEN + header.sample_format.payload_len(samples.len());
        let crc = crc32(&b[..end]);
        b[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        self.len = end + 4;
        Ok(())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

pub fn parse_header(b: &[u8]) -> Result<Header, Error> {
    if b.len() < HEADER_LEN {
        return Err(Error::Length);
    }
    if b[..4] != MAGIC {
        return Err(Error::Header);
    }
    let sample_format = match b[4] {
        VERSION => SampleFormat::U16,
        PACKED12_VERSION | TIMED_PACKED12_VERSION => SampleFormat::Packed12,
        _ => return Err(Error::Header),
    };
    let service_timing = if b[4] == TIMED_PACKED12_VERSION {
        Some(ServiceTiming {
            previous_us: u16::from_le_bytes(b[44..46].try_into().unwrap()),
            peak_us: u16::from_le_bytes(b[46..48].try_into().unwrap()),
        })
    } else {
        if b[44..48] != [0; 4] {
            return Err(Error::Header);
        }
        None
    };
    let source = match b[5] {
        0 => Source::Adc,
        1 => Source::Synthetic,
        _ => return Err(Error::Header),
    };
    let header = Header {
        source,
        sample_format,
        flags: u16::from_le_bytes(b[6..8].try_into().unwrap()),
        sequence: u32_at(b, 8),
        sample_rate: u32_at(b, 12),
        first_sample: u64::from_le_bytes(b[16..24].try_into().unwrap()),
        dropped_blocks: u32_at(b, 24),
        adc_overflows: u32_at(b, 28),
        processing_us: u32_at(b, 32),
        capture_end_us: u32_at(b, 36),
        sample_count: u16::from_le_bytes(b[40..42].try_into().unwrap()),
        queue_high_water: u16::from_le_bytes(b[42..44].try_into().unwrap()),
        service_timing,
    };
    let allowed_flags = if b[4] == TIMED_PACKED12_VERSION {
        FLAG_TIMELINE_UNCERTAIN | FLAG_PROCESS_ON_USB_CORE | STRATEGY_MASK
    } else {
        FLAG_TIMELINE_UNCERTAIN
    };
    if header.flags & !allowed_flags != 0 || (header.flags & STRATEGY_MASK) > STRATEGY_EMA_SIXTEENTH
    {
        return Err(Error::Header);
    }
    if header.sample_count == 0
        || header.sample_count as usize > MAX_SAMPLES
        || header.sample_rate == 0
        || (sample_format == SampleFormat::Packed12 && !header.sample_count.is_multiple_of(2))
    {
        return Err(Error::Length);
    }
    Ok(header)
}

pub fn decode(bytes: &[u8]) -> Result<Frame<'_>, Error> {
    let header = parse_header(bytes)?;
    let end = HEADER_LEN
        + header
            .sample_format
            .payload_len(header.sample_count as usize);
    if bytes.len() != end + 4 {
        return Err(Error::Length);
    }
    if crc32(&bytes[..end]) != u32_at(bytes, end) {
        return Err(Error::Checksum);
    }
    let frame = Frame {
        header,
        payload: &bytes[HEADER_LEN..end],
    };
    if frame.samples().any(|v| v > 4095) {
        return Err(Error::Sample);
    }
    Ok(frame)
}

fn u32_at(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(b[offset..offset + 4].try_into().unwrap())
}

pub struct Frame<'a> {
    pub header: Header,
    payload: &'a [u8],
}

impl Frame<'_> {
    pub fn samples(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.header.sample_count as usize).map(|i| match self.header.sample_format {
            SampleFormat::U16 => {
                let offset = i * 2;
                u16::from_le_bytes([self.payload[offset], self.payload[offset + 1]])
            }
            SampleFormat::Packed12 => {
                let offset = i / 2 * 3;
                if i % 2 == 0 {
                    self.payload[offset] as u16 | ((self.payload[offset + 1] as u16 & 0x0f) << 8)
                } else {
                    (self.payload[offset + 1] as u16 >> 4)
                        | ((self.payload[offset + 2] as u16) << 4)
                }
            }
        })
    }
}

/// Bounded streaming decoder. Read/USB boundaries do not imply frame boundaries.
/// A malformed candidate is shifted by one byte so a later valid magic is retained.
pub struct Decoder {
    bytes: [u8; MAX_FRAME_LEN],
    len: usize,
    pub rejected: u64,
    pub discarded_bytes: u64,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub const fn new() -> Self {
        Self {
            bytes: [0; MAX_FRAME_LEN],
            len: 0,
            rejected: 0,
            discarded_bytes: 0,
        }
    }

    pub fn feed(&mut self, input: &[u8], mut on_frame: impl FnMut(Frame<'_>)) {
        for &byte in input {
            self.bytes[self.len] = byte;
            self.len += 1;
            loop {
                if self.len < 4 {
                    break;
                }
                if self.bytes[..4] != MAGIC {
                    self.discard_one();
                    continue;
                }
                if self.len < HEADER_LEN {
                    break;
                }
                let header = match parse_header(&self.bytes[..self.len]) {
                    Ok(h) => h,
                    Err(_) => {
                        self.rejected += 1;
                        self.discard_one();
                        continue;
                    }
                };
                let length = HEADER_LEN
                    + header
                        .sample_format
                        .payload_len(header.sample_count as usize)
                    + 4;
                if self.len < length {
                    break;
                }
                match decode(&self.bytes[..length]) {
                    Ok(frame) => {
                        on_frame(frame);
                        self.bytes.copy_within(length..self.len, 0);
                        self.len -= length;
                    }
                    Err(_) => {
                        self.rejected += 1;
                        self.discard_one();
                    }
                }
            }
        }
    }

    fn discard_one(&mut self) {
        self.bytes.copy_within(1..self.len, 0);
        self.len -= 1;
        self.discarded_bytes += 1;
    }
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn packet(seq: u32) -> Packet {
        let mut p = Packet::new();
        p.encode(
            Header {
                sequence: seq,
                sample_rate: 500_000,
                ..Header::default()
            },
            &[0, 2048, 4095],
        )
        .unwrap();
        p
    }

    #[test]
    fn standard_crc_vector_and_explicit_wire_format() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        let p = packet(0x12345678);
        assert_eq!(&p.as_bytes()[8..12], &[0x78, 0x56, 0x34, 0x12]);
        assert_eq!(&p.as_bytes()[48..54], &[0, 0, 0, 8, 255, 15]);
        assert_eq!(
            decode(p.as_bytes()).unwrap().samples().collect::<Vec<_>>(),
            [0, 2048, 4095]
        );
    }

    #[test]
    fn packed12_roundtrip_and_all_stream_splits() {
        let samples = [0, 2048, 4095, 1234];
        let mut packed = Packet::new();
        packed
            .encode(
                Header {
                    sequence: 17,
                    sample_rate: 500_000,
                    sample_format: SampleFormat::Packed12,
                    ..Header::default()
                },
                &samples,
            )
            .unwrap();
        assert_eq!(packed.as_bytes()[4], PACKED12_VERSION);
        assert_eq!(&packed.as_bytes()[48..54], &[0, 0, 128, 255, 47, 77]);
        assert_eq!(packed.as_bytes().len(), HEADER_LEN + 6 + 4);
        assert_eq!(
            decode(packed.as_bytes())
                .unwrap()
                .samples()
                .collect::<Vec<_>>(),
            samples
        );

        let raw = packet(18);
        for split in 0..=packed.as_bytes().len() {
            let mut decoder = Decoder::new();
            let mut got = Vec::new();
            decoder.feed(&packed.as_bytes()[..split], |f| {
                got.push((f.header.sequence, f.header.sample_format))
            });
            decoder.feed(&packed.as_bytes()[split..], |f| {
                got.push((f.header.sequence, f.header.sample_format))
            });
            decoder.feed(raw.as_bytes(), |f| {
                got.push((f.header.sequence, f.header.sample_format))
            });
            assert_eq!(got, [(17, SampleFormat::Packed12), (18, SampleFormat::U16)]);
        }

        let full: [u16; MAX_SAMPLES] = std::array::from_fn(|i| ((i * 73) % 4096) as u16);
        packed
            .encode(
                Header {
                    sample_rate: 500_000,
                    sample_format: SampleFormat::Packed12,
                    ..Header::default()
                },
                &full,
            )
            .unwrap();
        assert_eq!(packed.as_bytes().len(), 820);
        assert_eq!(
            decode(packed.as_bytes())
                .unwrap()
                .samples()
                .collect::<Vec<_>>(),
            full
        );
    }

    #[test]
    fn timed_packed12_preserves_telemetry_and_old_frames() {
        let mut timed = Packet::new();
        let timing = ServiceTiming {
            previous_us: 137,
            peak_us: 202,
        };
        timed
            .encode(
                Header {
                    sample_rate: 500_000,
                    sample_format: SampleFormat::Packed12,
                    flags: STRATEGY_MOVING_AVERAGE_16 | FLAG_PROCESS_ON_USB_CORE,
                    service_timing: Some(timing),
                    ..Header::default()
                },
                &[1, 4095],
            )
            .unwrap();
        assert_eq!(timed.as_bytes()[4], TIMED_PACKED12_VERSION);
        assert_eq!(&timed.as_bytes()[44..48], &[137, 0, 202, 0]);
        assert_eq!(
            decode(timed.as_bytes()).unwrap().header.service_timing,
            Some(timing)
        );
        assert_eq!(
            decode(timed.as_bytes()).unwrap().header.flags & STRATEGY_MASK,
            STRATEGY_MOVING_AVERAGE_16
        );
        assert_ne!(
            decode(timed.as_bytes()).unwrap().header.flags & FLAG_PROCESS_ON_USB_CORE,
            0
        );

        let old = packet(7);
        let mut decoder = Decoder::new();
        let mut versions = Vec::new();
        for byte in old.as_bytes().iter().chain(timed.as_bytes()) {
            decoder.feed(&[*byte], |f| {
                versions.push((f.header.sample_format, f.header.service_timing));
            });
        }
        assert_eq!(
            versions,
            [
                (SampleFormat::U16, None),
                (SampleFormat::Packed12, Some(timing))
            ]
        );
        assert_eq!(decoder.rejected, 0);

        assert_eq!(
            timed.encode(
                Header {
                    sample_rate: 500_000,
                    service_timing: Some(timing),
                    ..Header::default()
                },
                &[1, 2],
            ),
            Err(Error::Header)
        );
    }

    #[test]
    fn timed_frames_identify_both_ema_modes_and_reject_unknown_mode() {
        let mut packet = Packet::new();
        for flag in [STRATEGY_EMA_QUARTER, STRATEGY_EMA_SIXTEENTH] {
            packet
                .encode(
                    Header {
                        sample_rate: 500_000,
                        sample_format: SampleFormat::Packed12,
                        flags: flag,
                        service_timing: Some(ServiceTiming::default()),
                        ..Header::default()
                    },
                    &[123, 456],
                )
                .unwrap();
            assert_eq!(decode(packet.as_bytes()).unwrap().header.flags, flag);
        }
        let mut invalid = packet.as_bytes().to_vec();
        invalid[7] = 4;
        assert_eq!(parse_header(&invalid), Err(Error::Header));
    }

    #[test]
    fn every_split_and_coalesced_frames() {
        let p = packet(7);
        for split in 0..=p.as_bytes().len() {
            let mut decoder = Decoder::new();
            let mut got = Vec::new();
            decoder.feed(&p.as_bytes()[..split], |f| got.push(f.header.sequence));
            decoder.feed(&p.as_bytes()[split..], |f| got.push(f.header.sequence));
            decoder.feed(p.as_bytes(), |f| got.push(f.header.sequence));
            assert_eq!(got, [7, 7]);
        }
    }

    #[test]
    fn recovers_after_corruption_noise_and_truncated_frame() {
        let p = packet(11);
        let mut corrupt = p.as_bytes().to_vec();
        corrupt[49] ^= 0x01;
        let stream = [
            b"noise".as_slice(),
            &corrupt,
            &p.as_bytes()[..50],
            p.as_bytes(),
            p.as_bytes(),
        ]
        .concat();
        let mut decoder = Decoder::new();
        let mut got = Vec::new();
        for byte in stream {
            decoder.feed(&[byte], |f| got.push(f.header.sequence));
        }
        assert_eq!(got, [11, 11]);
        assert!(decoder.rejected >= 2);
    }

    #[test]
    fn rejects_invalid_lengths_and_samples() {
        let mut p = packet(1);
        assert_eq!(
            p.encode(
                Header {
                    sample_rate: 1,
                    ..Header::default()
                },
                &[4096]
            ),
            Err(Error::Sample)
        );
        let mut b = packet(1).as_bytes().to_vec();
        b[40..42].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_header(&b).is_err());
        assert_eq!(
            p.encode(
                Header {
                    sample_rate: 1,
                    sample_format: SampleFormat::Packed12,
                    ..Header::default()
                },
                &[1, 2, 3]
            ),
            Err(Error::Length)
        );
        let mut packed = Packet::new();
        packed
            .encode(
                Header {
                    sample_rate: 1,
                    sample_format: SampleFormat::Packed12,
                    ..Header::default()
                },
                &[1, 2],
            )
            .unwrap();
        let mut odd_count = packed.as_bytes().to_vec();
        odd_count[40..42].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(parse_header(&odd_count), Err(Error::Length));
    }
}
