//! Pure, strictly read-only Sensel Report ID 9 wire framing, ST Fingertip 0x020F parsing,
//! and resting-baseline tracking.

use std::fmt::{self, Write as _};

pub const REPORT_ID_PIPE: u8 = 0x09;
pub const HID_PACKET_LEN: usize = 21;
pub const HID_MAX_CHUNK: usize = HID_PACKET_LEN - 2;
pub const EXPECTED_MAGIC: &[u8; 6] = b"S3NS31";

pub const PT_READ_ACK: u8 = 1;
pub const PT_READ_NACK: u8 = 2;
pub const PT_RVS_ACK: u8 = 3;
pub const PT_RVS_NACK: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    Truncated(&'static str),
    Nack(u8),
    UnexpectedAck(u8),
    ChecksumMismatch { expected: u8, actual: u8 },
    InvalidLayout(&'static str),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated(msg) => write!(f, "truncated response: {msg}"),
            Self::Nack(pt) => write!(f, "device returned NACK (pt={pt})"),
            Self::UnexpectedAck(pt) => write!(f, "unexpected packet type {pt}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(
                    f,
                    "checksum mismatch: expected {expected:#04x}, got {actual:#04x}"
                )
            }
            Self::InvalidLayout(msg) => write!(f, "invalid payload layout: {msg}"),
        }
    }
}

impl std::error::Error for ProtoError {}

/// Construct a 3-byte Sensel read command (`bit 7 = 1` read, `bit 0 = 1`).
/// Passing `size == 0` invokes `ReadRegVS`.
pub fn build_read_cmd(addr: u16, size: u8) -> [u8; 3] {
    let b0 = (((addr & 0x3F00) >> 7) as u8) | 0x81;
    debug_assert_eq!(b0 & 0x80, 0x80, "safety invariant: read bit must be set");
    let b1 = (addr & 0xFF) as u8;
    [b0, b1, size]
}

pub fn frame_hid_packets(payload: &[u8]) -> Vec<[u8; HID_PACKET_LEN]> {
    if payload.is_empty() {
        return Vec::new();
    }
    let mut packets = Vec::with_capacity(payload.len().div_ceil(HID_MAX_CHUNK));
    for chunk in payload.chunks(HID_MAX_CHUNK) {
        let mut pkt = [0u8; HID_PACKET_LEN];
        pkt[0] = REPORT_ID_PIPE;
        pkt[1] = chunk.len() as u8;
        pkt[2..2 + chunk.len()].copy_from_slice(chunk);
        packets.push(pkt);
    }
    packets
}

pub fn unframe_hid_packet(pkt: &[u8]) -> Option<&[u8]> {
    if pkt.len() < 2 || pkt[0] != REPORT_ID_PIPE {
        return None;
    }
    let plen = pkt[1] as usize;
    if plen > HID_MAX_CHUNK || 2 + plen > pkt.len() {
        return None;
    }
    Some(&pkt[2..2 + plen])
}

