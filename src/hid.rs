//! Non-blocking background `/dev/hidraw*` reader for Sensel 0x020F live capacitive +
//! perimeter force frames (strictly read-only Report ID 9).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::protocol::{
    BaselineTracker, BlobTracker, CapBlob, EXPECTED_MAGIC, PT_RVS_ACK, PT_RVS_NACK, ProtoError,
    REPORT_ID_PIPE, StFingertipFrame, build_read_cmd, checksum8, frame_hid_packets,
    unframe_hid_packet,
};

const PT_READ_ACK: u8 = 1;
const PT_READ_NACK: u8 = 2;

#[derive(Debug, Clone)]
pub struct SenselForceSnapshot {
    pub available: bool,
    pub calibrated: bool,
    pub hidraw_path: String,
    pub idle: bool,
    pub force_z: f32,
    pub total_abs_force: i32,
    pub max_abs_cap: i32,
    pub fps: f64,
    pub num_rows: usize,
    pub num_cols: usize,
    pub mutual: Vec<i32>,
    pub force_deltas: [i32; 10],
    pub cap_blobs: Vec<CapBlob>,
}

impl Default for SenselForceSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            calibrated: false,
            hidraw_path: String::new(),
            idle: true,
            force_z: 0.0,
            total_abs_force: 0,
            max_abs_cap: 0,
            fps: 0.0,
            num_rows: 20,
            num_cols: 30,
            mutual: vec![0; 600],
            force_deltas: [0; 10],
            cap_blobs: Vec::new(),
        }
    }
}

pub struct SenselForceFeed {
    snapshot: Arc<Mutex<SenselForceSnapshot>>,
    tare_req: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SenselForceFeed {
    pub fn start() -> Self {
        let snapshot = Arc::new(Mutex::new(SenselForceSnapshot::default()));
        let tare_req = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let Ok(client) = HidPipeClient::open_auto() else {
            return Self {
                snapshot,
                tare_req,
                stop,
                handle: None,
            };
        };

        if let Ok(mut guard) = snapshot.lock() {
            guard.available = true;
            guard.hidraw_path = client.path.display().to_string();
        }

        let snap_bg = Arc::clone(&snapshot);
        let tare_bg = Arc::clone(&tare_req);
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            run_hid_loop(client, snap_bg, tare_bg, stop_bg);
        });

