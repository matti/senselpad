//! 24-bit truecolor terminal Kaoss Pad UI (`senselpad tui`).

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::dsp::{ActiveNote, KaossEngine, LooperState, Program, TouchInput};
use crate::evdev::TouchpadInput;
use crate::hid::SenselForceFeed;

static STOP_TUI: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sig(_sig: libc::c_int) {
    STOP_TUI.store(true, Ordering::Relaxed);
}

struct RawTermGuard {
    fd: i32,
    orig_termios: libc::termios,
    orig_flags: i32,
}

impl RawTermGuard {
    fn enter() -> io::Result<Self> {
        let fd = libc::STDIN_FILENO;
        let mut orig_termios = unsafe { std::mem::zeroed::<libc::termios>() };
        if unsafe { libc::tcgetattr(fd, &raw mut orig_termios) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = orig_termios;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw const raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let orig_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if orig_flags >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFL, orig_flags | libc::O_NONBLOCK) };
        }
        print!("\x1b[?1049h\x1b[?25l\x1b[2J");
        let _ = io::stdout().flush();
        Ok(Self {
            fd,
            orig_termios,
            orig_flags,
        })
    }
}

impl Drop for RawTermGuard {
    fn drop(&mut self) {
        let _ = unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &raw const self.orig_termios) };
        if self.orig_flags >= 0 {
            let _ = unsafe { libc::fcntl(self.fd, libc::F_SETFL, self.orig_flags) };
        }
        print!("\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
    }
}

fn sensor_row(display_row: usize, rows: usize) -> usize {
    rows - 1 - display_row
}

fn kaoss_rgb(t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    // Deep violet -> electric magenta -> cyan -> glowing white-gold
    const STOPS: [(f32, [f32; 3]); 5] = [
        (0.00, [10.0, 10.0, 22.0]),
        (0.25, [90.0, 18.0, 110.0]),
        (0.55, [225.0, 40.0, 130.0]),
        (0.80, [40.0, 215.0, 240.0]),
        (1.00, [255.0, 248.0, 200.0]),
    ];
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = (t - t0) / (t1 - t0).max(1e-6);
            return (
                (c0[0] + (c1[0] - c0[0]) * u) as u8,
                (c0[1] + (c1[1] - c0[1]) * u) as u8,
                (c0[2] + (c1[2] - c0[2]) * u) as u8,
            );
        }
    }
    (255, 248, 200)
}

