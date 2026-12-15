//! Main entrypoint for `senselpad`.

use senselpad::audio::AudioSession;
use senselpad::cli::{Command, help_text, parse_args};
use senselpad::desktop_pad::DesktopTouchpadGuard;
use senselpad::dsp::Program;
use senselpad::evdev::TouchpadInput;
use senselpad::fx::FxProgram;
use senselpad::hid::SenselForceFeed;
use senselpad::tui;

fn main() {
    let cmd = match parse_args(std::env::args()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    match cmd {
        Command::Help => {
            print!("{}", help_text());
        }
        Command::Version => {
            println!("senselpad {}", env!("CARGO_PKG_VERSION"));
        }
        Command::Programs => {
            println!("=== FX / EQ Programs (default FX mode, keys 1..8) ===");
            for p in FxProgram::ALL {
                println!("  {}  {:<16}  {}", p.number(), p.name(), p.role_hint());
            }
            println!("\n=== Synth Programs (press [m] for Synth mode, keys 1..8) ===");
            for p in Program::ALL {
                println!("  {}  {:<16}  {}", p.number(), p.name(), p.role_hint());
            }
        }
        Command::Run(opts) => {
            let mut desktop_pad = DesktopTouchpadGuard::start(opts.pad_mode);
            let evdev = TouchpadInput::start();
            let hid = SenselForceFeed::start();
            let session = AudioSession::start(
                opts.mode,
                opts.filter,
                f32::from(opts.bpm),
                opts.fx_program,
                opts.synth_program,
                opts.audio,
            );
            let res = tui::run(&session, &evdev, &hid, &mut desktop_pad);
            drop(desktop_pad);
            drop(session);
            drop(evdev);
            drop(hid);
            if let Err(e) = res {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    }
}
