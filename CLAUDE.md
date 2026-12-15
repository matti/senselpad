# senselpad Project Conventions

- Only dependency allowed is `libc`. Keep the crate zero-bloat and standard-library based.
- Keep all Sensel HID Report ID 9 operations strictly read-only (`bit 7 = 1` in `build_read_cmd`). Never emit register writes or flash commands.
- Keep `evdev` reading strictly passive (no `EVIOCGRAB`), so `gnome-shell` never suffers `libevdev` tracking-ID desync. `DesktopTouchpadGuard` toggles GNOME `org.gnome.desktop.peripherals.touchpad send-events` for `KAOSS <-> DESKTOP` switching and automatically restores it on exit.
- Keep DSP math, scale quantization, delay, looper, and protocol framing pure and unit-tested.
- All code, comments, commit messages, and documentation must be in English with no em/en dashes.
- Always run inside Podman before committing:
  `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