pub fn run(
    engine: Arc<Mutex<KaossEngine>>,
    evdev: &TouchpadInput,
    hid: &SenselForceFeed,
    audio_backend: &str,
) -> Result<(), String> {
    STOP_TUI.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGINT, on_sig as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_sig as *const () as libc::sighandler_t);
    }

    let _guard = RawTermGuard::enter().map_err(|e| format!("failed to enter raw terminal: {e}"))?;
    let mut stdin = io::stdin();
    let mut keys = [0u8; 32];
    let mut out = String::with_capacity(16384);

    while !STOP_TUI.load(Ordering::Relaxed) {
        if let Ok(n) = stdin.read(&mut keys) {
            for &b in &keys[..n] {
                match b {
                    b'q' | b'Q' | 0x1b | 0x03 => {
                        STOP_TUI.store(true, Ordering::Relaxed);
                    }
                    b'1'..=b'8' => {
                        if let Some(p) = Program::from_number(b - b'0')
                            && let Ok(mut g) = engine.lock()
                        {
                            g.set_program(p);
                        }
                    }
                    b' ' | b'h' | b'H' => {
                        if let Ok(mut g) = engine.lock() {
                            g.toggle_hold();
                        }
                    }
                    b'l' | b'L' => {
                        if let Ok(mut g) = engine.lock() {
                            g.toggle_loop();
                        }
                    }
                    b'c' | b'C' => {
                        if let Ok(mut g) = engine.lock() {
                            g.clear_loop();
                        }
                    }
                    b's' | b'S' => {
                        if let Ok(mut g) = engine.lock() {
                            g.scale = g.scale.next();
                        }
                    }
                    b'r' | b'R' => {
                        if let Ok(mut g) = engine.lock() {
                            g.cycle_root();
                        }
                    }
                    b'd' | b'D' => {
                        if let Ok(mut g) = engine.lock() {
                            g.delay_mode = g.delay_mode.next();
                        }
                    }
                    b'+' | b'=' => {
                        if let Ok(mut g) = engine.lock() {
                            let next_bpm = g.bpm + 4.0;
                            g.set_bpm(next_bpm);
                        }
                    }
                    b'-' | b'_' => {
                        if let Ok(mut g) = engine.lock() {
                            let next_bpm = g.bpm - 4.0;
                            g.set_bpm(next_bpm);
                        }
                    }
                    b'g' | b'G' => {
                        let _ = evdev.toggle_grab();
                    }
                    b't' | b'T' => {
                        hid.tare();
                    }
                    _ => {}
                }
            }
        }
        if STOP_TUI.load(Ordering::Relaxed) {
            break;
        }

        let ev_snap = evdev.snapshot();
        let hid_snap = hid.snapshot();

        let touches: Vec<TouchInput> = ev_snap
            .fingers
            .iter()
            .map(|f| TouchInput {
                id: f.tracking_id,
                x: f.x,
                y: f.y,
                force_z: hid_snap.force_z,
            })
            .collect();

        let (
            program,
            scale_name,
            root_name,
            bpm,
            hold,
            delay_name,
            looper_state,
            loop_prog,
            notes,
            peak_l,
            peak_r,
            scope,
        ) = if let Ok(mut g) = engine.lock() {
            g.update_touches(&touches, hid_snap.force_z);
            (
                g.program,
                g.scale.name(),
                g.root_name(),
                g.bpm,
                g.hold,
                g.delay_mode.name(),
                g.looper_state,
                g.loop_progress,
                g.active_notes(),
                g.peak_l,
                g.peak_r,
                g.scope_ordered(),
            )
        } else {
            continue;
        };

        render(
            &mut out,
            audio_backend,
            &ev_snap,
            &hid_snap,
            program,
            scale_name,
            root_name,
            bpm,
            hold,
            delay_name,
            looper_state,
            loop_prog,
            &notes,
            peak_l,
            peak_r,
            &scope,
        );
        let mut stdout = io::stdout();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();

        thread::sleep(Duration::from_millis(25));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render(
    out: &mut String,
    audio_backend: &str,
    ev: &crate::evdev::EvdevTouchSnapshot,
    hid: &crate::hid::SenselForceSnapshot,
    program: Program,
    scale_name: &str,
    root_name: &str,
    bpm: f32,
    hold: bool,
    delay_name: &str,
    looper_state: LooperState,
    loop_prog: f32,
    notes: &[ActiveNote],
    peak_l: f32,
    peak_r: f32,
    scope: &[f32],
) {
    out.clear();
    out.push_str("\x1b[H");
    let hold_badge = if hold {
        "\x1b[1;30;46m HOLD \x1b[0m"
    } else {
        "\x1b[90m hold \x1b[0m"
    };
    let grab_badge = if ev.grabbed {
        "\x1b[1;30;42m GRABBED \x1b[0m"
    } else {
        "\x1b[1;30;43m PASSIVE \x1b[0m"
    };
    let loop_badge = match looper_state {
        LooperState::Empty => "\x1b[90m LOOP:EMPTY \x1b[0m".to_owned(),
        LooperState::Recording => format!("\x1b[1;37;41m REC {:3.0}% \x1b[0m", loop_prog * 100.0),
        LooperState::Playing => format!("\x1b[1;30;42m PLAY {:3.0}% \x1b[0m", loop_prog * 100.0),
        LooperState::Overdubbing => {
            format!("\x1b[1;30;45m DUB {:3.0}% \x1b[0m", loop_prog * 100.0)
        }
    };

    let _ = writeln!(
        out,
        "\x1b[1;38;2;255;70;170msenselpad\x1b[0m  \x1b[1m{}: {}\x1b[0m  |  {scale_name} ({root_name})  {bpm:.0} BPM  DLY:{delay_name}  {hold_badge} {grab_badge} {loop_badge}\x1b[K",
        program.number(),
        program.name()
    );
    let _ = writeln!(
        out,
        "\x1b[90m{}  |  Audio: {}  |  HID:{:.1} FPS\x1b[0m\x1b[K",
        program.role_hint(),
        audio_backend,
        hid.fps
    );

    let rows = hid.num_rows.max(1);
    let cols = hid.num_cols.max(1);
    let scale = (hid.max_abs_cap as f32).max(240.0);

    let mut markers: Vec<(usize, usize)> = Vec::new();
    for f in &ev.fingers {
        let col = ((f.x * (cols.saturating_sub(1) as f32)).round() as usize).min(cols - 1);
        let disp_row =
            (((1.0 - f.y) * (rows.saturating_sub(1) as f32)).round() as usize).min(rows - 1);
        markers.push((disp_row, col));
    }

    let _ = writeln!(out, "\x1b[90m+{}+\x1b[0m\x1b[K", "-".repeat(cols * 2));
    for r_pair in (0..rows).step_by(2) {
        out.push_str("\x1b[90m|\x1b[0m");
        for c in 0..cols {
            let v_top = hid.mutual[sensor_row(r_pair, rows) * cols + c].abs() as f32;
            let v_bot = if r_pair + 1 < rows {
                hid.mutual[sensor_row(r_pair + 1, rows) * cols + c].abs() as f32
            } else {
                0.0
            };
            let (mut fr, mut fg, mut fb) = kaoss_rgb(v_top / scale);
            let (mut br, mut bg, mut bb) = kaoss_rgb(v_bot / scale);

            for &(mr, mc) in &markers {
                if mc == c && mr == r_pair {
                    (fr, fg, fb) = (60, 255, 235);
                }
                if mc == c && mr == r_pair + 1 {
                    (br, bg, bb) = (60, 255, 235);
                }
            }
            let _ = write!(
                out,
                "\x1b[38;2;{fr};{fg};{fb};48;2;{br};{bg};{bb}m\u{2580}\u{2580}"
            );
        }
        out.push_str("\x1b[0m\x1b[90m|\x1b[0m\x1b[K\n");
    }
    let _ = writeln!(out, "\x1b[90m+{}+\x1b[0m\x1b[K", "-".repeat(cols * 2));

    // Notes + Force Z + VU meters
    let notes_str = if notes.is_empty() {
        "---".to_owned()
    } else {
        notes
            .iter()
            .map(|n| format!("{}({:.0}Hz)", n.note, n.hz))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let z_bars = (hid.force_z * 16.0).round() as usize;
    let vu_l = (peak_l * 12.0).round() as usize;
    let vu_r = (peak_r * 12.0).round() as usize;
    let _ = writeln!(
        out,
        "Notes: \x1b[1;36m{:<26}\x1b[0m  Force Z [\x1b[35m{}{}\x1b[0m] {:3.0}%  Palms:{}  L[\x1b[32m{}{}\x1b[0m] R[\x1b[32m{}{}\x1b[0m]\x1b[K",
        notes_str,
        "#".repeat(z_bars),
        ".".repeat(16usize.saturating_sub(z_bars)),
        hid.force_z * 100.0,
        ev.palm_count,
        "#".repeat(vu_l),
        ".".repeat(12usize.saturating_sub(vu_l)),
        "#".repeat(vu_r),
        ".".repeat(12usize.saturating_sub(vu_r)),
    );

    // Compact waveform sparkline
    const BARS: [char; 8] = ['_', '.', ':', '-', '=', '+', '*', '#'];
    let mut wave = String::with_capacity(scope.len());
    for &s in scope.iter().take(48) {
        let idx = ((s.abs() * 7.5).round() as usize).min(BARS.len() - 1);
        wave.push(BARS[idx]);
    }
    let _ = writeln!(out, "Scope: \x1b[35m{wave}\x1b[0m\x1b[K");

    // Program bar
    out.push_str("Prog: ");
    for p in Program::ALL {
        if p == program {
            let _ = write!(out, "\x1b[1;30;45m [{} {}] \x1b[0m", p.number(), p.name());
        } else {
            let _ = write!(out, "\x1b[90m {} \x1b[0m", p.number());
        }
    }
    out.push_str("\x1b[K\n");
    out.push_str(
        "\x1b[90m[1-8]Prog [Space]Hold [l]Loop [c]Clear [s]Scale [r]Root [d]Delay [+/-]BPM [g]Grab [t]Tare [q]Quit\x1b[0m\x1b[K\n\x1b[J",
    );
}

#[cfg(test)]
mod tests {
    use super::sensor_row;

    #[test]
    fn sensor_row_flips_y_correctly() {
        assert_eq!(sensor_row(0, 20), 19);
        assert_eq!(sensor_row(19, 20), 0);
    }
}
