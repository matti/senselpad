# senselpad

Pure 100% Rust terminal Korg Kaoss Pad **Live Audio FX + EQ Processor** and polyphonic synthesizer for Sensel/Cirque haptic touchpads on Linux (`2C2F:*`, built for ThinkPad X1 Carbon Gen 14 `SNSL0035:00 2C2F:0035` / `AN1`).

Zero web UI. Zero bloat (`libc` is the only crate dependency).

![senselpad architecture](docs/senselpad-demo.svg)

## What It Does

Start `senselpad`, hit play on Spotify, and sculpt the live sound directly from your touchpad:

1. **Automatic PipeWire FX Routing:** `senselpad` creates a temporary 48 kHz `float32le` virtual sink (`senselpad_fx`), automatically moves Spotify (or any `--app NAME` / `--all` stream) into its real-time Rust DSP chain, streams the processed stereo audio out to your speakers/headphones, and cleanly restores every stream back to the hardware sink on exit.
2. **Touchpad X/Y/Z Hardware Fusion:** combines `evdev` multi-touch (`EVIOCGRAB` enabled by default, toggle with `g`), a direct `20x30` capacitive blob tracker fallback (`CAP20x30`) from Sensel's read-only HID Report ID 9 (`0x020F`), and 10 perimeter force sensors summed into continuous expression `Z`.
3. **24-Bit Terminal Console + Live 20-Band Spectrum:** glowing capacitive heatmap, finger crosshairs, exact live Hz/dB/Q readouts, `45 Hz .. 14 kHz` log-spaced spectrum analyzer, `IN`/`OUT` VU meters, `HOLD` latch (`Space`), and clean dry `BYPASS` (`b`).

## 8 Live Audio FX & EQ Programs (`fx` mode, default)

| Key | Name | X Axis | Y Axis | Force Z |
|---|---|---|---|---|
| `1` | **DJ LP/HP Filter** | Lowpass (left) <-> Flat <-> Highpass (right) | Resonance `Q` | Analog `tanh` drive |
| `2` | **3-Band Isolator** | Low `<250Hz` <-> Mid `<2.8k` <-> High | `-24 dB` Kill .. `+12 dB` Boost | Low-mid punch |
| `3` | **Parametric EQ** | `55 Hz .. 12 kHz` log sweep | `-20 dB` Cut .. `+18 dB` Boost | Band sharpness `Q` |
| `4` | **Vocal Formant** | Vowel morph `A-E-I-O-U` | Formant resonance | Bite & drive |
| `5` | **Dub Echo Send** | Beat sync (`1/16 .. 1/2`) | Feedback + tape damping | Echo throw send |
| `6` | **Beat Roll/Loop** | Stutter roll (`1/32 .. 1/2` bar) | Lowpass sweep | Bitcrush grit |
| `7` | **Bitcrush Lo-Fi** | Sample-rate crush (`48k .. 1.3k`) | Bit depth (`16 .. 3 bit`) | Vinyl saturation |
| `8` | **Jet Flanger** | Comb delay (`0.35 .. 7.8 ms`) | Resonant feedback | Stereo jet depth |

Press **`m`** at any time to switch into **Synth Mode** (8 standalone polyphonic synths + BPM ping-pong delay + 4-bar overdub looper).

## Usage

```sh
# Route Spotify through live Kaoss EQ/FX (default mode)
senselpad

# Start immediately with 3-Band Isolator EQ or Parametric EQ
senselpad fx --program 2
senselpad fx --program 3

# Route ALL desktop audio (Spotify, browser, etc.)
senselpad fx --all

# Route a specific PipeWire app
senselpad fx --app firefox

# Standalone 48 kHz polyphonic synth + 4-bar looper
senselpad synth

# Passive listen without grabbing desktop mouse cursor
senselpad --no-grab
```

## Build & Install

Inside Podman (or any standard Rust toolchain):

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
./install.sh
```

Ensure your user is in the `input` group so `/dev/hidraw*` and `/dev/input/event*` are readable.

## License

MIT
