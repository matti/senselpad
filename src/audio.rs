//! Unified PipeWire FX capture/playback + Synth audio engine (`pw-cat` f32 48 kHz stereo).
//! Uses a non-blocking capture queue so switching between FX (Spotify/desktop audio) and Synth
//! never stalls even when no external stream is playing yet.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::cli::PlayMode;
use crate::dsp::{KaossEngine, TouchInput};
use crate::fx::KaossFxEngine;
use crate::pipewire::{
    AppFilter, CAPTURE_NODE_NAME, PLAYBACK_NODE_NAME, PipeWireRouter, VIRTUAL_SINK_NAME,
};

const BLOCK_FRAMES: usize = 256;
const BLOCK_SAMPLES: usize = BLOCK_FRAMES * 2;
const BLOCK_BYTES: usize = BLOCK_SAMPLES * 4;
const MAX_CAPTURE_QUEUE_BLOCKS: usize = 6;

pub struct AudioState {
    pub mode: PlayMode,
    pub fx: KaossFxEngine,
    pub synth: KaossEngine,
    pub active_backend: String,
    pub attached_streams: Vec<String>,
    pub routing_error: Option<String>,
}

pub struct AudioSession {
    pub state: Arc<Mutex<AudioState>>,
    filter: AppFilter,
    rescan_req: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    cap_pid: Option<u32>,
    audio_handle: Option<JoinHandle<()>>,
    cap_handle: Option<JoinHandle<()>>,
    router_handle: Option<JoinHandle<()>>,
}

