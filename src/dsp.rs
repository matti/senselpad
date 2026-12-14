//! Pure, allocation-frugal stereo Kaoss Pad DSP engine:
//! scale quantization, 8 polyphonic/rhythmic synth programs, stereo ping-pong delay,
//! and 4-bar BPM-synced stereo looper.

use std::f32::consts::TAU;

pub const SAMPLE_RATE: f32 = 48_000.0;
pub const MAX_VOICES: usize = 4;
pub const SCOPE_LEN: usize = 64;
const MAX_DELAY_SAMPLES: usize = (SAMPLE_RATE as usize) * 2;
const MAX_LOOP_FRAMES: usize = (SAMPLE_RATE as usize) * 16;

const NOTE_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    MinorPentatonic,
    Dorian,
    Phrygian,
    MajorPentatonic,
    Hirajoshi,
    HarmonicMinor,
    Chromatic,
    Free,
}

impl Scale {
    pub const ALL: [Self; 8] = [
        Self::MinorPentatonic,
        Self::Dorian,
        Self::Phrygian,
        Self::MajorPentatonic,
        Self::Hirajoshi,
        Self::HarmonicMinor,
        Self::Chromatic,
        Self::Free,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::MinorPentatonic => "Min Pent",
            Self::Dorian => "Dorian",
            Self::Phrygian => "Phrygian",
            Self::MajorPentatonic => "Maj Pent",
            Self::Hirajoshi => "Hirajoshi",
            Self::HarmonicMinor => "Harm Min",
            Self::Chromatic => "Chromatic",
            Self::Free => "Ribbon Free",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn intervals(self) -> &'static [i32] {
        match self {
            Self::MinorPentatonic => &[0, 3, 5, 7, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            Self::MajorPentatonic => &[0, 2, 4, 7, 9],
            Self::Hirajoshi => &[0, 2, 3, 7, 8],
            Self::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            Self::Free => &[],
        }
    }

    /// Map normalized horizontal position `x` (`0.0..=1.0`) and `root_midi` (e.g. `48` = C3)
    /// over `octaves` octaves into `(hz, note_label)`.
    pub fn quantize_hz(self, x: f32, root_midi: i32, octaves: f32) -> (f32, String) {
        let x = x.clamp(0.0, 1.0);
        let iv = self.intervals();
        if iv.is_empty() {
            let midi_f = root_midi as f32 + x * octaves * 12.0;
            let hz = 440.0 * 2.0f32.powf((midi_f - 69.0) / 12.0);
            let nearest = midi_f.round() as i32;
            return (hz, midi_note_name(nearest));
        }

        let oct_count = octaves.round().max(1.0) as usize;
        let total_steps = iv.len() * oct_count;
        let step_idx = ((x * total_steps as f32).floor() as usize).min(total_steps);
        let oct = step_idx / iv.len();
        let deg = step_idx % iv.len();
        let midi = root_midi + (oct as i32) * 12 + iv[deg];
        let hz = 440.0 * 2.0f32.powf((midi as f32 - 69.0) / 12.0);
        (hz, midi_note_name(midi))
    }
}

pub fn midi_note_name(midi: i32) -> String {
    let pc = midi.rem_euclid(12) as usize;
    let oct = midi.div_euclid(12) - 1;
    format!("{}{}", NOTE_NAMES[pc], oct)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    AcidBass = 1,
    SupersawLead = 2,
    SpacePad = 3,
    FmGlassBell = 4,
    KaossArp = 5,
    GlitchGranular = 6,
    DubChord = 7,
    SubDrone = 8,
}

impl Program {
    pub const ALL: [Self; 8] = [
        Self::AcidBass,
        Self::SupersawLead,
        Self::SpacePad,
        Self::FmGlassBell,
        Self::KaossArp,
        Self::GlitchGranular,
        Self::DubChord,
        Self::SubDrone,
    ];

    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::AcidBass),
            2 => Some(Self::SupersawLead),
            3 => Some(Self::SpacePad),
            4 => Some(Self::FmGlassBell),
            5 => Some(Self::KaossArp),
            6 => Some(Self::GlitchGranular),
            7 => Some(Self::DubChord),
            8 => Some(Self::SubDrone),
            _ => None,
        }
    }

    pub fn number(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AcidBass => "Acid 303",
            Self::SupersawLead => "Supersaw",
            Self::SpacePad => "Space Pad",
            Self::FmGlassBell => "FM Glass",
            Self::KaossArp => "Kaoss Arp",
            Self::GlitchGranular => "Glitch Grain",
            Self::DubChord => "Dub Chord",
            Self::SubDrone => "Sub Drone",
        }
    }

    pub fn role_hint(self) -> &'static str {
        match self {
            Self::AcidBass => "X:Bass Note  Y:303 Cutoff  Z:Resonance+Drive",
            Self::SupersawLead => "X:Lead Note  Y:Brightness  Z:Vibrato+Crunch",
            Self::SpacePad => "X:Chord Voice  Y:Shimmer  Z:Swell",
            Self::FmGlassBell => "X:Bell Pitch  Y:FM Index  Z:Overtone Bloom",
            Self::KaossArp => "X:Root Note  Y:Filter+Oct  Z:Gate Punch",
            Self::GlitchGranular => "X:Base Pitch  Y:Bitcrush  Z:Chaos Jitter",
            Self::DubChord => "X:Minor Chord  Y:Band Sweep  Z:Tape Drive",
            Self::SubDrone => "X:Sub Root  Y:Formant  Z:Analog Grit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayMode {
    Off,
    Space,
    Dub,
    Infinite,
}

