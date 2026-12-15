//! Real-time Korg Kaoss Pad Live Audio FX & EQ Engine + 20-band log spectrum analyzer.
//! Processes incoming stereo 48 kHz audio (e.g. Spotify routed via PipeWire) with smooth,
//! click-free touch engagement, 8 specialized FX/EQ programs, Hold latch, and clean bypass.

use std::f32::consts::{PI, TAU};

use crate::dsp::{SAMPLE_RATE, TouchInput};

pub const SPECTRUM_BANDS: usize = 20;
const MAX_DELAY_FRAMES: usize = (SAMPLE_RATE as usize) * 2;
const MAX_FLANGE_FRAMES: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxProgram {
    DjFilter = 1,
    IsolatorEq = 2,
    ParametricEq = 3,
    VowelFormant = 4,
    DubDelay = 5,
    BeatRepeat = 6,
    BitcrushLofi = 7,
    JetFlanger = 8,
}

impl FxProgram {
    pub const ALL: [Self; 8] = [
        Self::DjFilter,
        Self::IsolatorEq,
        Self::ParametricEq,
        Self::VowelFormant,
        Self::DubDelay,
        Self::BeatRepeat,
        Self::BitcrushLofi,
        Self::JetFlanger,
    ];

    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::DjFilter),
            2 => Some(Self::IsolatorEq),
            3 => Some(Self::ParametricEq),
            4 => Some(Self::VowelFormant),
            5 => Some(Self::DubDelay),
            6 => Some(Self::BeatRepeat),
            7 => Some(Self::BitcrushLofi),
            8 => Some(Self::JetFlanger),
            _ => None,
        }
    }

    pub fn number(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DjFilter => "DJ LP/HP Filter",
            Self::IsolatorEq => "3-Band Isolator",
            Self::ParametricEq => "Parametric EQ",
            Self::VowelFormant => "Vocal Formant",
            Self::DubDelay => "Dub Echo Send",
            Self::BeatRepeat => "Beat Roll/Loop",
            Self::BitcrushLofi => "Bitcrush Lo-Fi",
            Self::JetFlanger => "Jet Flanger",
        }
    }

    pub fn role_hint(self) -> &'static str {
        match self {
            Self::DjFilter => "X:LP <-> HP Cutoff   Y:Resonance Q   Z:Warm Drive",
            Self::IsolatorEq => "X:Low <-> Mid <-> High   Y:-24dB Kill .. +12dB Boost   Z:Punch",
            Self::ParametricEq => {
                "X:55Hz..12kHz Sweep   Y:-20dB Cut .. +18dB Boost   Z:Sharpness Q"
            }
            Self::VowelFormant => "X:A-E-I-O-U Morph   Y:Formant Peak   Z:Drive & Bite",
            Self::DubDelay => "X:Beat Division   Y:Feedback + Damp   Z:Echo Send",
            Self::BeatRepeat => "X:Roll Length (1/32..1/2)   Y:LPF Sweep   Z:Crunch",
            Self::BitcrushLofi => "X:Sample Rate Crush   Y:Bit Depth   Z:Vinyl Grit",
            Self::JetFlanger => "X:Flange Sweep   Y:Resonance   Z:Jet Depth",
        }
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::identity()
    }
}

