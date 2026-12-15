//! 24-bit truecolor terminal Kaoss Pad console (`FX` live PipeWire audio processor + `SYNTH`)
//! featuring a 20x30 capacitive heatmap, touch crosshairs, Force Z meter, and 20-band spectrum.

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::audio::AudioSession;
use crate::cli::PlayMode;
use crate::desktop_pad::{DesktopTouchpadGuard, PadMode};
use crate::dsp::{LooperState, Program, fuse_touches};
use crate::evdev::TouchpadInput;
use crate::fx::{FxProgram, SPECTRUM_BANDS};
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
    const PAL: [(f32, [f32; 3]); 5] = [
        (0.00, [10.0, 10.0, 22.0]),
        (0.25, [90.0, 18.0, 110.0]),
        (0.55, [225.0, 40.0, 130.0]),
        (0.80, [40.0, 215.0, 240.0]),
        (1.00, [255.0, 248.0, 200.0]),
    ];
    for w in PAL.windows(2) {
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

fn spectrum_rgb(band: usize) -> (u8, u8, u8) {
    let t = band as f32 / (SPECTRUM_BANDS.saturating_sub(1).max(1)) as f32;
    let r = (40.0 + t * 215.0) as u8;
    let g = (230.0 - (t - 0.35).abs() * 160.0).clamp(60.0, 240.0) as u8;
    let b = (255.0 - t * 140.0) as u8;
    (r, g, b)
}

pub fn run(
    session: &AudioSession,
    evdev: &TouchpadInput,
    hid: &SenselForceFeed,
    desktop_pad: &mut DesktopTouchpadGuard,
) -> Result<(), String> {
    STOP_TUI.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGINT, on_sig as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_sig as *const () as libc::sighandler_t);
    }

    let _guard = RawTermGuard::enter().map_err(|e| format!("failed to enter raw terminal: {e}"))?;
    let mut stdin = io::stdin();
    let mut keys = [0u8; 32];
    let mut out = String::with_capacity(20480);
    let filter_label = session.filter_label();

    while !STOP_TUI.load(Ordering::Relaxed) {
        if let Ok(n) = stdin.read(&mut keys) {
            for &b in &keys[..n] {
                match b {
                    b'q' | b'Q' | 0x1b | 0x03 => {
                        STOP_TUI.store(true, Ordering::Relaxed);
                    }
                    b'g' | b'G' | b'\t' => {
                        desktop_pad.toggle();
                    }
                    b'1'..=b'8' => {
                        let num = b - b'0';
                        if let Ok(mut g) = session.state.lock() {
                            match g.mode {
                                PlayMode::Fx => {
                                    if let Some(p) = FxProgram::from_number(num) {
                                        g.fx.set_program(p);
                                    }
                                }
                                PlayMode::Synth => {
                                    if let Some(p) = Program::from_number(num) {
                                        g.synth.set_program(p);
                                    }
                                }
                            }
                        }
                    }
                    b'm' | b'M' => {
                        if let Ok(mut g) = session.state.lock() {
                            g.mode = match g.mode {
                                PlayMode::Fx => PlayMode::Synth,
                                PlayMode::Synth => PlayMode::Fx,
                            };
                        }
                    }
                    b' ' | b'h' | b'H' => {
                        if let Ok(mut g) = session.state.lock() {
                            match g.mode {
                                PlayMode::Fx => g.fx.toggle_hold(),
                                PlayMode::Synth => g.synth.toggle_hold(),
                            }
                        }
                    }
                    b'b' | b'B' => {
                        if let Ok(mut g) = session.state.lock() {
                            g.fx.toggle_bypass();
                        }
                    }
                    b'l' | b'L' => {
                        if let Ok(mut g) = session.state.lock() {
                            if g.mode == PlayMode::Synth {
                                g.synth.toggle_loop();
                            } else {
                                g.fx.set_program(FxProgram::BeatRepeat);
                                g.fx.toggle_hold();
                            }
                        }
                    }
                    b'c' | b'C' => {
                        if let Ok(mut g) = session.state.lock() {
                            g.synth.clear_loop();
                        }
                    }
                    b's' | b'S' => {
                        if let Ok(mut g) = session.state.lock() {
                            g.synth.scale = g.synth.scale.next();
                        }
                    }
                    b'r' | b'R' => {
                        if let Ok(mut g) = session.state.lock() {
                            g.synth.cycle_root();
                        }
                    }
                    b'd' | b'D' => {
                        if let Ok(mut g) = session.state.lock() {
                            if g.mode == PlayMode::Synth {
                                g.synth.delay_mode = g.synth.delay_mode.next();
                            } else {
                                g.fx.set_program(FxProgram::DubDelay);
                            }
                        }
                    }
                    b'+' | b'=' => {
                        if let Ok(mut g) = session.state.lock() {
                            let next = g.fx.bpm + 4.0;
                            g.fx.set_bpm(next);
                            g.synth.set_bpm(next);
                        }
                    }
                    b'-' | b'_' => {
                        if let Ok(mut g) = session.state.lock() {
                            let next = g.fx.bpm - 4.0;
                            g.fx.set_bpm(next);
                            g.synth.set_bpm(next);
                        }
                    }
                    b'a' | b'A' => session.rescan_apps(),
                    b't' | b'T' => hid.tare(),
                    _ => {}
                }
            }
        }
        if STOP_TUI.load(Ordering::Relaxed) {
            break;
        }

        let ev_snap = evdev.snapshot();
        let hid_snap = hid.snapshot();
        let pad_mode = desktop_pad.mode();
        let cursor_suppressed = desktop_pad.cursor_suppressed();
        let (touches, input_source, force_z) = match pad_mode {
            PadMode::Kaoss => {
                let (t, src) = fuse_touches(&ev_snap, &hid_snap, None);
                (t, src, hid_snap.force_z)
            }
            PadMode::Desktop => (Vec::new(), "PAUSED", 0.0),
        };
        session.update_touches(&touches, force_z);

        let snap_view = if let Ok(g) = session.state.lock() {
            Some(UiSnapshot {
                mode: g.mode.clone(),
                pad_mode,
                cursor_suppressed,
                fx_prog: g.fx.program,
                synth_prog: g.synth.program,
                fx_readout: g.fx.param_readout(),
                fx_hold: g.fx.hold,
                fx_bypass: g.fx.bypass,
                fx_active: g.fx.is_engaged(),
                fx_x: g.fx.x,
                fx_y: g.fx.y,
                bpm: g.fx.bpm,
                scale_name: g.synth.scale.name(),
                root_name: g.synth.root_name(),
                synth_hold: g.synth.hold,
                delay_name: g.synth.delay_mode.name(),
                looper_state: g.synth.looper_state,
                loop_prog: g.synth.loop_progress,
                notes: g.synth.active_notes(),
                in_peak_l: g.fx.in_peak_l,
                in_peak_r: g.fx.in_peak_r,
                out_peak_l: g.fx.out_peak_l,
                out_peak_r: g.fx.out_peak_r,
                spectrum: g.fx.spectrum.bands,
                backend: g.active_backend.clone(),
                attached: g.attached_streams.clone(),
                routing_error: g.routing_error.clone(),
            })
        } else {
            None
        };

        if let Some(ui) = snap_view {
            render(
                &mut out,
                &filter_label,
                input_source,
                &ev_snap,
                &hid_snap,
                &ui,
            );
            let mut stdout = io::stdout();
            let _ = stdout.write_all(out.as_bytes());
            let _ = stdout.flush();
        }

        thread::sleep(Duration::from_millis(25));
    }

    Ok(())
}