impl DelayMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Space => "SPACE",
            Self::Dub => "DUB",
            Self::Infinite => "INF",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Space,
            Self::Space => Self::Dub,
            Self::Dub => Self::Infinite,
            Self::Infinite => Self::Off,
        }
    }

    fn params(self) -> (f32, f32, f32) {
        // (wet_mix, feedback, lp_damp_hz)
        match self {
            Self::Off => (0.0, 0.0, 8000.0),
            Self::Space => (0.34, 0.45, 5200.0),
            Self::Dub => (0.46, 0.68, 2800.0),
            Self::Infinite => (0.52, 0.88, 2200.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LooperState {
    Empty,
    Recording,
    Playing,
    Overdubbing,
}

impl LooperState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "EMPTY",
            Self::Recording => "REC",
            Self::Playing => "PLAY",
            Self::Overdubbing => "OVERDUB",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TouchInput {
    pub id: i32,
    pub x: f32,
    pub y: f32,
    pub force_z: f32,
}

#[derive(Debug, Clone)]
pub struct ActiveNote {
    pub slot: i32,
    pub x: f32,
    pub y: f32,
    pub hz: f32,
    pub note: String,
}

#[derive(Clone, Copy, Default)]
struct SvfFilter {
    low: f32,
    band: f32,
}

impl SvfFilter {
    #[inline]
    fn process(&mut self, input: f32, cutoff_hz: f32, resonance: f32) -> (f32, f32) {
        let f = (2.0 * (std::f32::consts::PI * cutoff_hz / SAMPLE_RATE).sin()).clamp(0.01, 0.92);
        let q = (1.0 - resonance.clamp(0.0, 0.93)).max(0.08);
        let high = input - self.low - q * self.band;
        self.band += f * high;
        self.low += f * self.band;
        // Soft guard against self-oscillation NaN
        self.low = self.low.clamp(-4.0, 4.0);
        self.band = self.band.clamp(-4.0, 4.0);
        (self.low, self.band)
    }
}

#[derive(Clone)]
struct Voice {
    touch_id: Option<i32>,
    gate: bool,
    env: f32,
    x: f32,
    y: f32,
    z: f32,
    target_hz: f32,
    hz: f32,
    note_label: String,
    phases: [f32; 5],
    svf_l: SvfFilter,
    svf_r: SvfFilter,
    hold_l: f32,
    hold_r: f32,
    hold_cnt: u32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            touch_id: None,
            gate: false,
            env: 0.0,
            x: 0.5,
            y: 0.5,
            z: 0.0,
            target_hz: 220.0,
            hz: 220.0,
            note_label: "A3".to_owned(),
            phases: [0.0; 5],
            svf_l: SvfFilter::default(),
            svf_r: SvfFilter::default(),
            hold_l: 0.0,
            hold_r: 0.0,
            hold_cnt: 0,
        }
    }
}

pub struct KaossEngine {
    pub program: Program,
    pub scale: Scale,
    pub root_midi: i32,
    pub bpm: f32,
    pub hold: bool,
    pub delay_mode: DelayMode,
    pub looper_state: LooperState,
    pub loop_progress: f32,
    pub peak_l: f32,
    pub peak_r: f32,
    pub scope: [f32; SCOPE_LEN],

    voices: [Voice; MAX_VOICES],
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    delay_pos: usize,
    delay_lp_l: f32,
    delay_lp_r: f32,
    loop_l: Vec<f32>,
    loop_r: Vec<f32>,
    loop_len: usize,
    loop_pos: usize,
    sample_clock: u64,
    noise_seed: u32,
    scope_idx: usize,
    scope_decim: u32,
}

impl Default for KaossEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl KaossEngine {
    pub fn new() -> Self {
        Self {
            program: Program::AcidBass,
            scale: Scale::MinorPentatonic,
            root_midi: 48, // C3
            bpm: 124.0,
            hold: false,
            delay_mode: DelayMode::Space,
            looper_state: LooperState::Empty,
            loop_progress: 0.0,
            peak_l: 0.0,
            peak_r: 0.0,
            scope: [0.0; SCOPE_LEN],
            voices: std::array::from_fn(|_| Voice::default()),
            delay_l: vec![0.0; MAX_DELAY_SAMPLES],
            delay_r: vec![0.0; MAX_DELAY_SAMPLES],
            delay_pos: 0,
            delay_lp_l: 0.0,
            delay_lp_r: 0.0,
            loop_l: vec![0.0; MAX_LOOP_FRAMES],
            loop_r: vec![0.0; MAX_LOOP_FRAMES],
            loop_len: 0,
            loop_pos: 0,
            sample_clock: 0,
            noise_seed: 0x1357_9BDF,
            scope_idx: 0,
            scope_decim: 0,
        }
    }

    pub fn set_program(&mut self, program: Program) {
        self.program = program;
    }

    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = bpm.clamp(60.0, 200.0);
    }

    pub fn cycle_root(&mut self) {
        let pc = (self.root_midi - 48).rem_euclid(12);
        self.root_midi = 48 + ((pc + 1) % 12);
    }

    pub fn root_name(&self) -> &'static str {
        NOTE_NAMES[self.root_midi.rem_euclid(12) as usize]
    }

    pub fn toggle_hold(&mut self) {
        self.hold = !self.hold;
        if !self.hold {
            for v in &mut self.voices {
                if v.touch_id.is_none() {
                    v.gate = false;
                }
            }
        }
    }

    pub fn toggle_loop(&mut self) {
        let bar_frames = ((4.0 * 60.0 / self.bpm) * SAMPLE_RATE * 2.0) as usize;
        let target_len = bar_frames.clamp((SAMPLE_RATE as usize) * 2, MAX_LOOP_FRAMES);
        match self.looper_state {
            LooperState::Empty => {
                self.loop_l[..target_len].fill(0.0);
                self.loop_r[..target_len].fill(0.0);
                self.loop_len = target_len;
                self.loop_pos = 0;
                self.looper_state = LooperState::Recording;
            }
            LooperState::Recording => {
                if self.loop_pos > (SAMPLE_RATE as usize / 4) {
                    self.loop_len = self.loop_pos.min(MAX_LOOP_FRAMES);
                    self.loop_pos = 0;
                    self.looper_state = LooperState::Playing;
                } else {
                    self.clear_loop();
                }
            }
            LooperState::Playing => {
                self.looper_state = LooperState::Overdubbing;
            }
            LooperState::Overdubbing => {
                self.looper_state = LooperState::Playing;
            }
        }
    }

    pub fn clear_loop(&mut self) {
        self.looper_state = LooperState::Empty;
        self.loop_len = 0;
        self.loop_pos = 0;
        self.loop_progress = 0.0;
    }

    pub fn active_notes(&self) -> Vec<ActiveNote> {
        let mut out = Vec::new();
        for v in &self.voices {
            if v.gate || v.env > 0.02 {
                out.push(ActiveNote {
                    slot: v.touch_id.unwrap_or(-1),
                    x: v.x,
                    y: v.y,
                    hz: v.hz,
                    note: v.note_label.clone(),
                });
            }
        }
        out
    }

    pub fn update_touches(&mut self, touches: &[TouchInput], global_force_z: f32) {
        let global_force_z = global_force_z.clamp(0.0, 1.0);

        if touches.is_empty() {
            for v in &mut self.voices {
                v.touch_id = None;
                if !self.hold {
                    v.gate = false;
                }
            }
            return;
        }

        if self.hold {
            // In hold mode, any new touch replaces stale latched voices
            for v in &mut self.voices {
                if !touches.iter().any(|t| Some(t.id) == v.touch_id) {
                    v.touch_id = None;
                    v.gate = false;
                }
            }
        } else {
            for v in &mut self.voices {
                if let Some(tid) = v.touch_id
                    && !touches.iter().any(|t| t.id == tid)
                {
                    v.touch_id = None;
                    v.gate = false;
                }
            }
        }

        for t in touches.iter().take(MAX_VOICES) {
            let voice_idx = self
                .voices
                .iter()
                .position(|v| v.touch_id == Some(t.id))
                .unwrap_or_else(|| {
                    self.voices
                        .iter()
                        .position(|v| !v.gate && v.env < 0.01)
                        .unwrap_or_default()
                });

            let x = t.x.clamp(0.0, 1.0);
            let y = t.y.clamp(0.0, 1.0);
            let z = t.force_z.max(global_force_z).clamp(0.0, 1.0);
            let octaves = match self.program {
                Program::AcidBass | Program::SubDrone => 2.0,
                _ => 2.5,
            };
            let base_midi = match self.program {
                Program::AcidBass | Program::SubDrone => self.root_midi - 12,
                _ => self.root_midi,
            };
            let (hz, label) = self.scale.quantize_hz(x, base_midi, octaves);

            let v = &mut self.voices[voice_idx];
            v.touch_id = Some(t.id);
            v.gate = true;
            v.x = x;
            v.y = y;
            v.z = z;
            v.target_hz = hz;
            if v.env < 0.01 {
                v.hz = hz;
            }
            v.note_label = label;
        }
    }

    pub fn process_block(&mut self, out_interleaved: &mut [f32]) {
        let (delay_wet, delay_fb, delay_damp_hz) = self.delay_mode.params();
        let beat_sec = 60.0 / self.bpm;
        let del_l_samps =
            ((beat_sec * 0.75 * SAMPLE_RATE) as usize).clamp(64, MAX_DELAY_SAMPLES - 1);
        let del_r_samps =
            ((beat_sec * 1.00 * SAMPLE_RATE) as usize).clamp(64, MAX_DELAY_SAMPLES - 1);
        let damp_coeff = (TAU * delay_damp_hz / SAMPLE_RATE).clamp(0.05, 0.95);

        let mut block_peak_l = 0.0f32;
        let mut block_peak_r = 0.0f32;

        let (pairs, _) = out_interleaved.as_chunks_mut::<2>();
        for pair in pairs {
            let mut synth_l = 0.0f32;
            let mut synth_r = 0.0f32;

            let step_16th = (self.sample_clock as f32 / (SAMPLE_RATE * beat_sec * 0.25)) as u64;
            let frac_16th = (self.sample_clock as f32 / (SAMPLE_RATE * beat_sec * 0.25)).fract();
            let noise = next_noise(&mut self.noise_seed);

            for v_idx in 0..MAX_VOICES {
                let (sl, sr) = render_voice(
                    &mut self.voices[v_idx],
                    self.program,
                    step_16th,
                    frac_16th,
                    noise,
                );
                synth_l += sl;
                synth_r += sr;
            }

            synth_l *= 0.78;
            synth_r *= 0.78;

            // Ping-pong stereo delay
            let read_l = (self.delay_pos + MAX_DELAY_SAMPLES - del_l_samps) % MAX_DELAY_SAMPLES;
            let read_r = (self.delay_pos + MAX_DELAY_SAMPLES - del_r_samps) % MAX_DELAY_SAMPLES;
            let tap_l = self.delay_l[read_l];
            let tap_r = self.delay_r[read_r];
            self.delay_lp_l += damp_coeff * (tap_l - self.delay_lp_l);
            self.delay_lp_r += damp_coeff * (tap_r - self.delay_lp_r);
            self.delay_l[self.delay_pos] = (synth_l + self.delay_lp_r * delay_fb).clamp(-1.5, 1.5);
            self.delay_r[self.delay_pos] = (synth_r + self.delay_lp_l * delay_fb).clamp(-1.5, 1.5);
            self.delay_pos = (self.delay_pos + 1) % MAX_DELAY_SAMPLES;

            let mut mix_l = synth_l + tap_l * delay_wet;
            let mut mix_r = synth_r + tap_r * delay_wet;

            // 4-bar Looper
            match self.looper_state {
                LooperState::Empty => {}
                LooperState::Recording if self.loop_len > 0 => {
                    self.loop_l[self.loop_pos] = mix_l;
                    self.loop_r[self.loop_pos] = mix_r;
                    self.loop_pos += 1;
                    self.loop_progress = self.loop_pos as f32 / self.loop_len as f32;
                    if self.loop_pos >= self.loop_len {
                        self.loop_pos = 0;
                        self.looper_state = LooperState::Playing;
                    }
                }
                LooperState::Playing if self.loop_len > 0 => {
                    let ll = self.loop_l[self.loop_pos];
                    let lr = self.loop_r[self.loop_pos];
                    mix_l += ll;
                    mix_r += lr;
                    self.loop_pos = (self.loop_pos + 1) % self.loop_len;
                    self.loop_progress = self.loop_pos as f32 / self.loop_len as f32;
                }
                LooperState::Overdubbing if self.loop_len > 0 => {
                    let ll = self.loop_l[self.loop_pos];
                    let lr = self.loop_r[self.loop_pos];
                    self.loop_l[self.loop_pos] = (ll * 0.92 + mix_l).clamp(-1.4, 1.4);
                    self.loop_r[self.loop_pos] = (lr * 0.92 + mix_r).clamp(-1.4, 1.4);
                    mix_l += ll;
                    mix_r += lr;
                    self.loop_pos = (self.loop_pos + 1) % self.loop_len;
                    self.loop_progress = self.loop_pos as f32 / self.loop_len as f32;
                }
                _ => {}
            }

            let out_l = (mix_l * 1.15).tanh().clamp(-0.99, 0.99);
            let out_r = (mix_r * 1.15).tanh().clamp(-0.99, 0.99);
            pair[0] = out_l;
            pair[1] = out_r;

            block_peak_l = block_peak_l.max(out_l.abs());
            block_peak_r = block_peak_r.max(out_r.abs());

            self.scope_decim += 1;
            if self.scope_decim >= 16 {
                self.scope_decim = 0;
                self.scope[self.scope_idx] = (out_l + out_r) * 0.5;
                self.scope_idx = (self.scope_idx + 1) % SCOPE_LEN;
            }
            self.sample_clock = self.sample_clock.wrapping_add(1);
        }

        self.peak_l = (self.peak_l * 0.85).max(block_peak_l);
        self.peak_r = (self.peak_r * 0.85).max(block_peak_r);
    }

    pub fn scope_ordered(&self) -> [f32; SCOPE_LEN] {
        let mut out = [0.0f32; SCOPE_LEN];
        for (i, dst) in out.iter_mut().enumerate() {
            *dst = self.scope[(self.scope_idx + i) % SCOPE_LEN];
        }
        out
    }
}