impl Biquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn normalize(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        let inv = 1.0 / a0.max(1e-7);
        self.b0 = b0 * inv;
        self.b1 = b1 * inv;
        self.b2 = b2 * inv;
        self.a1 = a1 * inv;
        self.a2 = a2 * inv;
    }

    fn set_lowpass(&mut self, freq: f32, q: f32) {
        let f = freq.clamp(25.0, SAMPLE_RATE * 0.45);
        let q = q.clamp(0.4, 12.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        self.normalize(
            (1.0 - c) * 0.5,
            1.0 - c,
            (1.0 - c) * 0.5,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        );
    }

    fn set_highpass(&mut self, freq: f32, q: f32) {
        let f = freq.clamp(20.0, SAMPLE_RATE * 0.45);
        let q = q.clamp(0.4, 12.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        self.normalize(
            (1.0 + c) * 0.5,
            -(1.0 + c),
            (1.0 + c) * 0.5,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        );
    }

    fn set_bandpass(&mut self, freq: f32, q: f32) {
        let f = freq.clamp(30.0, SAMPLE_RATE * 0.45);
        let q = q.clamp(0.5, 16.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        self.normalize(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * c, 1.0 - alpha);
    }

    fn set_peaking(&mut self, freq: f32, q: f32, gain_db: f32) {
        let f = freq.clamp(30.0, SAMPLE_RATE * 0.45);
        let q = q.clamp(0.4, 10.0);
        let a = 10.0f32.powf(gain_db.clamp(-30.0, 24.0) / 40.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        self.normalize(
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        );
    }

    fn set_lowshelf(&mut self, freq: f32, gain_db: f32) {
        let f = freq.clamp(30.0, SAMPLE_RATE * 0.4);
        let a = 10.0f32.powf(gain_db.clamp(-30.0, 24.0) / 40.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / 2.0 * 2.0f32.sqrt();
        let sq = 2.0 * a.sqrt() * alpha;
        self.normalize(
            a * ((a + 1.0) - (a - 1.0) * c + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - sq),
            (a + 1.0) + (a - 1.0) * c + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - sq,
        );
    }

    fn set_highshelf(&mut self, freq: f32, gain_db: f32) {
        let f = freq.clamp(100.0, SAMPLE_RATE * 0.45);
        let a = 10.0f32.powf(gain_db.clamp(-30.0, 24.0) / 40.0);
        let w0 = TAU * f / SAMPLE_RATE;
        let (s, c) = w0.sin_cos();
        let alpha = s / 2.0 * 2.0f32.sqrt();
        let sq = 2.0 * a.sqrt() * alpha;
        self.normalize(
            a * ((a + 1.0) + (a - 1.0) * c + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - sq),
            (a + 1.0) - (a - 1.0) * c + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - sq,
        );
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = (self.b1 * x - self.a1 * y + self.z2).clamp(-8.0, 8.0);
        self.z2 = (self.b2 * x - self.a2 * y).clamp(-8.0, 8.0);
        if y.is_finite() { y } else { 0.0 }
    }
}

/// Real-time 20-band logarithmically spaced bandpass spectrum analyzer (45 Hz .. 14 kHz).
pub struct SpectrumAnalyzer {
    filters: [Biquad; SPECTRUM_BANDS],
    envelopes: [f32; SPECTRUM_BANDS],
    pub bands: [f32; SPECTRUM_BANDS],
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut filters = [Biquad::default(); SPECTRUM_BANDS];
        for (i, bq) in filters.iter_mut().enumerate() {
            let t = i as f32 / (SPECTRUM_BANDS - 1) as f32;
            let freq = 45.0 * (14_000.0f32 / 45.0).powf(t);
            bq.set_bandpass(freq, 4.2);
        }
        Self {
            filters,
            envelopes: [0.0; SPECTRUM_BANDS],
            bands: [0.0; SPECTRUM_BANDS],
        }
    }

    pub fn push_block(&mut self, interleaved: &[f32]) {
        let mut peaks = [0.0f32; SPECTRUM_BANDS];
        let (pairs, _) = interleaved.as_chunks::<2>();
        for pair in pairs {
            let mono = (pair[0] + pair[1]) * 0.5;
            for (idx, bq) in self.filters.iter_mut().enumerate() {
                let v = bq.process(mono).abs();
                if v > peaks[idx] {
                    peaks[idx] = v;
                }
            }
        }

        for i in 0..SPECTRUM_BANDS {
            let p = peaks[i];
            if p > self.envelopes[i] {
                self.envelopes[i] = self.envelopes[i] * 0.35 + p * 0.65;
            } else {
                self.envelopes[i] *= 0.86;
            }
            // Log-like perceptual compression so music fills the display naturally
            let norm = (1.0 + self.envelopes[i] * 14.0).ln() / 15.0f32.ln();
            self.bands[i] = norm.clamp(0.0, 1.0);
        }
    }
}

pub struct KaossFxEngine {
    pub program: FxProgram,
    pub bpm: f32,
    pub hold: bool,
    pub bypass: bool,
    pub active: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub in_peak_l: f32,
    pub in_peak_r: f32,
    pub out_peak_l: f32,
    pub out_peak_r: f32,
    pub spectrum: SpectrumAnalyzer,

    sx: f32,
    sy: f32,
    sz: f32,
    wet_env: f32,

    // Multi-purpose stereo biquad stages
    bq_a_l: Biquad,
    bq_a_r: Biquad,
    bq_b_l: Biquad,
    bq_b_r: Biquad,
    bq_c_l: Biquad,
    bq_c_r: Biquad,

    // Ping-pong delay buffer (also re-used as beat-repeat ring!)
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    delay_pos: usize,
    delay_lp_l: f32,
    delay_lp_r: f32,
    repeat_locked: bool,
    repeat_len: usize,
    repeat_pos: usize,

    // Bitcrush state
    crush_hold_l: f32,
    crush_hold_r: f32,
    crush_cnt: u32,

    // Flanger buffer + phase
    flange_l: [f32; MAX_FLANGE_FRAMES],
    flange_r: [f32; MAX_FLANGE_FRAMES],
    flange_pos: usize,
    flange_phase: f32,
}

impl Default for KaossFxEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl KaossFxEngine {
    pub fn new() -> Self {
        Self {
            program: FxProgram::DjFilter,
            bpm: 124.0,
            hold: false,
            bypass: false,
            active: false,
            x: 0.5,
            y: 0.5,
            z: 0.0,
            in_peak_l: 0.0,
            in_peak_r: 0.0,
            out_peak_l: 0.0,
            out_peak_r: 0.0,
            spectrum: SpectrumAnalyzer::new(),
            sx: 0.5,
            sy: 0.5,
            sz: 0.0,
            wet_env: 0.0,
            bq_a_l: Biquad::identity(),
            bq_a_r: Biquad::identity(),
            bq_b_l: Biquad::identity(),
            bq_b_r: Biquad::identity(),
            bq_c_l: Biquad::identity(),
            bq_c_r: Biquad::identity(),
            delay_l: vec![0.0; MAX_DELAY_FRAMES],
            delay_r: vec![0.0; MAX_DELAY_FRAMES],
            delay_pos: 0,
            delay_lp_l: 0.0,
            delay_lp_r: 0.0,
            repeat_locked: false,
            repeat_len: 12_000,
            repeat_pos: 0,
            crush_hold_l: 0.0,
            crush_hold_r: 0.0,
            crush_cnt: 0,
            flange_l: [0.0; MAX_FLANGE_FRAMES],
            flange_r: [0.0; MAX_FLANGE_FRAMES],
            flange_pos: 0,
            flange_phase: 0.0,
        }
    }

    pub fn set_program(&mut self, p: FxProgram) {
        self.program = p;
        self.repeat_locked = false;
    }

    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = bpm.clamp(60.0, 200.0);
    }

    pub fn toggle_hold(&mut self) {
        self.hold = !self.hold;
    }

    pub fn toggle_bypass(&mut self) {
        self.bypass = !self.bypass;
    }

    pub fn update_touches(&mut self, touches: &[TouchInput], global_force_z: f32) {
        if self.hold {
            // While HOLD is active, keep FX/EQ coordinates locked so the user can move the
            // pointer freely across apps without altering the sculpted sound.
            self.active = !touches.is_empty();
            return;
        }
        if let Some(t) = touches.first() {
            self.active = true;
            self.x = t.x.clamp(0.0, 1.0);
            self.y = t.y.clamp(0.0, 1.0);
            self.z = t.force_z.max(global_force_z).clamp(0.0, 1.0);
        } else {
            self.active = false;
            self.z = 0.0;
            self.repeat_locked = false;
        }
    }

    pub fn is_engaged(&self) -> bool {
        !self.bypass && (self.active || self.hold)
    }

    pub fn param_readout(&self) -> String {
        if self.bypass {
            return "BYPASS (CLEAN DRY)".to_owned();
        }
        if !self.is_engaged() {
            return "DRY PASS-THROUGH (touch pad to sculpt audio)".to_owned();
        }
        let x = self.sx;
        let y = self.sy;
        let z = self.sz;
        match self.program {
            FxProgram::DjFilter => {
                if x < 0.46 {
                    let norm = (x / 0.46).clamp(0.0, 1.0);
                    let freq = 120.0 * (150.0f32).powf(norm);
                    format!(
                        "LPF {:5.0}Hz  Q:{:.2}  Drv:{:.0}%",
                        freq,
                        0.7 + y * 3.8,
                        z * 100.0
                    )
                } else if x > 0.54 {
                    let norm = ((x - 0.54) / 0.46).clamp(0.0, 1.0);
                    let freq = 35.0 * (160.0f32).powf(norm);
                    format!(
                        "HPF {:5.0}Hz  Q:{:.2}  Drv:{:.0}%",
                        freq,
                        0.7 + y * 3.8,
                        z * 100.0
                    )
                } else {
                    format!("FLAT CENTER  Q:{:.2}  Drv:{:.0}%", 0.7 + y * 3.8, z * 100.0)
                }
            }
            FxProgram::IsolatorEq => {
                let db = if y < 0.5 {
                    (y * 2.0 - 1.0) * 24.0
                } else {
                    (y - 0.5) * 2.0 * 12.0
                };
                let band = if x < 0.33 {
                    "LOW <250Hz"
                } else if x < 0.67 {
                    "MID 850Hz"
                } else {
                    "HIGH >2.8k"
                };
                format!("{band} {:+5.1}dB  Punch:{:.0}%", db, z * 100.0)
            }
            FxProgram::ParametricEq => {
                let freq = 55.0 * (220.0f32).powf(x);
                let db = if y < 0.5 {
                    (y * 2.0 - 1.0) * 20.0
                } else {
                    (y - 0.5) * 2.0 * 18.0
                };
                let q = 0.8 + z * 5.7;
                format!("PEAK {:5.0}Hz {:+5.1}dB  Q:{q:.1}", freq, db)
            }
            FxProgram::VowelFormant => {
                let vowels = ["A", "E", "I", "O", "U"];
                let idx = ((x * 4.99) as usize).min(4);
                format!(
                    "VOWEL [{}]  Q:{:.1}  Bite:{:.0}%",
                    vowels[idx],
                    3.0 + y * 8.0,
                    z * 100.0
                )
            }
            FxProgram::DubDelay => {
                const DIVS: [&str; 5] = ["1/16", "1/8", "3/16", "1/4", "1/2"];
                let idx = ((x * 4.99) as usize).min(4);
                format!(
                    "SYNC {}  FB:{:.0}%  Send:{:.0}%",
                    DIVS[idx],
                    (0.18 + y * 0.72) * 100.0,
                    (0.3 + z * 0.7) * 100.0
                )
            }
            FxProgram::BeatRepeat => {
                const ROLLS: [&str; 5] = ["1/32", "1/16", "1/8", "1/4", "1/2"];
                let idx = ((x * 4.99) as usize).min(4);
                let lp = 240.0 * (45.0f32).powf(y);
                format!(
                    "ROLL {}  LPF:{lp:.0}Hz  Crunch:{:.0}%",
                    ROLLS[idx],
                    z * 100.0
                )
            }
            FxProgram::BitcrushLofi => {
                let hold_n = 1 + (x * 36.0) as u32;
                let rate_hz = SAMPLE_RATE / hold_n as f32;
                let bits = 16.0 - y * 13.0;
                format!(
                    "RATE {:5.0}Hz  {bits:.1}-bit  Grit:{:.0}%",
                    rate_hz,
                    z * 100.0
                )
            }
            FxProgram::JetFlanger => {
                let ms = 0.35 + x * 7.5;
                let fb = (0.15 + y * 0.73) * 100.0;
                format!("FLANGE {ms:.1}ms  FB:{fb:.0}%  Jet:{:.0}%", z * 100.0)
            }
        }
    }

    pub fn process_block(&mut self, buf: &mut [f32]) {
        let target_wet = if self.is_engaged() { 1.0 } else { 0.0 };
        let frames = (buf.len() / 2).max(1) as f32;
        let alpha = 1.0 - (-frames / (0.012 * SAMPLE_RATE)).exp();
        self.sx += (self.x - self.sx) * alpha;
        self.sy += (self.y - self.sy) * alpha;
        self.sz += (self.z - self.sz) * alpha;

        let engaged_now = self.is_engaged();
        let x = self.sx;
        let y = self.sy;
        let z = self.sz;

        // Reconfigure block filter coefficients cleanly
        match self.program {
            FxProgram::DjFilter => {
                let q = 0.7 + y * 3.8;
                if x < 0.46 {
                    let norm = (x / 0.46).clamp(0.0, 1.0);
                    let freq = 120.0 * (150.0f32).powf(norm);
                    self.bq_a_l.set_lowpass(freq, q);
                    self.bq_a_r.set_lowpass(freq, q);
                    self.bq_b_l.set_lowpass(freq * 1.08, 0.707);
                    self.bq_b_r.set_lowpass(freq * 1.08, 0.707);
                } else if x > 0.54 {
                    let norm = ((x - 0.54) / 0.46).clamp(0.0, 1.0);
                    let freq = 35.0 * (160.0f32).powf(norm);
                    self.bq_a_l.set_highpass(freq, q);
                    self.bq_a_r.set_highpass(freq, q);
                    self.bq_b_l.set_highpass(freq * 0.92, 0.707);
                    self.bq_b_r.set_highpass(freq * 0.92, 0.707);
                } else {
                    self.bq_a_l = Biquad::identity();
                    self.bq_a_r = Biquad::identity();
                    self.bq_b_l = Biquad::identity();
                    self.bq_b_r = Biquad::identity();
                }
            }
            FxProgram::IsolatorEq => {
                let db = if y < 0.5 {
                    (y * 2.0 - 1.0) * 24.0
                } else {
                    (y - 0.5) * 2.0 * 12.0
                };
                let w_low = (1.0 - x * 2.0).clamp(0.0, 1.0);
                let w_mid = (1.0 - (x - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                let w_high = ((x - 0.5) * 2.0).clamp(0.0, 1.0);
                self.bq_a_l.set_lowshelf(250.0, db * w_low);
                self.bq_a_r.set_lowshelf(250.0, db * w_low);
                self.bq_b_l.set_peaking(850.0, 0.85, db * w_mid);
                self.bq_b_r.set_peaking(850.0, 0.85, db * w_mid);
                self.bq_c_l.set_highshelf(2800.0, db * w_high);
                self.bq_c_r.set_highshelf(2800.0, db * w_high);
            }
            FxProgram::ParametricEq => {
                let freq = 55.0 * (220.0f32).powf(x);
                let db = if y < 0.5 {
                    (y * 2.0 - 1.0) * 20.0
                } else {
                    (y - 0.5) * 2.0 * 18.0
                };
                let q = 0.8 + z * 5.7;
                self.bq_a_l.set_peaking(freq, q, db);
                self.bq_a_r.set_peaking(freq, q, db);
            }
            FxProgram::VowelFormant => {
                // F1, F2 frequencies for A -> E -> I -> O -> U
                const VOWEL_F1: [f32; 5] = [730.0, 530.0, 270.0, 570.0, 300.0];
                const VOWEL_F2: [f32; 5] = [1090.0, 1840.0, 2290.0, 840.0, 870.0];
                let pos = x * 4.0;
                let idx = (pos.floor() as usize).min(3);
                let frac = pos - idx as f32;
                let f1 = VOWEL_F1[idx] + (VOWEL_F1[idx + 1] - VOWEL_F1[idx]) * frac;
                let f2 = VOWEL_F2[idx] + (VOWEL_F2[idx + 1] - VOWEL_F2[idx]) * frac;
                let q = 3.0 + y * 8.0;
                self.bq_a_l.set_bandpass(f1, q);
                self.bq_a_r.set_bandpass(f1, q);
                self.bq_b_l.set_bandpass(f2, q);
                self.bq_b_r.set_bandpass(f2, q);
            }
            FxProgram::BeatRepeat => {
                let lp = 240.0 * (45.0f32).powf(y);
                self.bq_a_l.set_lowpass(lp, 1.4 + z * 2.5);
                self.bq_a_r.set_lowpass(lp, 1.4 + z * 2.5);
            }
            _ => {}
        }

        let beat_sec = 60.0 / self.bpm;
        const DELAY_MULT: [f32; 5] = [0.25, 0.5, 0.75, 1.0, 2.0];
        let div_idx = ((x * 4.99) as usize).min(4);
        let del_l_samps = ((beat_sec * DELAY_MULT[div_idx] * 0.75 * SAMPLE_RATE) as usize)
            .clamp(128, MAX_DELAY_FRAMES - 1);
        let del_r_samps = ((beat_sec * DELAY_MULT[div_idx] * SAMPLE_RATE) as usize)
            .clamp(128, MAX_DELAY_FRAMES - 1);
        let delay_fb = (0.18 + y * 0.72).clamp(0.0, 0.90);
        let delay_send = if engaged_now { 0.35 + z * 0.65 } else { 0.0 };
        let damp_hz = 6200.0 - y * 3600.0;
        let damp_coeff = (TAU * damp_hz / SAMPLE_RATE).clamp(0.05, 0.95);

        if self.program == FxProgram::BeatRepeat {
            const ROLL_BEATS: [f32; 5] = [0.125, 0.25, 0.5, 1.0, 2.0];
            let target_len = ((beat_sec * ROLL_BEATS[div_idx] * SAMPLE_RATE) as usize)
                .clamp(512, MAX_DELAY_FRAMES - 1);
            if engaged_now && !self.repeat_locked {
                self.repeat_locked = true;
                self.repeat_len = target_len;
                self.repeat_pos = 0;
            }
        }

        let mut in_pk_l = 0.0f32;
        let mut in_pk_r = 0.0f32;
        let mut out_pk_l = 0.0f32;
        let mut out_pk_r = 0.0f32;

        let (pairs, _) = buf.as_chunks_mut::<2>();
        for pair in pairs {
            let dry_l = pair[0];
            let dry_r = pair[1];
            in_pk_l = in_pk_l.max(dry_l.abs());
            in_pk_r = in_pk_r.max(dry_r.abs());

            self.wet_env += (target_wet - self.wet_env) * 0.005;

            let (fx_l, fx_r) = if self.wet_env < 1e-4 && self.program != FxProgram::DubDelay {
                // Keep beat repeat ring fresh while waiting for touch
                if self.program == FxProgram::BeatRepeat {
                    self.delay_l[self.delay_pos] = dry_l;
                    self.delay_r[self.delay_pos] = dry_r;
                    self.delay_pos = (self.delay_pos + 1) % MAX_DELAY_FRAMES;
                }
                (dry_l, dry_r)
            } else {
                match self.program {
                    FxProgram::DjFilter => {
                        let drv = 1.0 + z * 1.8;
                        let fl = (self.bq_b_l.process(self.bq_a_l.process(dry_l)) * drv).tanh();
                        let fr = (self.bq_b_r.process(self.bq_a_r.process(dry_r)) * drv).tanh();
                        (
                            dry_l + (fl - dry_l) * self.wet_env,
                            dry_r + (fr - dry_r) * self.wet_env,
                        )
                    }
                    FxProgram::IsolatorEq => {
                        let drv = 1.0 + z * 1.2;
                        let eq_l = self
                            .bq_c_l
                            .process(self.bq_b_l.process(self.bq_a_l.process(dry_l)));
                        let eq_r = self
                            .bq_c_r
                            .process(self.bq_b_r.process(self.bq_a_r.process(dry_r)));
                        let sat_l = if z > 0.05 { (eq_l * drv).tanh() } else { eq_l };
                        let sat_r = if z > 0.05 { (eq_r * drv).tanh() } else { eq_r };
                        (
                            dry_l + (sat_l - dry_l) * self.wet_env,
                            dry_r + (sat_r - dry_r) * self.wet_env,
                        )
                    }
                    FxProgram::ParametricEq => {
                        let eq_l = self.bq_a_l.process(dry_l);
                        let eq_r = self.bq_a_r.process(dry_r);
                        (
                            dry_l + (eq_l - dry_l) * self.wet_env,
                            dry_r + (eq_r - dry_r) * self.wet_env,
                        )
                    }
                    FxProgram::VowelFormant => {
                        let v_l = (self.bq_a_l.process(dry_l) + self.bq_b_l.process(dry_l))
                            * (1.6 + z * 1.4);
                        let v_r = (self.bq_a_r.process(dry_r) + self.bq_b_r.process(dry_r))
                            * (1.6 + z * 1.4);
                        let wl = (v_l.tanh() * 0.75) + dry_l * 0.25;
                        let wr = (v_r.tanh() * 0.75) + dry_r * 0.25;
                        (
                            dry_l + (wl - dry_l) * self.wet_env,
                            dry_r + (wr - dry_r) * self.wet_env,
                        )
                    }
                    FxProgram::DubDelay => {
                        let read_l =
                            (self.delay_pos + MAX_DELAY_FRAMES - del_l_samps) % MAX_DELAY_FRAMES;
                        let read_r =
                            (self.delay_pos + MAX_DELAY_FRAMES - del_r_samps) % MAX_DELAY_FRAMES;
                        let tap_l = self.delay_l[read_l];
                        let tap_r = self.delay_r[read_r];
                        self.delay_lp_l += damp_coeff * (tap_l - self.delay_lp_l);
                        self.delay_lp_r += damp_coeff * (tap_r - self.delay_lp_r);
                        let sat_in_l = (dry_l * delay_send * (1.0 + z)).tanh();
                        let sat_in_r = (dry_r * delay_send * (1.0 + z)).tanh();
                        self.delay_l[self.delay_pos] =
                            (sat_in_l + self.delay_lp_r * delay_fb).clamp(-1.4, 1.4);
                        self.delay_r[self.delay_pos] =
                            (sat_in_r + self.delay_lp_l * delay_fb).clamp(-1.4, 1.4);
                        self.delay_pos = (self.delay_pos + 1) % MAX_DELAY_FRAMES;
                        let wet_lvl = if self.bypass { 0.0 } else { 0.65 };
                        (dry_l + tap_l * wet_lvl, dry_r + tap_r * wet_lvl)
                    }
                    FxProgram::BeatRepeat => {
                        if !self.repeat_locked {
                            self.delay_l[self.delay_pos] = dry_l;
                            self.delay_r[self.delay_pos] = dry_r;
                            self.delay_pos = (self.delay_pos + 1) % MAX_DELAY_FRAMES;
                            (dry_l, dry_r)
                        } else {
                            let start = (self.delay_pos + MAX_DELAY_FRAMES - self.repeat_len)
                                % MAX_DELAY_FRAMES;
                            let idx = (start + self.repeat_pos) % MAX_DELAY_FRAMES;
                            self.repeat_pos = (self.repeat_pos + 1) % self.repeat_len;
                            let mut rl = self.bq_a_l.process(self.delay_l[idx]);
                            let mut rr = self.bq_a_r.process(self.delay_r[idx]);
                            if z > 0.25 {
                                let levels = 24.0 - z * 18.0;
                                rl = (rl * levels).round() / levels;
                                rr = (rr * levels).round() / levels;
                            }
                            (
                                dry_l + (rl - dry_l) * self.wet_env,
                                dry_r + (rr - dry_r) * self.wet_env,
                            )
                        }
                    }
                    FxProgram::BitcrushLofi => {
                        let hold_period = 1 + (x * 36.0) as u32;
                        self.crush_cnt += 1;
                        if self.crush_cnt >= hold_period {
                            self.crush_cnt = 0;
                            let steps = (32.0 - y * 28.0).max(2.5);
                            self.crush_hold_l = (dry_l * steps).round() / steps;
                            self.crush_hold_r = (dry_r * steps).round() / steps;
                        }
                        let drv = 1.0 + z * 2.2;
                        let wl = (self.crush_hold_l * drv).tanh();
                        let wr = (self.crush_hold_r * drv).tanh();
                        (
                            dry_l + (wl - dry_l) * self.wet_env,
                            dry_r + (wr - dry_r) * self.wet_env,
                        )
                    }
                    FxProgram::JetFlanger => {
                        self.flange_phase =
                            (self.flange_phase + (0.25 + z * 2.5) / SAMPLE_RATE).fract();
                        let lfo_l = ((self.flange_phase * TAU).sin() * 0.5 + 0.5) * (0.2 + z * 0.8);
                        let lfo_r = (((self.flange_phase + 0.25) * TAU).sin() * 0.5 + 0.5)
                            * (0.2 + z * 0.8);
                        let base_samps = (0.35 + x * 7.5) * (SAMPLE_RATE / 1000.0);
                        let d_l = ((base_samps * (0.35 + lfo_l * 0.65)) as usize)
                            .clamp(4, MAX_FLANGE_FRAMES - 2);
                        let d_r = ((base_samps * (0.35 + lfo_r * 0.65)) as usize)
                            .clamp(4, MAX_FLANGE_FRAMES - 2);
                        let tap_l = self.flange_l
                            [(self.flange_pos + MAX_FLANGE_FRAMES - d_l) % MAX_FLANGE_FRAMES];
                        let tap_r = self.flange_r
                            [(self.flange_pos + MAX_FLANGE_FRAMES - d_r) % MAX_FLANGE_FRAMES];
                        let fb = 0.15 + y * 0.72;
                        self.flange_l[self.flange_pos] = (dry_l + tap_l * fb).clamp(-1.4, 1.4);
                        self.flange_r[self.flange_pos] = (dry_r + tap_r * fb).clamp(-1.4, 1.4);
                        self.flange_pos = (self.flange_pos + 1) % MAX_FLANGE_FRAMES;
                        let wl = (dry_l * 0.65 + tap_l * 0.75).tanh();
                        let wr = (dry_r * 0.65 + tap_r * 0.75).tanh();
                        (
                            dry_l + (wl - dry_l) * self.wet_env,
                            dry_r + (wr - dry_r) * self.wet_env,
                        )
                    }
                }
            };

            let out_l =
                if !engaged_now && self.wet_env < 1e-4 && self.program != FxProgram::DubDelay {
                    dry_l
                } else {
                    fx_l.clamp(-0.99, 0.99)
                };
            let out_r =
                if !engaged_now && self.wet_env < 1e-4 && self.program != FxProgram::DubDelay {
                    dry_r
                } else {
                    fx_r.clamp(-0.99, 0.99)
                };
            pair[0] = out_l;
            pair[1] = out_r;
            out_pk_l = out_pk_l.max(out_l.abs());
            out_pk_r = out_pk_r.max(out_r.abs());
        }

        self.in_peak_l = (self.in_peak_l * 0.80).max(in_pk_l);
        self.in_peak_r = (self.in_peak_r * 0.80).max(in_pk_r);
        self.out_peak_l = (self.out_peak_l * 0.80).max(out_pk_l);
        self.out_peak_r = (self.out_peak_r * 0.80).max(out_pk_r);
        self.spectrum.push_block(buf);
    }
}

pub fn rms(buf: &[f32]) -> f32 {
    if buf.is_empty() {
        return 0.0;
    }
    (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
}

pub fn test_sine(hz: f32, amp: f32, frames: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = (2.0 * PI * hz * (i as f32) / SAMPLE_RATE).sin() * amp;
        out.push(s);
        out.push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_fx_passes_audio_bit_clean() {
        let mut fx = KaossFxEngine::new();
        let src = test_sine(440.0, 0.4, 512);
        let mut buf = src.clone();
        fx.process_block(&mut buf);
        for (a, b) in src.iter().zip(&buf) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn all_fx_programs_produce_finite_bounded_output() {
        for p in FxProgram::ALL {
            let mut fx = KaossFxEngine::new();
            fx.set_program(p);
            fx.update_touches(
                &[TouchInput {
                    id: 1,
                    x: 0.35,
                    y: 0.72,
                    force_z: 0.6,
                }],
                0.6,
            );
            let mut buf = test_sine(220.0, 0.4, 2048);
            fx.process_block(&mut buf);
            assert!(
                buf.iter().all(|s| s.is_finite() && s.abs() <= 1.0),
                "{:?} exceeded bounds",
                p
            );
        }
    }

    #[test]
    fn dj_filter_sweeps_lowpass_and_highpass_accurately() {
        let mut fx = KaossFxEngine::new();
        fx.set_program(FxProgram::DjFilter);

        // Lowpass side (x = 0.08): should pass 120 Hz, strongly cut 6 kHz
        fx.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.08,
                y: 0.2,
                force_z: 0.0,
            }],
            0.0,
        );
        let mut low = test_sine(120.0, 0.4, 4096);
        fx.process_block(&mut low);
        let mut high = test_sine(6000.0, 0.4, 4096);
        fx.process_block(&mut high);
        assert!(
            rms(&low[4096..]) > rms(&high[4096..]) * 6.0,
            "LPF failed: low={} high={}",
            rms(&low[4096..]),
            rms(&high[4096..])
        );

        // Highpass side (x = 0.92): should cut 120 Hz, pass 6 kHz
        fx.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.92,
                y: 0.2,
                force_z: 0.0,
            }],
            0.0,
        );
        let mut low2 = test_sine(120.0, 0.4, 4096);
        fx.process_block(&mut low2);
        let mut high2 = test_sine(6000.0, 0.4, 4096);
        fx.process_block(&mut high2);
        assert!(
            rms(&high2[4096..]) > rms(&low2[4096..]) * 6.0,
            "HPF failed: high={} low={}",
            rms(&high2[4096..]),
            rms(&low2[4096..])
        );
    }

    #[test]
    fn isolator_eq_cuts_and_boosts_bass() {
        let mut fx = KaossFxEngine::new();
        fx.set_program(FxProgram::IsolatorEq);
        let dry_rms = rms(&test_sine(100.0, 0.35, 4096)[4096..]);

        // Low kill: x = 0.0, y = 0.0
        fx.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.0,
                y: 0.0,
                force_z: 0.0,
            }],
            0.0,
        );
        let mut killed = test_sine(100.0, 0.35, 4096);
        fx.process_block(&mut killed);
        let kill_rms = rms(&killed[4096..]);
        assert!(
            kill_rms < dry_rms * 0.25,
            "expected heavy bass kill: {kill_rms} vs {dry_rms}"
        );

        // Low boost: x = 0.0, y = 1.0
        let mut fx2 = KaossFxEngine::new();
        fx2.set_program(FxProgram::IsolatorEq);
        fx2.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.0,
                y: 1.0,
                force_z: 0.0,
            }],
            0.0,
        );
        let mut boosted = test_sine(100.0, 0.2, 4096);
        fx2.process_block(&mut boosted);
        let base_rms = rms(&test_sine(100.0, 0.2, 4096)[4096..]);
        let boost_rms = rms(&boosted[4096..]);
        assert!(
            boost_rms > base_rms * 2.0,
            "expected bass boost: {boost_rms} vs {base_rms}"
        );
    }

    #[test]
    fn spectrum_analyzer_tracks_low_vs_high_frequencies() {
        let mut low_spec = SpectrumAnalyzer::new();
        let low = test_sine(80.0, 0.5, 2048);
        low_spec.push_block(&low);
        let low_avg: f32 = low_spec.bands[0..5].iter().sum::<f32>() / 5.0;
        let high_avg: f32 = low_spec.bands[15..20].iter().sum::<f32>() / 5.0;
        assert!(low_avg > high_avg * 2.5, "low={low_avg} high={high_avg}");

        let mut hi_spec = SpectrumAnalyzer::new();
        let hi = test_sine(6000.0, 0.5, 2048);
        hi_spec.push_block(&hi);
        let low_avg2: f32 = hi_spec.bands[0..5].iter().sum::<f32>() / 5.0;
        let high_avg2: f32 = hi_spec.bands[15..20].iter().sum::<f32>() / 5.0;
        assert!(
            high_avg2 > low_avg2 * 2.5,
            "high={high_avg2} low={low_avg2}"
        );
    }

    #[test]
    fn hold_locks_fx_coordinates_against_subsequent_pointer_movement() {
        let mut fx = KaossFxEngine::new();
        fx.update_touches(
            &[TouchInput {
                id: 1,
                x: 0.18,
                y: 0.77,
                force_z: 0.52,
            }],
            0.52,
        );
        fx.toggle_hold();
        fx.update_touches(
            &[TouchInput {
                id: 2,
                x: 0.91,
                y: 0.05,
                force_z: 0.0,
            }],
            0.0,
        );
        assert!((fx.x - 0.18).abs() < 1e-6);
        assert!((fx.y - 0.77).abs() < 1e-6);
        assert!((fx.z - 0.52).abs() < 1e-6);
    }
}