struct UiSnapshot {
    mode: PlayMode,
    pad_mode: PadMode,
    cursor_suppressed: bool,
    fx_prog: FxProgram,
    synth_prog: Program,
    fx_readout: String,
    fx_hold: bool,
    fx_bypass: bool,
    fx_active: bool,
    fx_x: f32,
    fx_y: f32,
    bpm: f32,
    scale_name: &'static str,
    root_name: &'static str,
    synth_hold: bool,
    delay_name: &'static str,
    looper_state: LooperState,
    loop_prog: f32,
    notes: Vec<crate::dsp::ActiveNote>,
    in_peak_l: f32,
    in_peak_r: f32,
    out_peak_l: f32,
    out_peak_r: f32,
    spectrum: [f32; SPECTRUM_BANDS],
    backend: String,
    attached: Vec<String>,
    routing_error: Option<String>,
}

fn render(
    out: &mut String,
    filter_label: &str,
    input_source: &str,
    ev: &crate::evdev::EvdevTouchSnapshot,
    hid: &crate::hid::SenselForceSnapshot,
    ui: &UiSnapshot,
) {
    out.clear();
    out.push_str("\x1b[H");

    let mode_badge = match ui.mode {
        PlayMode::Fx => format!("\x1b[1;30;45m FX: {filter_label} \x1b[0m"),
        PlayMode::Synth => "\x1b[1;30;46m SYNTH \x1b[0m".to_owned(),
    };
    let pad_badge = match ui.pad_mode {
        PadMode::Kaoss if ui.cursor_suppressed => "\x1b[1;30;42m PAD:KAOSS (cursor off) \x1b[0m",
        PadMode::Kaoss => "\x1b[1;30;42m PAD:KAOSS \x1b[0m",
        PadMode::Desktop => "\x1b[1;30;43m PAD:DESKTOP (paused) \x1b[0m",
    };
    let hold_on = match ui.mode {
        PlayMode::Fx => ui.fx_hold,
        PlayMode::Synth => ui.synth_hold,
    };
    let hold_badge = if hold_on {
        "\x1b[1;30;46m HOLD \x1b[0m"
    } else {
        "\x1b[90m hold \x1b[0m"
    };

    let (prog_line, hint_line) = match ui.mode {
        PlayMode::Fx => {
            let bypass_badge = if ui.fx_bypass {
                "\x1b[1;37;41m BYPASS \x1b[0m"
            } else if ui.fx_active {
                "\x1b[1;30;42m ENGAGED \x1b[0m"
            } else {
                "\x1b[90m DRY \x1b[0m"
            };
            (
                format!(
                    "\x1b[1m{}: {}\x1b[0m  {bypass_badge}  {hold_badge}  {:.0} BPM",
                    ui.fx_prog.number(),
                    ui.fx_prog.name(),
                    ui.bpm
                ),
                format!(
                    "{}  |  \x1b[36m{}\x1b[0m",
                    ui.fx_prog.role_hint(),
                    ui.fx_readout
                ),
            )
        }
        PlayMode::Synth => {
            let loop_badge = match ui.looper_state {
                LooperState::Empty => "\x1b[90m LOOP:EMPTY \x1b[0m".to_owned(),
                LooperState::Recording => {
                    format!("\x1b[1;37;41m REC {:3.0}% \x1b[0m", ui.loop_prog * 100.0)
                }
                LooperState::Playing => {
                    format!("\x1b[1;30;42m PLAY {:3.0}% \x1b[0m", ui.loop_prog * 100.0)
                }
                LooperState::Overdubbing => {
                    format!("\x1b[1;30;45m DUB {:3.0}% \x1b[0m", ui.loop_prog * 100.0)
                }
            };
            (
                format!(
                    "\x1b[1m{}: {}\x1b[0m  {} ({})  DLY:{}  {hold_badge} {loop_badge}  {:.0} BPM",
                    ui.synth_prog.number(),
                    ui.synth_prog.name(),
                    ui.scale_name,
                    ui.root_name,
                    ui.delay_name,
                    ui.bpm
                ),
                ui.synth_prog.role_hint().to_owned(),
            )
        }
    };

    let _ = writeln!(
        out,
        "\x1b[1;38;2;255;70;170msenselpad\x1b[0m {mode_badge} {pad_badge}  {prog_line}\x1b[K"
    );
    let _ = writeln!(
        out,
        "\x1b[90m{hint_line}  |  HID:{:.1} FPS  SRC:{input_source}\x1b[0m\x1b[K",
        hid.fps
    );

    let rows = hid.num_rows.max(1);
    let cols = hid.num_cols.max(1);
    let scale = (hid.max_abs_cap as f32).max(240.0);

    let mut markers: Vec<(usize, usize)> = Vec::new();
    match ui.mode {
        PlayMode::Fx if ui.fx_active => {
            let col = ((ui.fx_x * (cols.saturating_sub(1) as f32)).round() as usize).min(cols - 1);
            let disp_row = (((1.0 - ui.fx_y) * (rows.saturating_sub(1) as f32)).round() as usize)
                .min(rows - 1);
            markers.push((disp_row, col));
        }
        PlayMode::Synth => {
            for n in &ui.notes {
                let col = ((n.x * (cols.saturating_sub(1) as f32)).round() as usize).min(cols - 1);
                let disp_row = (((1.0 - n.y) * (rows.saturating_sub(1) as f32)).round() as usize)
                    .min(rows - 1);
                markers.push((disp_row, col));
            }
        }
        _ => {}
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

    // 3-row 24-bit 20-band spectrum analyzer (45 Hz .. 14 kHz)
    const SPEC_HEIGHT: usize = 3;
    for row in (0..SPEC_HEIGHT).rev() {
        out.push_str(if row == 2 {
            "Spec  |"
        } else if row == 1 {
            "45-14k|"
        } else {
            "Hz    |"
        });
        for (band_idx, &lvl) in ui.spectrum.iter().enumerate() {
            let filled = (lvl * SPEC_HEIGHT as f32) - row as f32;
            let (r, g, b) = spectrum_rgb(band_idx);
            if filled >= 0.65 {
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m\u{2588}\u{2588}\x1b[0m ");
            } else if filled >= 0.25 {
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m\u{2584}\u{2584}\x1b[0m ");
            } else {
                out.push_str("\x1b[90m..\x1b[0m ");
            }
        }
        out.push_str("\x1b[K\n");
    }

    // Audio routing + meters + Force Z
    let stream_status = if let Some(ref err) = ui.routing_error {
        format!("\x1b[31mError: {err}\x1b[0m")
    } else if ui.attached.is_empty() {
        format!(
            "\x1b[33mWaiting for '{filter_label}' stream (press [a] after pressing Play)\x1b[0m"
        )
    } else {
        format!("\x1b[32mAttached: {}\x1b[0m", ui.attached.join(", "))
    };
    let z_bars = (hid.force_z * 14.0).round() as usize;
    let in_vu = (((ui.in_peak_l + ui.in_peak_r) * 0.5) * 10.0).round() as usize;
    let out_vu = (((ui.out_peak_l + ui.out_peak_r) * 0.5) * 10.0).round() as usize;

    let _ = writeln!(
        out,
        "Force Z [\x1b[35m{}{}\x1b[0m] {:3.0}%  IN[\x1b[36m{}{}\x1b[0m] OUT[\x1b[32m{}{}\x1b[0m]  {}\x1b[K",
        "#".repeat(z_bars),
        ".".repeat(14usize.saturating_sub(z_bars)),
        hid.force_z * 100.0,
        "#".repeat(in_vu),
        ".".repeat(10usize.saturating_sub(in_vu)),
        "#".repeat(out_vu),
        ".".repeat(10usize.saturating_sub(out_vu)),
        ui.backend,
    );
    let _ = writeln!(
        out,
        "Audio: {stream_status}  (Palms filtered: {})\x1b[K",
        ev.palm_count
    );

    // Program bar
    out.push_str("Prog: ");
    match ui.mode {
        PlayMode::Fx => {
            for p in FxProgram::ALL {
                if p == ui.fx_prog {
                    let _ = write!(out, "\x1b[1;30;45m [{} {}] \x1b[0m", p.number(), p.name());
                } else {
                    let _ = write!(out, "\x1b[90m {}:{} \x1b[0m", p.number(), p.name());
                }
            }
        }
        PlayMode::Synth => {
            for p in Program::ALL {
                if p == ui.synth_prog {
                    let _ = write!(out, "\x1b[1;30;46m [{} {}] \x1b[0m", p.number(), p.name());
                } else {
                    let _ = write!(out, "\x1b[90m {} \x1b[0m", p.number());
                }
            }
        }
    }
    out.push_str("\x1b[K\n");
    out.push_str(
        "\x1b[90m[1-8]Prog [g/Tab]Kaoss/Desktop [m]FX/Synth [Space]Hold [b]Bypass [a]Attach [t]Tare [+/-]BPM [q]Quit\x1b[0m\x1b[K\n\x1b[J",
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
