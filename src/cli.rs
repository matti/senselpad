//! Pure CLI argument parser for `senselpad`.

use crate::desktop_pad::PadMode;
use crate::dsp::Program;
use crate::fx::FxProgram;
use crate::pipewire::AppFilter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayMode {
    Fx,
    Synth,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOpts {
    pub mode: PlayMode,
    pub pad_mode: PadMode,
    pub filter: AppFilter,
    pub audio: bool,
    pub bpm: u16,
    pub fx_program: FxProgram,
    pub synth_program: Program,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Run(RunOpts),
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
        return Ok(Command::Run(RunOpts {
            mode: PlayMode::Fx,
            pad_mode: PadMode::Kaoss,
            filter: AppFilter::App("spotify".to_owned()),
            audio: true,
            bpm: 124,
            fx_program: FxProgram::DjFilter,
            synth_program: Program::AcidBass,
        }));
    }

    let first = raw[0].as_str();
    match first {
        "-h" | "--help" | "help" => return Ok(Command::Help),
        "-V" | "--version" | "version" => return Ok(Command::Version),
        "programs" | "list" => return Ok(Command::Programs),
        _ => {}
    }

    let (mut mode, start_idx) = match first {
        "fx" | "eq" | "tui" => (PlayMode::Fx, 1),
        "synth" => (PlayMode::Synth, 1),
        s if s.starts_with('-') => (PlayMode::Fx, 0),
        other => return Err(format!("unknown subcommand `{other}` (run with --help)")),
    };

    let mut pad_mode = PadMode::Kaoss;
    let mut filter = AppFilter::App("spotify".to_owned());
    let mut audio = true;
    let mut bpm = 124u16;
    let mut fx_program = FxProgram::DjFilter;
    let mut synth_program = Program::AcidBass;

    let mut i = start_idx;
    while i < raw.len() {
        match raw[i].as_str() {
            "--desktop" => pad_mode = PadMode::Desktop,
            "--app" => {
                let val = raw
                    .get(i + 1)
                    .ok_or_else(|| "missing app name after --app".to_owned())?;
                filter = AppFilter::App(val.clone());
                mode = PlayMode::Fx;
                i += 1;
            }
            "--all" => {
                filter = AppFilter::All;
                mode = PlayMode::Fx;
            }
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
                fx_program = FxProgram::from_number(num)
                    .ok_or_else(|| format!("program out of range `{num}` (expected 1..8)"))?;
                synth_program = Program::from_number(num)
                    .ok_or_else(|| format!("program out of range `{num}` (expected 1..8)"))?;
                i += 1;
            }
            "--help" | "-h" => return Ok(Command::Help),
            "--version" | "-V" => return Ok(Command::Version),
            other => return Err(format!("unexpected argument `{other}`")),
        }
        i += 1;
    }

    Ok(Command::Run(RunOpts {
        mode,
        pad_mode,
        filter,
        audio,
        bpm,
        fx_program,
        synth_program,
    }))
}

pub fn help_text() -> &'static str {
    "senselpad - Pure Rust Korg Kaoss Pad Live Audio FX/EQ & Synth for Sensel/Cirque touchpads

USAGE:
  senselpad [OPTIONS]
  senselpad fx [--app <name> | --all] [--desktop] [--no-audio] [--bpm 60..200] [--program 1..8]
  senselpad synth [--desktop] [--no-audio] [--bpm 60..200] [--program 1..8]
  senselpad programs

MODES:
  fx (default)   Route Spotify (or --app NAME / --all) through Kaoss EQ & FX to speakers
  synth          48 kHz stereo polyphonic Kaoss synthesizer + 4-bar looper
  programs       List all 8 FX/EQ programs and 8 synth programs

OPTIONS:
  --desktop      Start in DESKTOP mode (normal mouse, senselpad paused; toggle via g / Tab)

KEYS:
  1..8       Select FX/EQ program (or synth program in Synth mode)
  g / Tab    Toggle KAOSS (desktop cursor off) <-> DESKTOP (normal mouse, pad paused)
  m          Toggle FX (PipeWire audio) / SYNTH mode live
  Space / h  HOLD latch (lock EQ/FX coordinates while browsing other apps)
  b          Clean dry bypass (in FX mode)
  l / c      Cycle / clear 4-bar Looper (Synth mode)
  s / r      Cycle scale / root note (Synth mode)
  d          Cycle ping-pong delay (Synth mode)
  a          Rescan & attach matching PipeWire audio streams
  t          Tare resting force baseline
  + / -      Adjust BPM
  q / Esc    Quit cleanly, restore desktop touchpad and audio streams
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_fx_all_and_synth_flags() {
        assert_eq!(
            parse_args(["senselpad"]).unwrap(),
            Command::Run(RunOpts {
                mode: PlayMode::Fx,
                pad_mode: PadMode::Kaoss,
                filter: AppFilter::App("spotify".to_owned()),
                audio: true,
                bpm: 124,
                fx_program: FxProgram::DjFilter,
                synth_program: Program::AcidBass,
            })
        );

        assert_eq!(
            parse_args(["senselpad", "fx", "--all", "--program", "2"]).unwrap(),
            Command::Run(RunOpts {
                mode: PlayMode::Fx,
                pad_mode: PadMode::Kaoss,
                filter: AppFilter::All,
                audio: true,
                bpm: 124,
                fx_program: FxProgram::IsolatorEq,
                synth_program: Program::SupersawLead,
            })
        );

        assert_eq!(
            parse_args(["senselpad", "synth", "--bpm", "138"]).unwrap(),
            Command::Run(RunOpts {
                mode: PlayMode::Synth,
                pad_mode: PadMode::Kaoss,
                filter: AppFilter::App("spotify".to_owned()),
                audio: true,
                bpm: 138,
                fx_program: FxProgram::DjFilter,
                synth_program: Program::AcidBass,
            })
        );

        assert_eq!(
            parse_args(["senselpad", "--desktop"]).unwrap(),
            Command::Run(RunOpts {
                mode: PlayMode::Fx,
                pad_mode: PadMode::Desktop,
                filter: AppFilter::App("spotify".to_owned()),
                audio: true,
                bpm: 124,
                fx_program: FxProgram::DjFilter,
                synth_program: Program::AcidBass,
            })
        );
    }

    #[test]
    fn rejects_invalid_args() {
        assert!(parse_args(["senselpad", "web"]).is_err());
        assert!(parse_args(["senselpad", "--program", "9"]).is_err());
        assert!(parse_args(["senselpad", "--app"]).is_err());
    }
}
