//! PipeWire (`pw-cat`) / ALSA (`aplay`) stereo 48 kHz float32 audio stream driver.

use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::dsp::KaossEngine;

const BLOCK_FRAMES: usize = 256;

pub struct AudioEngine {
    pub active_backend: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl AudioEngine {
    pub fn start(engine: Arc<Mutex<KaossEngine>>, enabled: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let (child, backend) = if enabled {
            spawn_audio_sink()
        } else {
            (None, "silent (--no-audio)".to_owned())
        };

        let handle = thread::spawn(move || {
            run_audio_loop(engine, child, stop_bg);
        });

        Self {
            active_backend: backend,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn spawn_audio_sink() -> (Option<Child>, String) {
    if let Ok(child) = Command::new("pw-cat")
        .args([
            "--playback",
            "--raw",
            "--rate",
            "48000",
            "--channels",
            "2",
            "--format",
            "f32",
            "--latency",
            "15ms",
            "--media-role",
            "Music",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return (Some(child), "PipeWire (pw-cat 48kHz f32)".to_owned());
    }

    if let Ok(child) = Command::new("aplay")
        .args([
            "-q", "-t", "raw", "-f", "FLOAT_LE", "-r", "48000", "-c", "2",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return (Some(child), "ALSA (aplay 48kHz f32)".to_owned());
    }

    (None, "headless (no audio sink)".to_owned())
}

fn run_audio_loop(
    engine: Arc<Mutex<KaossEngine>>,
    mut child: Option<Child>,
    stop: Arc<AtomicBool>,
) {
    let mut pcm = [0.0f32; BLOCK_FRAMES * 2];
    let mut bytes = [0u8; BLOCK_FRAMES * 2 * 4];
    let mut stdin = child.as_mut().and_then(|c| c.stdin.take());
    if let Some(ref w) = stdin {
        // Keep kernel pipe buffer small (~10 ms at 48 kHz stereo f32) for responsive touch latency.
        let _ = unsafe { libc::fcntl(w.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    }
    let block_dur = Duration::from_micros(((BLOCK_FRAMES as f64 / 48_000.0) * 1_000_000.0) as u64);
    let mut next_tick = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        if let Ok(mut guard) = engine.lock() {
            guard.process_block(&mut pcm);
        }

        if let Some(ref mut w) = stdin {
            let (chunks, _) = bytes.as_chunks_mut::<4>();
            for (dst, &sample) in chunks.iter_mut().zip(&pcm) {
                *dst = sample.to_le_bytes();
            }
            if w.write_all(&bytes).is_err() {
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
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
}
