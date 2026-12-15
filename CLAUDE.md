# senselpad Project Conventions

- Only dependency allowed is `libc`. Keep the crate zero-bloat and standard-library based.
- Keep all Sensel HID Report ID 9 operations strictly read-only (`bit 7 = 1` in `build_read_cmd`). Never emit register writes or flash commands.
- Keep `evdev` reading strictly passive (no `EVIOCGRAB`), so the touchpad always continues driving desktop navigation normally.
- Keep DSP math, scale quantization, delay, looper, and protocol framing pure and unit-tested.
- All code, comments, commit messages, and documentation must be in English with no em/en dashes.
- Always run inside Podman before committing:
  `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
