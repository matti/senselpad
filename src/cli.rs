//! Pure CLI argument parser for `senselpad`.

use crate::dsp::Program;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthOpts {
    pub grab: bool,
    pub audio: bool,
    pub bpm: u16,
    pub program: Program,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Tui(SynthOpts),
    Web { port: u16, opts: SynthOpts },
    Programs,
    Help,
    Version,
}

pub fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args
        .into_iter()
        .skip(1)
        .map(|s| s.as_ref().to_owned())
        .collect();
    if raw.is_empty() {
        return Ok(Command::Tui(SynthOpts {
            grab: true,
            audio: true,
            bpm: 124,
            program: Program::AcidBass,
        }));
    }

    let first = raw[0].as_str();
    match first {
        "-h" | "--help" | "help" => return Ok(Command::Help),
        "-V" | "--version" | "version" => return Ok(Command::Version),
        "programs" | "list" => return Ok(Command::Programs),
        _ => {}
    }

    let (mode, start_idx, default_grab) = match first {
        "tui" => ("tui", 1, true),
        "web" => ("web", 1, false),
        s if s.starts_with('-') => ("tui", 0, true),
        other => return Err(format!("unknown subcommand `{other}` (run with --help)")),
    };

    let mut grab = default_grab;
    let mut audio = true;
    let mut bpm = 124u16;
    let mut program = Program::AcidBass;
    let mut port = 8770u16;

    let mut i = start_idx;
    while i < raw.len() {
        match raw[i].as_str() {
            "--grab" => grab = true,
            "--no-grab" => grab = false,
            "--no-audio" => audio = false,
            "--bpm" => {
                let val = raw
                    .get(i + 1)
                    .ok_or_else(|| "missing value after --bpm".to_owned())?;
                let parsed: u16 = val
                    .parse()
                    .map_err(|_| format!("invalid BPM `{val}` (expected 60..200)"))?;
                bpm = parsed.clamp(60, 200);
                i += 1;
            }
            "--program" | "-p" => {
                let val = raw
                    .get(i + 1)
                    .ok_or_else(|| "missing value after --program".to_owned())?;
                let num: u8 = val
                    .parse()
                    .map_err(|_| format!("invalid program `{val}` (expected 1..8)"))?;
                program = Program::from_number(num)
                    .ok_or_else(|| format!("program out of range `{num}` (expected 1..8)"))?;
                i += 1;
            }
            "--port" if mode == "web" => {
                let val = raw
                    .get(i + 1)
                    .ok_or_else(|| "missing value after --port".to_owned())?;
                port = val.parse().map_err(|_| format!("invalid port `{val}`"))?;
                if port == 0 {
                    return Err("port must be 1..65535".to_owned());
                }
                i += 1;
            }
            "--help" | "-h" => return Ok(Command::Help),
            "--version" | "-V" => return Ok(Command::Version),
            other => return Err(format!("unexpected argument `{other}`")),
        }
        i += 1;
    }

    let opts = SynthOpts {
        grab,
        audio,
        bpm,
        program,
    };
    if mode == "web" {
        Ok(Command::Web { port, opts })
    } else {
        Ok(Command::Tui(opts))
    }
}

pub fn help_text() -> &'static str {
    "senselpad - Korg Kaoss Pad-inspired expressive synth for Sensel/Cirque haptic touchpads

USAGE:
  senselpad [OPTIONS]
  senselpad tui [--no-grab] [--no-audio] [--bpm 60..200] [--program 1..8]
  senselpad web [--port 8770] [--grab | --no-grab] [--no-audio] [--bpm 60..200] [--program 1..8]
  senselpad programs

MODES:
  tui        Terminal Kaoss Pad visualizer + keyboard control (grabs touchpad by default)
  web        Localhost neon KP3 web UI with interactive XY pad + live 20x30 heatmap
  programs   List the 8 built-in synth/effect programs

KEYS (TUI & WEB):
  1..8       Select synth program
  Space / h  Toggle HOLD (latch active voices)
  l          Cycle 4-bar Looper (EMPTY -> REC -> PLAY -> OVERDUB)
  c          Clear Looper
  s / r      Cycle musical scale / root note
  d          Cycle ping-pong delay (OFF -> SPACE -> DUB -> INF)
  + / -      Adjust BPM
  g          Toggle exclusive touchpad grab (EVIOCGRAB)
  t          Tare resting force baseline
  q / Esc    Quit (releases grab cleanly)
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tui_and_web_defaults_and_flags() {
        assert_eq!(
            parse_args(["senselpad"]).unwrap(),
            Command::Tui(SynthOpts {
                grab: true,
                audio: true,
                bpm: 124,
                program: Program::AcidBass,
            })
        );
        assert_eq!(
            parse_args([
                "senselpad",
                "web",
                "--port",
                "18770",
                "--no-audio",
                "--program",
                "4"
            ])
            .unwrap(),
            Command::Web {
                port: 18770,
                opts: SynthOpts {
                    grab: false,
                    audio: false,
                    bpm: 124,
                    program: Program::FmGlassBell,
                }
            }
        );
    }

    #[test]
    fn rejects_bad_flags() {
        assert!(parse_args(["senselpad", "nope"]).is_err());
        assert!(parse_args(["senselpad", "--program", "9"]).is_err());
        assert!(parse_args(["senselpad", "web", "--port", "0"]).is_err());
    }
}