#[inline]
fn next_noise(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    ((*seed >> 9) as f32 / (u32::MAX >> 9) as f32) * 2.0 - 1.0
}

#[inline]
fn advance_phase(phase: &mut f32, hz: f32) -> f32 {
    *phase = (*phase + hz / SAMPLE_RATE).fract();
    *phase
}

#[inline]
fn saw(p: f32) -> f32 {
    p * 2.0 - 1.0
}

#[inline]
fn pulse(p: f32, width: f32) -> f32 {
    if p < width { 1.0 } else { -1.0 }
}

fn render_voice(
    v: &mut Voice,
    program: Program,
    step_16th: u64,
    frac_16th: f32,
    noise: f32,
) -> (f32, f32) {
    let atk = match program {
        Program::SpacePad => 0.0005,
        _ => 0.004,
    };
    let rel = match program {
        Program::SpacePad | Program::DubChord => 0.00018,
        _ => 0.0006,
    };
    if v.gate {
        v.env = (v.env + atk).min(1.0);
    } else {
        v.env = (v.env - rel).max(0.0);
    }
    if v.env <= 0.0001 {
        return (0.0, 0.0);
    }

    // Smooth portamento
    v.hz += (v.target_hz - v.hz) * 0.012;
    let y = v.y;
    let z = v.z;

    let (raw_l, raw_r, cutoff, res) = match program {
        Program::AcidBass => {
            let p0 = advance_phase(&mut v.phases[0], v.hz);
            let p1 = advance_phase(&mut v.phases[1], v.hz * 0.5);
            let p2 = advance_phase(&mut v.phases[2], v.hz * 1.004);
            let sig = saw(p0) * 0.55 + pulse(p2, 0.35 + y * 0.15) * 0.25 + (p1 * TAU).sin() * 0.4;
            let drive = 1.0 + z * 2.5;
            let shaped = (sig * drive).tanh();
            let cut = 180.0 * (42.0f32).powf(y) + z * 900.0;
            (shaped, shaped * 0.96, cut, (0.35 + z * 0.55).min(0.9))
        }
        Program::SupersawLead => {
            let vib = (advance_phase(&mut v.phases[4], 5.5) * TAU).sin() * z * 0.015;
            let f_base = v.hz * (1.0 + vib);
            let det = [-0.016, -0.007, 0.0, 0.007, 0.016];
            let mut l = 0.0f32;
            let mut r = 0.0f32;
            for (i, &d) in det.iter().enumerate() {
                let s = saw(advance_phase(&mut v.phases[i], f_base * (1.0 + d)));
                let pan = i as f32 / 4.0;
                l += s * (1.0 - pan * 0.5);
                r += s * (0.5 + pan * 0.5);
            }
            let drive = 1.0 + z * 1.8;
            let cut = 260.0 * (32.0f32).powf(y) + z * 1200.0;
            (
                (l * 0.28 * drive).tanh(),
                (r * 0.28 * drive).tanh(),
                cut,
                0.22 + z * 0.35,
            )
        }
        Program::SpacePad => {
            let lfo = (advance_phase(&mut v.phases[4], 0.35) * TAU).sin();
            let p0 = advance_phase(&mut v.phases[0], v.hz * (1.0 + lfo * 0.003));
            let p1 = advance_phase(&mut v.phases[1], v.hz * 1.5 * 0.997);
            let p2 = advance_phase(&mut v.phases[2], v.hz * 2.004);
            let s0 = (p0 * TAU).sin() * 0.5 + saw(p0) * 0.25;
            let s1 = (p1 * TAU).sin() * 0.35;
            let s2 = (p2 * TAU).sin() * 0.25 * (0.4 + z * 0.8);
            let l = s0 + s1 * 0.8 + s2 * 0.4;
            let r = s0 + s1 * 0.4 + s2 * 0.8;
            let cut = 300.0 * (22.0f32).powf(y) + z * 800.0;
            (
                l * (0.8 + z * 0.6),
                r * (0.8 + z * 0.6),
                cut,
                0.18 + y * 0.25,
            )
        }
        Program::FmGlassBell => {
            let mod_p = advance_phase(&mut v.phases[1], v.hz * 2.0);
            let mod_p2 = advance_phase(&mut v.phases[2], v.hz * 3.5);
            let index = 0.4 + y * 5.0 + z * 4.5;
            let m = (mod_p * TAU).sin() * index + (mod_p2 * TAU).sin() * (index * 0.45);
            let car_p = advance_phase(&mut v.phases[0], v.hz);
            let s_l = (car_p * TAU + m).sin();
            let s_r = (car_p * TAU + m * 0.92 + 0.18).sin();
            let amp = 0.75 + z * 0.6;
            (s_l * amp, s_r * amp, 1200.0 + y * 7000.0 + z * 2000.0, 0.1)
        }
        Program::KaossArp => {
            const ARP: [f32; 4] = [1.0, 1.259_9, 1.498_3, 2.0];
            let ratio = ARP[(step_16th as usize) % ARP.len()];
            let gate = (1.0 - frac_16th * (1.4 - z * 0.6)).clamp(0.08, 1.0);
            let hz = v.hz
                * ratio
                * if y > 0.75 && (step_16th % 2 == 1) {
                    2.0
                } else {
                    1.0
                };
            let p0 = advance_phase(&mut v.phases[0], hz);
            let p1 = advance_phase(&mut v.phases[1], hz * 1.005);
            let s = (saw(p0) * 0.6 + pulse(p1, 0.25) * 0.4) * gate;
            let pan = if step_16th.is_multiple_of(2) {
                0.85
            } else {
                1.15
            };
            let cut = 220.0 * (38.0f32).powf(y) + gate * 1500.0 * (0.4 + z);
            (
                (s * (1.2 + z)).tanh() * pan,
                (s * (1.2 + z)).tanh() * (2.0 - pan),
                cut,
                0.35 + z * 0.45,
            )
        }
        Program::GlitchGranular => {
            let jitter = 1.0 + noise * z * 0.18;
            let p0 = advance_phase(&mut v.phases[0], v.hz * jitter);
            let p1 = advance_phase(&mut v.phases[1], v.hz * 1.5);
            let crush_period = 1 + ((y * 28.0) as u32);
            v.hold_cnt += 1;
            if v.hold_cnt >= crush_period {
                v.hold_cnt = 0;
                let quant = (16.0 - y * 11.0).max(3.0);
                v.hold_l = (saw(p0) * quant).round() / quant;
                v.hold_r = (pulse(p1, 0.3 + z * 0.4) * quant).round() / quant;
            }
            let stutter = if z > 0.35 && (step_16th % 3 == 1) && frac_16th > 0.5 {
                0.2
            } else {
                1.0
            };
            let cut = 400.0 + (1.0 - y * 0.4) * 6000.0 + z * 1800.0;
            (
                v.hold_l * stutter * (1.0 + z),
                v.hold_r * stutter * (1.0 + z),
                cut,
                0.25 + z * 0.45,
            )
        }
        Program::DubChord => {
            // Minor 7th stab pulsed on beat subdivisions
            let env_pulse = (1.0 - frac_16th * 0.9).clamp(0.15, 1.0);
            let p0 = advance_phase(&mut v.phases[0], v.hz);
            let p1 = advance_phase(&mut v.phases[1], v.hz * 1.189_2);
            let p2 = advance_phase(&mut v.phases[2], v.hz * 1.498_3);
            let p3 = advance_phase(&mut v.phases[3], v.hz * 1.781_8);
            let chord = (saw(p0) + saw(p1) + saw(p2) + saw(p3)) * 0.3;
            let drive = 1.0 + z * 2.2;
            let l = (chord * drive * env_pulse).tanh();
            let r = ((chord + saw(p3) * 0.15) * drive * env_pulse).tanh();
            let cut = 180.0 * (30.0f32).powf(y) + z * 900.0;
            (l, r, cut, 0.35 + z * 0.45)
        }
        Program::SubDrone => {
            let slow = (advance_phase(&mut v.phases[4], 0.5 + z * 2.0) * TAU).sin();
            let p0 = advance_phase(&mut v.phases[0], v.hz * 0.5);
            let p1 = advance_phase(&mut v.phases[1], v.hz * 0.749_1);
            let base = (p0 * TAU).sin() * 0.65 + saw(p1) * 0.25 + noise * (0.06 + z * 0.12);
            let grit = (base * (1.2 + z * 2.8)).tanh();
            let cut = (120.0 + y * 2400.0 + slow * 140.0 + z * 700.0).max(90.0);
            (grit, grit * 0.95, cut, 0.3 + z * 0.5)
        }
    };

    let (lp_l, bp_l) = v.svf_l.process(raw_l, cutoff, res);
    let (lp_r, bp_r) = v.svf_r.process(raw_r, cutoff, res);
    let (out_l, out_r) = match program {
        Program::DubChord | Program::SubDrone => (lp_l * 0.7 + bp_l * 0.4, lp_r * 0.7 + bp_r * 0.4),
        _ => (lp_l, lp_r),
    };

    (out_l * v.env, out_r * v.env)
}

