# senselpad

[![CI](https://github.com/perkelelabs/senselpad/actions/workflows/ci.yml/badge.svg)](https://github.com/perkelelabs/senselpad/actions/workflows/ci.yml)

Korg Kaoss Pad-inspired expressive multi-touch and pressure synthesizer + 4-bar phrase looper for Sensel/Cirque haptic touchpads on Linux (`2C2F:*`, built for ThinkPad X1 Carbon Gen 14 `SNSL0035:00 2C2F:0035` / `AN1`).

![senselpad architecture](docs/senselpad-demo.svg)

## Concept

Touchpad sensors normally only drive a desktop cursor. `senselpad` fuses two live Linux streams simultaneously:

1. **`evdev` multi-touch (`ABS_MT_*`):** up to 4 simultaneous finger voices (`X` = scale-quantized pitch, `Y` = filter/timbre/modulation), with optional exclusive `EVIOCGRAB` (`g` key) so dragging on the touchpad does not move your desktop pointer. `MT_TOOL_PALM` contacts are automatically ignored.
2. **Strictly read-only Sensel HID Report ID 9 (`0x020F`):** streams the raw `20x30` capacitive matrix for the live pad glow and sums the `10` perimeter force sensors (`F0..F9`) into continuous pressure expression `Z` (filter resonance, overdrive, FM bloom, stutter, swell).

Stereo 48 kHz `f32` audio streams straight into PipeWire via `pw-cat` (with `aplay` fallback) using only `libc` as a crate dependency.

## 8 Built-in Programs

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

Performance FX and controls:
- **8 Scales (`s`):** Min Pent, Dorian, Phrygian, Maj Pent, Hirajoshi, Harm Min, Chromatic, Ribbon Free (`r` cycles root `C..B`).
- **Hold Latch (`Space` / `h`):** freezes active voices at their current X/Y/Z when lifting your fingers.
- **BPM-Synced Ping-Pong Delay (`d`):** OFF -> SPACE -> DUB -> INF (`+`/`-` adjusts 60..200 BPM).
- **4-Bar Stereo Looper (`l` / `c`):** EMPTY -> REC -> PLAY -> OVERDUB -> PLAY (`c` clears loop).

## Quick Start

### 1. Permissions

Grant your user (`input` group) read/write access to `/dev/hidraw*` and read access to `/dev/input/event*`:

```udev
SUBSYSTEM=="hidraw", SUBSYSTEMS=="hid", ATTRS{id/vendor}=="2c2f", GROUP="input", MODE="0660"
```

### 2. Build and Install

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
./install.sh
```

### 3. Play

```sh
# Terminal Kaoss Pad (grabs physical touchpad by default, press 'g' to release/regrab)
senselpad

# Neon KP3 Web UI (http://127.0.0.1:8770/, supports both physical touchpad and browser mouse drag)
senselpad web

# Without grabbing desktop cursor (passive listen mode)
senselpad tui --no-grab

# List all 8 programs
senselpad programs
```

## License

MIT
