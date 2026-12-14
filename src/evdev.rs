//! Non-blocking evdev multitouch reader with runtime-toggleable `EVIOCGRAB` so
//! the touchpad can act as a dedicated Kaoss Pad without moving the desktop cursor.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::mem::size_of;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;

const SYN_REPORT: u16 = 0x00;
const BTN_TOUCH: u16 = 0x14a;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TOOL_TYPE: u16 = 0x37;
const ABS_MT_TRACKING_ID: u16 = 0x39;

const MT_TOOL_FINGER: i32 = 0;
const MT_TOOL_PALM: i32 = 2;
const MAX_SLOTS: usize = 10;

const EVIOCGRAB: libc::Ioctl = 0x4004_4590_u32 as libc::Ioctl;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

const fn eviocgabs(abs: u16) -> libc::Ioctl {
    (0x8000_4540_u32 | ((size_of::<InputAbsInfo>() as u32) << 16) | (abs as u32)) as libc::Ioctl
}

#[derive(Debug, Clone, Copy)]
pub struct TouchFinger {
    pub slot: usize,
    pub tracking_id: i32,
    /// Normalized horizontal coordinate: `0.0` (left) .. `1.0` (right).
    pub x: f32,
    /// Musical vertical coordinate: `0.0` (bottom edge) .. `1.0` (top edge).
    pub y: f32,
}

#[derive(Debug, Clone, Default)]
pub struct EvdevTouchSnapshot {
    pub available: bool,
    pub grabbed: bool,
    pub device_name: String,
    pub fingers: Vec<TouchFinger>,
    pub palm_count: usize,
    pub event_count: u64,
}

#[derive(Clone, Copy)]
struct SlotState {
    tracking_id: i32,
    x: i32,
    y: i32,
    tool_type: i32,
}

impl Default for SlotState {
    fn default() -> Self {
        Self {
            tracking_id: -1,
            x: 0,
            y: 0,
            tool_type: MT_TOOL_FINGER,
        }
    }
}

pub struct TouchpadInput {
    snapshot: Arc<Mutex<EvdevTouchSnapshot>>,
    grab_wanted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TouchpadInput {
    pub fn start(initial_grab: bool) -> Self {
        let snapshot = Arc::new(Mutex::new(EvdevTouchSnapshot::default()));
        let grab_wanted = Arc::new(AtomicBool::new(initial_grab));
        let stop = Arc::new(AtomicBool::new(false));

        let Ok((path, name)) = find_touchpad_evdev() else {
            return Self {
                snapshot,
                grab_wanted,
                stop,
                handle: None,
            };
        };
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
        else {
            return Self {
                snapshot,
                grab_wanted,
                stop,
                handle: None,
            };
        };

        let x_max = query_abs(file.as_raw_fd(), ABS_MT_POSITION_X)
            .map(|i| i.maximum)
            .unwrap_or(3926)
            .max(1);
        let y_max = query_abs(file.as_raw_fd(), ABS_MT_POSITION_Y)
            .map(|i| i.maximum)
            .unwrap_or(2368)
            .max(1);
        let init_slot = query_abs(file.as_raw_fd(), ABS_MT_SLOT)
            .map(|i| (i.value.max(0) as usize).min(MAX_SLOTS - 1))
            .unwrap_or(0);

        if let Ok(mut guard) = snapshot.lock() {
            guard.available = true;
            guard.device_name = name;
        }

        let snap_bg = Arc::clone(&snapshot);
        let grab_bg = Arc::clone(&grab_wanted);
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            run_evdev_loop(file, x_max, y_max, init_slot, snap_bg, grab_bg, stop_bg);
        });