/// Fuse evdev multitouch, raw 20x30 capacitive blobs, and optional browser pointer drags
/// into a single polyphonic touch slice with a live input-source label.
pub fn fuse_touches(
    ev: &crate::evdev::EvdevTouchSnapshot,
    hid: &crate::hid::SenselForceSnapshot,
    extra_pointer: Option<TouchInput>,
) -> (Vec<TouchInput>, &'static str) {
    let mut touches = Vec::with_capacity(MAX_VOICES + 1);
    let mut source = if !ev.fingers.is_empty() {
        for f in &ev.fingers {
            touches.push(TouchInput {
                id: f.tracking_id,
                x: f.x,
                y: f.y,
                force_z: hid.force_z,
            });
        }
        "EVDEV"
    } else if !hid.cap_blobs.is_empty() {
        for b in &hid.cap_blobs {
            touches.push(TouchInput {
                id: b.id,
                x: b.x,
                y: b.y,
                force_z: hid.force_z.max(b.strength * 0.65),
            });
        }
        "CAP20x30"
    } else {
        "IDLE"
    };

    if let Some(p) = extra_pointer {
        touches.push(p);
        if source == "IDLE" {
            source = "PTR";
        }
    }
    (touches, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_quantizer_hits_expected_frequencies() {
        let (hz_c3, n_c3) = Scale::MinorPentatonic.quantize_hz(0.0, 48, 2.0);
        assert_eq!(n_c3, "C3");
        assert!((hz_c3 - 130.8128).abs() < 0.2);

        let (hz_top, n_top) = Scale::MinorPentatonic.quantize_hz(1.0, 48, 2.0);
        assert_eq!(n_top, "C5");
        assert!((hz_top - 523.2511).abs() < 0.5);
    }

    #[test]
    fn all_programs_generate_bounded_audio_and_release_cleanly() {
        for prog in Program::ALL {
            let mut eng = KaossEngine::new();
            eng.set_program(prog);
            eng.update_touches(
                &[TouchInput {
                    id: 1,
                    x: 0.45,
                    y: 0.7,
                    force_z: 0.6,
                }],
                0.6,
            );

            let mut buf = vec![0.0f32; 4096];
            eng.process_block(&mut buf);
            let peak = buf.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(
                buf.iter().all(|s| s.is_finite() && s.abs() <= 1.0),
                "{:?} produced invalid sample",
                prog
            );
            assert!(
                peak > 0.01,
                "{:?} produced near silence (peak={peak})",
                prog
            );

            // Release touch and turn off delay to check voice envelope decays
            eng.delay_mode = DelayMode::Off;
            eng.update_touches(&[], 0.0);
            for _ in 0..80 {
                eng.process_block(&mut buf);
            }
            let tail_peak = buf.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(
                tail_peak < 0.005,
                "{:?} did not decay cleanly (tail_peak={tail_peak})",
                prog
            );
        }
    }

    #[test]
    fn hold_and_looper_sustain_audio_without_active_touches() {
        let mut eng = KaossEngine::new();
        eng.delay_mode = DelayMode::Off;
        eng.hold = true;
        eng.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.3,
                y: 0.6,
                force_z: 0.5,
            }],
            0.5,
        );
        let mut buf = vec![0.0f32; 2048];
        eng.process_block(&mut buf);

        // Lift finger while hold is active: should keep playing
        eng.update_touches(&[], 0.0);
        eng.process_block(&mut buf);
        let hold_rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        assert!(hold_rms > 0.02, "hold failed to sustain: {hold_rms}");

        // Start loop recording for 0.4s (>0.25s threshold), then close into Playing and turn hold off
        eng.toggle_loop();
        assert_eq!(eng.looper_state, LooperState::Recording);
        for _ in 0..20 {
            eng.process_block(&mut buf);
        }
        eng.toggle_loop();
        assert_eq!(eng.looper_state, LooperState::Playing);
        eng.toggle_hold();
        for _ in 0..20 {
            eng.process_block(&mut buf);
        }
        let loop_rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        assert!(loop_rms > 0.01, "looper failed playback: {loop_rms}");

        eng.clear_loop();
        assert_eq!(eng.looper_state, LooperState::Empty);
    }

    #[test]
    fn force_z_boosts_rms_and_brightness() {
        let run_with_z = |z: f32| -> f32 {
            let mut eng = KaossEngine::new();
            eng.set_program(Program::AcidBass);
            eng.delay_mode = DelayMode::Off;
            eng.update_touches(
                &[TouchInput {
                    id: 1,
                    x: 0.25,
                    y: 0.35,
                    force_z: z,
                }],
                z,
            );
            let mut buf = vec![0.0f32; 4096];
            eng.process_block(&mut buf);
            (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
        };
        let low = run_with_z(0.05);
        let high = run_with_z(0.95);
        assert!(high > low * 1.15, "expected Z={high} > {low}");
    }

    #[test]
    fn fuse_touches_falls_back_to_cap_blobs_when_evdev_empty() {
        let mut ev = crate::evdev::EvdevTouchSnapshot::default();
        let mut hid = crate::hid::SenselForceSnapshot {
            force_z: 0.25,
            ..Default::default()
        };
        hid.cap_blobs.push(crate::protocol::CapBlob {
            id: 1000,
            x: 0.4,
            y: 0.8,
            peak: 400,
            strength: 0.7,
        });

        let (t1, src1) = fuse_touches(&ev, &hid, None);
        assert_eq!(src1, "CAP20x30");
        assert_eq!(t1.len(), 1);
        assert_eq!(t1[0].id, 1000);

        ev.fingers.push(crate::evdev::TouchFinger {
            slot: 0,
            tracking_id: 7,
            x: 0.2,
            y: 0.3,
        });
        let (t2, src2) = fuse_touches(&ev, &hid, None);
        assert_eq!(src2, "EVDEV");
        assert_eq!(t2[0].id, 7);
    }
}