        Self {
            snapshot,
            tare_req,
            stop,
            handle: Some(handle),
        }
    }

    pub fn tare(&self) {
        self.tare_req.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> SenselForceSnapshot {
        self.snapshot.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Drop for SenselForceFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_hid_loop(
    mut client: HidPipeClient,
    snapshot: Arc<Mutex<SenselForceSnapshot>>,
    tare_req: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut tracker = BaselineTracker::new(5);
    let mut blobs = BlobTracker::new();
    let mut fps = 0.0f64;
    let mut frames = 0u32;
    let mut timer = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        if tare_req.swap(false, Ordering::Relaxed) {
            tracker.reset();
            blobs.reset();
        }
        let Ok(frame) = client.read_live_frame() else {
            thread::sleep(Duration::from_millis(20));
            continue;
        };

        let delta = tracker.update(&frame);
        let cap_blobs = blobs.extract(&delta);
        frames += 1;
        let elapsed = timer.elapsed();
        if elapsed >= Duration::from_millis(500) {
            fps = frames as f64 / elapsed.as_secs_f64();
            frames = 0;
            timer = Instant::now();
        }

        // Map perimeter force sum (~0..800 counts under finger press) into 0.0..1.0
        let force_z = if delta.idle {
            0.0
        } else {
            ((delta.total_abs_force as f32 - 20.0).max(0.0) / 550.0).clamp(0.0, 1.0)
        };

        let mut force_deltas = [0i32; 10];
        for (dst, &src) in force_deltas.iter_mut().zip(&delta.force) {
            *dst = src;
        }

        if let Ok(mut guard) = snapshot.lock() {
            guard.available = true;
            guard.calibrated = delta.calibrated;
            guard.idle = delta.idle;
            guard.force_z = force_z;
            guard.total_abs_force = delta.total_abs_force;
            guard.max_abs_cap = delta.max_abs_cap;
            guard.fps = fps;
            guard.num_rows = delta.num_rows;
            guard.num_cols = delta.num_cols;
            guard.mutual = delta.mutual;
            guard.force_deltas = force_deltas;
            guard.cap_blobs = cap_blobs;
        }

        if delta.idle {
            thread::sleep(Duration::from_millis(12));
        }
    }
}

struct HidPipeClient {
    path: PathBuf,
    file: File,
    queue: VecDeque<u8>,
    st_rows: usize,
    st_cols: usize,
    st_force: usize,
}

impl HidPipeClient {
    fn open_auto() -> io::Result<Self> {
        let mut candidates: Vec<PathBuf> = fs::read_dir("/sys/class/hidraw")?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        candidates.sort();

        for sys_path in candidates {
            let Some(dev_name) = sys_path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(uevent) = fs::read_to_string(sys_path.join("device/uevent")) else {
                continue;
            };
            let upper = uevent.to_ascii_uppercase();
            if !(upper.contains(":00002C2F:") || upper.contains("SNSL")) {
                continue;
            }
            let dev_path = Path::new("/dev").join(dev_name);
            let Ok(file) = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&dev_path)
            else {
                continue;
            };
            let mut client = Self {
                path: dev_path,
                file,
                queue: VecDeque::with_capacity(2048),
                st_rows: 0,
                st_cols: 0,
                st_force: 0,
            };
            if let Ok(magic) = client.read_reg(0x0000, 6)
                && magic.as_slice() == EXPECTED_MAGIC
            {
                client.st_rows = client
                    .read_reg(0x0208, 1)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(20) as usize;
                client.st_cols = client
                    .read_reg(0x0209, 1)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(30) as usize;
                let fr = client
                    .read_reg(0x0250, 1)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(1) as usize;
                let fc = client
                    .read_reg(0x0251, 1)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(10) as usize;
                client.st_force = fr * fc;
                return Ok(client);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Sensel hidraw interface not accessible",
        ))
    }

    fn drain(&mut self) {
        self.queue.clear();
        let mut buf = [0u8; 256];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    fn send_read_cmd(&mut self, addr: u16, size: u8) -> io::Result<()> {
        let cmd = build_read_cmd(addr, size);
        for pkt in frame_hid_packets(&cmd) {
            self.file.write_all(&pkt)?;
        }
        Ok(())
    }

    fn read_bytes(&mut self, n: usize, timeout: Duration) -> Result<Vec<u8>, ProtoError> {
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 256];
        while self.queue.len() < n {
            let now = Instant::now();
            if now >= deadline {
                return Err(ProtoError::Truncated("timeout waiting for HID report"));
            }
            let rem_ms = (deadline - now).as_millis().clamp(1, i32::MAX as u128) as i32;
            let mut pfd = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&raw mut pfd, 1, rem_ms) };
            if rc <= 0 {
                continue;
            }
            loop {
                match self.file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(read_n) => {
                        if let Some(payload) = unframe_hid_packet(&buf[..read_n]) {
                            self.queue.extend(payload);
                        } else if read_n > 2 && buf[0] == REPORT_ID_PIPE {
                            continue;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            if let Some(b) = self.queue.pop_front() {
                out.push(b);
            }
        }
        Ok(out)
    }

    fn read_u8(&mut self, timeout: Duration) -> Result<u8, ProtoError> {
        Ok(self.read_bytes(1, timeout)?[0])
    }

    fn read_u16_le(&mut self, timeout: Duration) -> Result<u16, ProtoError> {
        let b = self.read_bytes(2, timeout)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_reg(&mut self, addr: u16, size: u8) -> Result<Vec<u8>, ProtoError> {
        const TIMEOUT: Duration = Duration::from_millis(300);
        self.drain();
        self.send_read_cmd(addr, size)
            .map_err(|_| ProtoError::Truncated("hid write failed"))?;
        let ack = self.read_u8(TIMEOUT)?;
        if ack == PT_READ_NACK {
            self.drain();
            return Err(ProtoError::Nack(ack));
        }
        if ack != PT_READ_ACK {
            self.drain();
            return Err(ProtoError::UnexpectedAck(ack));
        }
        let _reg = self.read_u8(TIMEOUT)?;
        let resp_len = self.read_u16_le(TIMEOUT)? as usize;
        if resp_len != size as usize {
            self.drain();
            return Err(ProtoError::InvalidLayout("size mismatch"));
        }
        let data = self.read_bytes(resp_len, TIMEOUT)?;
        let chk = self.read_u8(TIMEOUT)?;
        let expected = checksum8(&data);
        if chk != expected {
            return Err(ProtoError::ChecksumMismatch {
                expected,
                actual: chk,
            });
        }
        Ok(data)
    }

    fn read_reg_vs(&mut self, addr: u16) -> Result<Vec<u8>, ProtoError> {
        const TIMEOUT: Duration = Duration::from_millis(400);
        self.drain();
        self.send_read_cmd(addr, 0)
            .map_err(|_| ProtoError::Truncated("hid write failed"))?;
        let ack = self.read_u8(TIMEOUT)?;
        if ack == PT_RVS_NACK {
            self.drain();
            return Err(ProtoError::Nack(ack));
        }
        if ack != PT_RVS_ACK {
            self.drain();
            return Err(ProtoError::UnexpectedAck(ack));
        }
        let _reg = self.read_u8(TIMEOUT)?;
        let _hdr = self.read_u8(TIMEOUT)?;
        let mut out = Vec::new();
        loop {
            let raw_len = self.read_u16_le(TIMEOUT)?;
            let done = (raw_len & 0x8000) == 0;
            let chunk_len = (raw_len & 0x7FFF) as usize;
            let chunk = self.read_bytes(chunk_len, TIMEOUT)?;
            let chk = self.read_u8(TIMEOUT)?;
            let expected = checksum8(&chunk);
            if chk != expected {
                return Err(ProtoError::ChecksumMismatch {
                    expected,
                    actual: chk,
                });
            }
            out.extend_from_slice(&chunk);
            if done {
                break;
            }
        }
        Ok(out)
    }

    fn read_live_frame(&mut self) -> Result<StFingertipFrame, ProtoError> {
        let raw = self.read_reg_vs(0x020F)?;
        StFingertipFrame::parse_with_fallback(&raw, self.st_cols, self.st_rows, self.st_force)
    }
}
