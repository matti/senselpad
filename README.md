# senselpad

[![CI](https://github.com/matti/senselpad/actions/workflows/ci.yml/badge.svg)](https://github.com/matti/senselpad/actions/workflows/ci.yml)

Pure 100% Rust terminal Korg Kaoss Pad **Live Audio FX + EQ Processor** and polyphonic synthesizer for Sensel/Cirque haptic touchpads on Linux (`2C2F:*`, built for ThinkPad X1 Carbon Gen 14 `SNSL0035:00 2C2F:0035` / `AN1`).

Zero web UI. Zero bloat (`libc` is the only crate dependency).

![senselpad architecture](docs/senselpad-demo.svg)

## What It Does

Start `senselpad`, hit play on Spotify, and sculpt the live sound directly from your touchpad:

1. **Automatic PipeWire FX Routing:** `senselpad` loads a temporary 48 kHz `float32le` virtual sink (`senselpad_fx`), automatically moves Spotify (or any `--app NAME` / `--all` stream) through its real-time Rust DSP chain, streams the processed stereo audio out to your speakers or headphones, and cleanly restores every stream back to the hardware sink on exit.
2. **Touchpad X/Y/Z Hardware Fusion & `KAOSS <-> DESKTOP` Toggle:** reads passive `evdev` multi-touch (never kernel `EVIOCGRAB`) plus a direct `20x30` capacitive blob tracker fallback (`CAP20x30`) from Sensel's read-only HID Report ID 9 (`0x020F`), and sums 10 perimeter force sensors into continuous pressure `Z`. Press **`g`** or **`Tab`** at any time to switch between **`KAOSS`** (desktop cursor disabled via GNOME `send-events` so the pad drives `senselpad` exclusively) and **`DESKTOP`** (normal mouse restored, `senselpad` input paused without quitting).
3. **24-Bit Terminal Console + Live 20-Band Spectrum:** glowing capacitive heatmap, finger crosshairs, exact live Hz/dB/Q readouts, `45 Hz .. 14 kHz` log-spaced spectrum analyzer, `IN`/`OUT` VU meters, `HOLD` latch (`Space`), and clean dry `BYPASS` (`b`).

## 8 Live Audio FX & EQ Programs (`fx` mode, default)

| Key | Name | X Axis | Y Axis | Force Z |
|---|---|---|---|---|
| `1` | **DJ LP/HP Filter** | Lowpass (left) <-> Flat <-> Highpass (right) | Resonance `Q` | Analog `tanh` drive |
| `2` | **3-Band Isolator** | Low `<250 Hz` <-> Mid `<2.8 kHz` <-> High | `-24 dB` Kill .. `+12 dB` Boost | Low-mid punch |
| `3` | **Parametric EQ** | `55 Hz .. 12 kHz` log sweep | `-20 dB` Cut .. `+18 dB` Boost | Band sharpness `Q` |
| `4` | **Vocal Formant** | Vowel morph `A-E-I-O-U` | Formant resonance | Bite & drive |
| `5` | **Dub Echo Send** | Beat sync (`1/16 .. 1/2`) | Feedback + tape damping | Echo throw send |
| `6` | **Beat Roll/Loop** | Stutter roll (`1/32 .. 1/2` bar) | Lowpass sweep | Bitcrush grit |
| `7` | **Bitcrush Lo-Fi** | Sample-rate crush (`48 kHz .. 1.3 kHz`) | Bit depth (`16 .. 3 bit`) | Vinyl saturation |
| `8` | **Jet Flanger** | Comb delay (`0.35 .. 7.8 ms`) | Resonant feedback | Stereo jet depth |

## 8 Polyphonic Synth Programs (`synth` mode, press `m`)

Press **`m`** at any time to switch into standalone synthesizer mode with 8 scales (`Min Pent`, `Dorian`, `Phrygian`, `Maj Pent`, `Hirajoshi`, `Harm Min`, `Chromatic`, `Ribbon Free`), BPM ping-pong tape delay (`d`), and a 4-bar overdub stereo looper (`l` / `c`):

| Key | Name | X Axis | Y Axis | Force Z |
|---|---|---|---|---|
| `1` | **Acid 303** | Bass pitch | 2-pole SVF cutoff | Resonance + overdrive |
| `2` | **Supersaw** | Lead pitch | Filter brightness | Vibrato + crunch |
| `3` | **Space Pad** | Poly chord voice | Shimmer brightness | Harmonic swell |
| `4` | **FM Glass** | Bell pitch | FM mod index | Overtone bloom |
| `5` | **Kaoss Arp** | Arp root note | Filter + octave hop | 16th-note gate punch |
| `6` | **Glitch Grain** | Base pitch | Sample crush depth | Pitch chaos + stutter |
| `7` | **Dub Chord** | Minor 7th stab | Band/LP filter sweep | Tape saturation |
| `8` | **Sub Drone** | Deep sub + fifth | Formant sweep | Analog noise grit |

## Keyboard Controls

| Key | Action |
|---|---|
| `1..8` | Select active FX/EQ program (or synth program in Synth mode) |
| `g` / `Tab` | Toggle `KAOSS` (desktop cursor off) <-> `DESKTOP` (normal mouse, pad paused) |
| `m` | Toggle live between `FX` (PipeWire audio) and `SYNTH` modes |
| `Space` / `h` | Toggle `HOLD` latch (lock EQ/FX coordinates while browsing other apps) |
| `b` | Toggle clean dry bypass (in `FX` mode) |
| `l` / `c` | Cycle / clear 4-bar Looper (`SYNTH`) or engage Beat Roll (`FX`) |
| `s` / `r` | Cycle musical scale / root note (`SYNTH` mode) |
| `d` | Cycle ping-pong delay (`SYNTH`) or jump to `Dub Echo Send` (`FX`) |
| `a` | Re-scan and attach matching PipeWire audio streams |
| `t` | Tare resting capacitive + force baseline |
| `+` / `-` | Adjust tempo (`60..200 BPM`) |
| `q` / `Esc` | Quit cleanly, restore desktop touchpad and audio routing |

## PipeWire Audio Pipeline & Safety

- **Zero orphaned sinks or broken audio:** on exit, `SIGINT`, or `SIGTERM`, `PipeWireRouter::restore()` moves every redirected stream back to the original hardware sink, sweeps any stream remaining on `senselpad_fx`, unloads the temporary `module-null-sink`, and terminates helper `pw-cat` streams cleanly.
- **Strictly read-only HID protocol:** every Report ID 9 register command in `build_read_cmd` hardcodes bit 7 (`0x80`); zero register writes or flash operations are ever emitted, so userspace daemons (like `nippled`) keep working undisturbed.
- **Clean `KAOSS <-> DESKTOP` switching without `EVIOCGRAB`:** `evdev` stays strictly passive read-only (zero `libevdev` tracking-ID desync in `gnome-shell`). Instead, `DesktopTouchpadGuard` toggles GNOME `org.gnome.desktop.peripherals.touchpad send-events` (`disabled` in `KAOSS` mode, restored on `DESKTOP` mode or exit). In `DESKTOP` mode, touchpad input to `senselpad` pauses without quitting so browsing apps never disturbs your audio; PipeWire routing stays active and `HOLD` (`Space`) preserves any locked FX.

## Quick Start

### 1. Permissions

Ensure your user belongs to `input` and has access to Sensel `hidraw` and `evdev` nodes, for example via `/etc/udev/rules.d/99-sensel-hidraw.rules`:

```udev
SUBSYSTEM=="hidraw", SUBSYSTEMS=="hid", ATTRS{id/vendor}=="2c2f", GROUP="input", MODE="0660"
```

Reload rules (`sudo udevadm control --reload-rules && sudo udevadm trigger`) and verify `/dev/hidraw*` and `/dev/input/event*` group ownership.

### 2. Build and Install

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
./install.sh
```

`./install.sh` installs the binary to `~/.local/bin/senselpad`.

### 3. Usage

```sh
# Route Spotify through live Kaoss EQ/FX (default KAOSS mode)
senselpad

# Start in DESKTOP mode (normal mouse, senselpad paused; toggle via g / Tab)
senselpad --desktop

# Start immediately with 3-Band Isolator EQ or Parametric EQ
senselpad fx --program 2
senselpad fx --program 3

# Route ALL desktop audio (Spotify, browser, etc.)
senselpad fx --all

# Route a specific PipeWire app
senselpad fx --app firefox

# Standalone 48 kHz polyphonic synth + 4-bar looper
senselpad synth
```

## Related

- [senselscope](https://github.com/perkelelabs/senselscope) - Read-only HID/evdev inspector and raw capacitive + perimeter force visualizer for Sensel/Cirque haptic touchpads.

## License

MIT