impl AudioSession {
    pub fn start(
        mode: PlayMode,
        filter: AppFilter,
        bpm: f32,
        fx_program: crate::fx::FxProgram,
        synth_program: crate::dsp::Program,
        enabled: bool,
    ) -> Self {
        let mut fx = KaossFxEngine::new();
        fx.set_program(fx_program);
        fx.set_bpm(bpm);

        let mut synth = KaossEngine::new();
        synth.set_program(synth_program);
        synth.set_bpm(bpm);

        let mut router = if enabled {
            match PipeWireRouter::start() {
                Ok(r) => Some(r),
                Err(e) => {
                    let st = Arc::new(Mutex::new(AudioState {
                        mode,
                        fx,
                        synth,
                        active_backend: format!("router error: {e}"),
                        attached_streams: Vec::new(),
                        routing_error: Some(e),
                    }));
                    return Self::spawn_audio_only(st, filter, enabled);
                }
            }
        } else {
            None
        };

        let initial_attached = if let Some(ref mut r) = router {
            r.attach_matching(&filter)
        } else {
            Vec::new()
        };

        let target_sink = router
            .as_ref()
            .map(|r| r.hardware_sink.clone())
            .unwrap_or_default();

        let (play_child, cap_child, backend_desc) = if enabled {
            let (play, play_name) = spawn_playback(&target_sink);
            let cap = if router.is_some() {
                spawn_capture()
            } else {
                None
            };
            (play, cap, format!("{play_name} -> {target_sink}"))
        } else {
            (None, None, "silent (--no-audio)".to_owned())
        };

        let state = Arc::new(Mutex::new(AudioState {
            mode,
            fx,
            synth,
            active_backend: backend_desc,
            attached_streams: initial_attached,
            routing_error: None,
        }));

        let cap_queue: Arc<Mutex<VecDeque<Vec<f32>>>> = Arc::new(Mutex::new(
            VecDeque::with_capacity(MAX_CAPTURE_QUEUE_BLOCKS),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let rescan_req = Arc::new(AtomicBool::new(false));

        let cap_pid = cap_child.as_ref().map(|c| c.id());
        let cap_handle = cap_child.map(|c| {
            let q = Arc::clone(&cap_queue);
            let s = Arc::clone(&stop);
            thread::spawn(move || run_capture_reader(c, q, s))
        });

        let router_handle = router.map(|r| {
            let st = Arc::clone(&state);
            let flt = filter.clone();
            let req = Arc::clone(&rescan_req);
            let s = Arc::clone(&stop);
            thread::spawn(move || run_router_watcher(r, st, flt, req, s))
        });

        let audio_handle = {
            let st = Arc::clone(&state);
            let q = Arc::clone(&cap_queue);
            let s = Arc::clone(&stop);
            thread::spawn(move || run_audio_render(st, q, play_child, s))
        };

        Self {
            state,
            filter,
            rescan_req,
            stop,
            cap_pid,
            audio_handle: Some(audio_handle),
            cap_handle,
            router_handle,
        }
    }

    fn spawn_audio_only(state: Arc<Mutex<AudioState>>, filter: AppFilter, enabled: bool) -> Self {
        let cap_queue = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let rescan_req = Arc::new(AtomicBool::new(false));
        let play_child = if enabled { spawn_playback("").0 } else { None };
        let audio_handle = {
            let st = Arc::clone(&state);
            let q = Arc::clone(&cap_queue);
            let s = Arc::clone(&stop);
            thread::spawn(move || run_audio_render(st, q, play_child, s))
        };
        Self {
            state,
            filter,
            rescan_req,
            stop,
            cap_pid: None,
            audio_handle: Some(audio_handle),
            cap_handle: None,
            router_handle: None,
        }
    }

    pub fn rescan_apps(&self) {
        self.rescan_req.store(true, Ordering::Relaxed);
    }

    pub fn filter_label(&self) -> String {
        self.filter.describe()
    }

    pub fn update_touches(&self, touches: &[TouchInput], force_z: f32) {
        if let Ok(mut guard) = self.state.lock() {
            match guard.mode {
                PlayMode::Fx => {
                    guard.fx.update_touches(touches, force_z);
                    guard.synth.update_touches(&[], 0.0);
                }
                PlayMode::Synth => {
                    guard.synth.update_touches(touches, force_z);
                    guard.fx.update_touches(&[], 0.0);
                }
            }
        }
    }
}

impl Drop for AudioSession {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(pid) = self.cap_pid.take() {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
        if let Some(h) = self.audio_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.cap_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.router_handle.take() {
            let _ = h.join();
        }
    }
}

fn spawn_capture() -> Option<Child> {
    Command::new("pw-cat")
        .args([
            "--record",
            "--raw",
            "--rate",
            "48000",
            "--channels",
            "2",
            "--format",
            "f32",
            "--latency",
            "10ms",
            "-P",
            "stream.capture.sink=true",
            "-P",
            &format!("node.name={CAPTURE_NODE_NAME}"),
            "--target",
            VIRTUAL_SINK_NAME,
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn spawn_playback(target_sink: &str) -> (Option<Child>, &'static str) {
    let node_prop = format!("node.name={PLAYBACK_NODE_NAME}");
    let mut args = vec![
        "--playback",
        "--raw",
        "--rate",
        "48000",
        "--channels",
        "2",
        "--format",
        "f32",
        "--latency",
        "12ms",
        "--media-role",
        "Music",
        "-P",
        &node_prop,
    ];
    if !target_sink.is_empty() {
        args.push("--target");
        args.push(target_sink);
    }
    args.push("-");

    if let Ok(c) = Command::new("pw-cat")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return (Some(c), "PipeWire 48kHz f32");
    }

    if let Ok(c) = Command::new("aplay")
        .args([
            "-q", "-t", "raw", "-f", "FLOAT_LE", "-r", "48000", "-c", "2",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return (Some(c), "ALSA 48kHz f32");
    }

    (None, "headless")
}

fn run_capture_reader(
    mut child: Child,
    queue: Arc<Mutex<VecDeque<Vec<f32>>>>,
    stop: Arc<AtomicBool>,
) {
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let _ = unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };

    let mut raw = vec![0u8; BLOCK_BYTES];
    while !stop.load(Ordering::Relaxed) {
        if stdout.read_exact(&mut raw).is_err() {
            break;
        }
        let mut floats = Vec::with_capacity(BLOCK_SAMPLES);
        let (chunks, _) = raw.as_chunks::<4>();
        for c in chunks {
            floats.push(f32::from_le_bytes(*c));
        }
        if let Ok(mut q) = queue.lock() {
            while q.len() >= MAX_CAPTURE_QUEUE_BLOCKS {
                q.pop_front();
            }
            q.push_back(floats);
        }
    }

    drop(stdout);
    let _ = child.kill();
    let _ = child.wait();
}

fn run_router_watcher(
    mut router: PipeWireRouter,
    state: Arc<Mutex<AudioState>>,
    filter: AppFilter,
    rescan_req: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut last_scan = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if rescan_req.swap(false, Ordering::Relaxed)
            || last_scan.elapsed() >= Duration::from_secs(1)
        {
            let attached = router.attach_matching(&filter);
            if let Ok(mut guard) = state.lock() {
                guard.attached_streams = attached;
            }
            last_scan = Instant::now();
        }
        thread::sleep(Duration::from_millis(120));
    }
    router.restore();
}

fn run_audio_render(
    state: Arc<Mutex<AudioState>>,
    cap_queue: Arc<Mutex<VecDeque<Vec<f32>>>>,
    mut play_child: Option<Child>,
    stop: Arc<AtomicBool>,
) {
    let mut stdin = play_child.as_mut().and_then(|c| c.stdin.take());
    if let Some(ref w) = stdin {
        let _ = unsafe { libc::fcntl(w.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    }

    let mut pcm = [0.0f32; BLOCK_SAMPLES];
    let mut out_bytes = [0u8; BLOCK_BYTES];
    let block_dur = Duration::from_micros(((BLOCK_FRAMES as f64 / 48_000.0) * 1_000_000.0) as u64);
    let mut next_tick = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let in_block = cap_queue.lock().ok().and_then(|mut q| q.pop_front());
        if let Ok(mut guard) = state.lock() {
            match guard.mode {
                PlayMode::Fx => {
                    if let Some(ref src) = in_block {
                        pcm.copy_from_slice(src);
                    } else {
                        pcm.fill(0.0);
                    }
                    guard.fx.process_block(&mut pcm);
                }
                PlayMode::Synth => {
                    guard.synth.process_block(&mut pcm);
                    guard.fx.spectrum.push_block(&pcm);
                    guard.fx.out_peak_l = guard.synth.peak_l;
                    guard.fx.out_peak_r = guard.synth.peak_r;
                }
            }
        }

        if let Some(ref mut w) = stdin {
            let (chunks, _) = out_bytes.as_chunks_mut::<4>();
            for (dst, &sample) in chunks.iter_mut().zip(&pcm) {
                *dst = sample.to_le_bytes();
            }
            if w.write_all(&out_bytes).is_err() {
                stdin = None;
            }
        } else {
            next_tick += block_dur;
            let now = Instant::now();
            if next_tick > now {
                thread::sleep(next_tick - now);
            } else {
                next_tick = now;
            }
        }
    }

    drop(stdin);
    if let Some(mut c) = play_child {
        let _ = c.kill();
        let _ = c.wait();
    }
}