pub fn checksum8(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StFingertipFrame {
    pub idle: bool,
    pub head_cnt: u16,
    pub tail_cnt: u16,
    pub torn: bool,
    pub frame_num: u16,
    pub num_cols: usize,
    pub num_rows: usize,
    pub num_force: usize,
    pub mutual: Vec<i16>,
    pub self_rows: Vec<i16>,
    pub self_cols: Vec<i16>,
    pub force: Vec<i16>,
}

impl StFingertipFrame {
    pub fn parse_with_fallback(
        bytes: &[u8],
        fallback_cols: usize,
        fallback_rows: usize,
        fallback_force: usize,
    ) -> Result<Self, ProtoError> {
        const HDR_LEN: usize = 64;
        if bytes.len() < HDR_LEN + 2 {
            return Err(ProtoError::InvalidLayout(
                "ST frame too short for header + tail",
            ));
        }
        let head_cnt = u16::from_le_bytes([bytes[2], bytes[3]]);
        let frame_num = u16::from_le_bytes([bytes[28], bytes[29]]);
        let num_cols = bytes[0x30] as usize;
        let num_rows = bytes[0x31] as usize;
        let num_force_cols = bytes[0x32] as usize;
        let num_force_rows = bytes[0x33] as usize;
        if num_cols == 0 || num_rows == 0 {
            if num_cols == 0
                && num_rows == 0
                && fallback_cols > 0
                && fallback_rows > 0
                && bytes.iter().all(|&b| b == 0)
            {
                let expected_len = HDR_LEN
                    + (fallback_rows * fallback_cols
                        + fallback_rows
                        + fallback_cols
                        + fallback_force)
                        * 2
                    + 2;
                if bytes.len() == expected_len {
                    return Ok(Self {
                        idle: true,
                        head_cnt: 0,
                        tail_cnt: 0,
                        torn: false,
                        frame_num: 0,
                        num_cols: fallback_cols,
                        num_rows: fallback_rows,
                        num_force: fallback_force,
                        mutual: vec![0; fallback_rows * fallback_cols],
                        self_rows: vec![0; fallback_rows],
                        self_cols: vec![0; fallback_cols],
                        force: vec![0; fallback_force],
                    });
                }
            }
            return Err(ProtoError::InvalidLayout(
                "ST frame has zero touch dimensions",
            ));
        }

        let num_force = num_force_cols * num_force_rows;
        let mutual_len = num_rows * num_cols;
        let total_i16 = mutual_len + num_rows + num_cols + num_force;
        let expected_len = HDR_LEN + total_i16 * 2 + 2;
        if bytes.len() != expected_len {
            return Err(ProtoError::InvalidLayout(
                "ST frame length does not match header dimensions",
            ));
        }

        let tail_off = bytes.len() - 2;
        let tail_cnt = u16::from_le_bytes([bytes[tail_off], bytes[tail_off + 1]]);
        let payload = &bytes[HDR_LEN..tail_off];
        let mut vals = Vec::with_capacity(total_i16);
        let (chunks, _) = payload.as_chunks::<2>();
        for chunk in chunks {
            vals.push(i16::from_le_bytes(*chunk));
        }

        let mut cursor = 0usize;
        let mutual = vals[cursor..cursor + mutual_len].to_vec();
        cursor += mutual_len;
        let self_rows = vals[cursor..cursor + num_rows].to_vec();
        cursor += num_rows;
        let self_cols = vals[cursor..cursor + num_cols].to_vec();
        cursor += num_cols;
        let force = vals[cursor..cursor + num_force].to_vec();

        Ok(Self {
            idle: false,
            head_cnt,
            tail_cnt,
            torn: head_cnt != tail_cnt,
            frame_num,
            num_cols,
            num_rows,
            num_force,
            mutual,
            self_rows,
            self_cols,
            force,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameDelta {
    pub idle: bool,
    pub num_rows: usize,
    pub num_cols: usize,
    pub frame_num: u16,
    pub torn: bool,
    pub calibrated: bool,
    pub mutual: Vec<i32>,
    pub force: Vec<i32>,
    pub max_abs_cap: i32,
    pub total_abs_force: i32,
}

#[derive(Debug, Clone)]
pub struct BaselineTracker {
    target_samples: usize,
    sample_count: usize,
    dims: Option<(usize, usize, usize)>,
    mutual_acc: Vec<i64>,
    force_acc: Vec<i64>,
    mutual_base: Vec<i32>,
    force_base: Vec<i32>,
}

impl BaselineTracker {
    pub fn new(target_samples: usize) -> Self {
        Self {
            target_samples: target_samples.max(1),
            sample_count: 0,
            dims: None,
            mutual_acc: Vec::new(),
            force_acc: Vec::new(),
            mutual_base: Vec::new(),
            force_base: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.sample_count = 0;
        self.dims = None;
        self.mutual_acc.clear();
        self.force_acc.clear();
        self.mutual_base.clear();
        self.force_base.clear();
    }

    pub fn is_calibrated(&self) -> bool {
        self.dims.is_some() && self.sample_count >= self.target_samples
    }

    pub fn update(&mut self, frame: &StFingertipFrame) -> FrameDelta {
        if frame.idle {
            return FrameDelta {
                idle: true,
                num_rows: frame.num_rows,
                num_cols: frame.num_cols,
                frame_num: frame.frame_num,
                torn: false,
                calibrated: self.is_calibrated(),
                mutual: vec![0; frame.mutual.len()],
                force: vec![0; frame.force.len()],
                max_abs_cap: 0,
                total_abs_force: 0,
            };
        }

        let dims = (frame.num_rows, frame.num_cols, frame.num_force);
        if self.dims != Some(dims) {
            self.reset();
            self.dims = Some(dims);
            self.mutual_acc = vec![0; frame.mutual.len()];
            self.force_acc = vec![0; frame.force.len()];
            self.mutual_base = vec![0; frame.mutual.len()];
            self.force_base = vec![0; frame.force.len()];
        }

        if self.sample_count < self.target_samples {
            for (acc, &v) in self.mutual_acc.iter_mut().zip(&frame.mutual) {
                *acc += i64::from(v);
            }
            for (acc, &v) in self.force_acc.iter_mut().zip(&frame.force) {
                *acc += i64::from(v);
            }
            self.sample_count += 1;
            let n = self.sample_count as i64;
            for (base, &acc) in self.mutual_base.iter_mut().zip(&self.mutual_acc) {
                *base = (acc / n) as i32;
            }
            for (base, &acc) in self.force_base.iter_mut().zip(&self.force_acc) {
                *base = (acc / n) as i32;
            }
        }

        let mutual: Vec<i32> = frame
            .mutual
            .iter()
            .zip(&self.mutual_base)
            .map(|(&v, &b)| i32::from(v) - b)
            .collect();
        let force: Vec<i32> = frame
            .force
            .iter()
            .zip(&self.force_base)
            .map(|(&v, &b)| i32::from(v) - b)
            .collect();

        let max_abs_cap = mutual.iter().map(|v| v.abs()).max().unwrap_or(0);
        let total_abs_force = force.iter().map(|v| v.abs()).sum();

        FrameDelta {
            idle: false,
            num_rows: frame.num_rows,
            num_cols: frame.num_cols,
            frame_num: frame.frame_num,
            torn: frame.torn,
            calibrated: self.is_calibrated(),
            mutual,
            force,
            max_abs_cap,
            total_abs_force,
        }
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_cmd_always_sets_read_bit() {
        for addr in [0x0000u16, 0x0006, 0x0026, 0x0208, 0x020F, 0x3FFF] {
            for sz in [0u8, 1, 6, 9] {
                let cmd = build_read_cmd(addr, sz);
                assert_eq!(cmd[0] & 0x81, 0x81);
            }
        }
    }

    #[test]
    fn hid_packet_round_trip() {
        let cmd = build_read_cmd(0x020F, 0);
        let pkts = frame_hid_packets(&cmd);
        assert_eq!(pkts.len(), 1);
        assert_eq!(unframe_hid_packet(&pkts[0]).unwrap(), &cmd);
    }

    #[test]
    fn idle_frame_does_not_poison_baseline() {
        let zeros = vec![0u8; 64 + 660 * 2 + 2];
        let idle = StFingertipFrame::parse_with_fallback(&zeros, 30, 20, 10).unwrap();
        assert!(idle.idle);

        let mut tracker = BaselineTracker::new(2);
        let d0 = tracker.update(&idle);
        assert!(d0.idle);
        assert!(!tracker.is_calibrated());

        let mut raw = zeros;
        raw[0x30] = 30;
        raw[0x31] = 20;
        raw[0x32] = 10;
        raw[0x33] = 1;
        let f0_off = 64 + (600 + 20 + 30) * 2;
        raw[f0_off..f0_off + 2].copy_from_slice(&40i16.to_le_bytes());

        let active = StFingertipFrame::parse_with_fallback(&raw, 30, 20, 10).unwrap();
        let _ = tracker.update(&active);
        let d2 = tracker.update(&active);
        assert!(d2.calibrated);
        assert_eq!(d2.force[0], 0);
    }
}