        Self {
            snapshot,
            grab_wanted,
            stop,
            handle: Some(handle),
        }
    }

    pub fn set_grab(&self, grab: bool) {
        self.grab_wanted.store(grab, Ordering::Relaxed);
    }

    pub fn toggle_grab(&self) -> bool {
        let next = !self.grab_wanted.load(Ordering::Relaxed);
        self.grab_wanted.store(next, Ordering::Relaxed);
        next
    }

    pub fn snapshot(&self) -> EvdevTouchSnapshot {
        self.snapshot.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Drop for TouchpadInput {
    fn drop(&mut self) {
        self.grab_wanted.store(false, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn find_touchpad_evdev() -> io::Result<(PathBuf, String)> {
    let mut entries: Vec<PathBuf> = fs::read_dir("/sys/class/input")?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    let mut fallback = None;
    for entry in entries {
        let Some(fname) = entry.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !fname.starts_with("event") {
            continue;
        }
        let Ok(name) = fs::read_to_string(entry.join("device/name")) else {
            continue;
        };
        let trimmed = name.trim();
        let upper = trimmed.to_ascii_uppercase();
        if !upper.contains("TOUCHPAD") {
            continue;
        }
        let path = Path::new("/dev/input").join(fname);
        if upper.contains("SNSL") || upper.contains("2C2F") {
            return Ok((path, trimmed.to_owned()));
        }
        if fallback.is_none() {
            fallback = Some((path, trimmed.to_owned()));
        }
    }

    fallback.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "touchpad evdev not found"))
}

fn query_abs(fd: i32, code: u16) -> Option<InputAbsInfo> {
    let mut info = InputAbsInfo::default();
    let rc = unsafe { libc::ioctl(fd, eviocgabs(code), &raw mut info) };
    if rc >= 0 { Some(info) } else { None }
}

fn apply_grab(fd: i32, want: bool) -> bool {
    let arg: libc::c_int = i32::from(want);
    let rc = unsafe { libc::ioctl(fd, EVIOCGRAB, arg) };
    rc >= 0 && want
}

fn run_evdev_loop(
    mut file: File,
    x_max: i32,
    y_max: i32,
    init_slot: usize,
    snapshot: Arc<Mutex<EvdevTouchSnapshot>>,
    grab_wanted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut slots = [SlotState::default(); MAX_SLOTS];
    let mut current_slot = init_slot;
    let mut btn_touch = false;
    let mut abs_x = 0i32;
    let mut abs_y = 0i32;
    let mut event_count = 0u64;
    let ev_size = size_of::<libc::input_event>();
    let mut raw = [0u8; 64 * size_of::<libc::input_event>()];
    let mut grab_active = false;

    if grab_wanted.load(Ordering::Relaxed) {
        grab_active = apply_grab(file.as_raw_fd(), true);
        if let Ok(mut guard) = snapshot.lock() {
            guard.grabbed = grab_active;
        }
    }

    while !stop.load(Ordering::Relaxed) {
        let want = grab_wanted.load(Ordering::Relaxed);
        if want != grab_active {
            grab_active = apply_grab(file.as_raw_fd(), want);
            if let Ok(mut guard) = snapshot.lock() {
                guard.grabbed = grab_active;
            }
        }

        let mut pfd = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&raw mut pfd, 1, 25) };
        if rc <= 0 {
            continue;
        }

        loop {
            match file.read(&mut raw) {
                Ok(0) => break,
                Ok(n) => {
                    for chunk in raw[..n].chunks_exact(ev_size) {
                        let ev: libc::input_event =
                            unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast()) };
                        event_count = event_count.wrapping_add(1);
                        match (ev.type_, ev.code) {
                            (EV_ABS, ABS_MT_SLOT) => {
                                current_slot = (ev.value.max(0) as usize).min(MAX_SLOTS - 1);
                            }
                            (EV_ABS, ABS_MT_TRACKING_ID) => {
                                slots[current_slot].tracking_id = ev.value;
                                if ev.value < 0 {
                                    slots[current_slot].tool_type = MT_TOOL_FINGER;
                                }
                            }
                            (EV_ABS, ABS_MT_POSITION_X) => {
                                slots[current_slot].x = ev.value;
                            }
                            (EV_ABS, ABS_MT_POSITION_Y) => {
                                slots[current_slot].y = ev.value;
                            }
                            (EV_ABS, ABS_MT_TOOL_TYPE) => {
                                slots[current_slot].tool_type = ev.value;
                            }
                            (EV_ABS, ABS_X) => {
                                abs_x = ev.value;
                            }
                            (EV_ABS, ABS_Y) => {
                                abs_y = ev.value;
                            }
                            (EV_KEY, BTN_TOUCH) => {
                                btn_touch = ev.value != 0;
                            }
                            (EV_SYN, SYN_REPORT) => {
                                let mut fingers = Vec::new();
                                let mut palm_count = 0usize;
                                for (idx, st) in slots.iter().enumerate() {
                                    if st.tracking_id < 0 {
                                        continue;
                                    }
                                    if st.tool_type == MT_TOOL_PALM {
                                        palm_count += 1;
                                        continue;
                                    }
                                    let x = (st.x as f32 / x_max as f32).clamp(0.0, 1.0);
                                    let y_down = (st.y as f32 / y_max as f32).clamp(0.0, 1.0);
                                    fingers.push(TouchFinger {
                                        slot: idx,
                                        tracking_id: st.tracking_id,
                                        x,
                                        y: 1.0 - y_down,
                                    });
                                }
                                if fingers.is_empty() && btn_touch && palm_count == 0 {
                                    let x = (abs_x as f32 / x_max as f32).clamp(0.0, 1.0);
                                    let y_down = (abs_y as f32 / y_max as f32).clamp(0.0, 1.0);
                                    fingers.push(TouchFinger {
                                        slot: 0,
                                        tracking_id: 5000,
                                        x,
                                        y: 1.0 - y_down,
                                    });
                                }
                                if let Ok(mut guard) = snapshot.lock() {
                                    guard.fingers = fingers;
                                    guard.palm_count = palm_count;
                                    guard.event_count = event_count;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    if grab_active {
        let _ = apply_grab(file.as_raw_fd(), false);
        if let Ok(mut guard) = snapshot.lock() {
            guard.grabbed = false;
        }
    }
}
