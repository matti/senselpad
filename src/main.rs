//! Main entrypoint for `senselpad`.

use std::sync::{Arc, Mutex};

use senselpad::audio::AudioEngine;
use senselpad::cli::{Command, SynthOpts, help_text, parse_args};
use senselpad::dsp::{KaossEngine, Program};
use senselpad::evdev::TouchpadInput;
use senselpad::hid::SenselForceFeed;
use senselpad::{tui, web};

fn build_runtime(
    opts: &SynthOpts,
) -> (
    Arc<Mutex<KaossEngine>>,
    TouchpadInput,
    SenselForceFeed,
    AudioEngine,
) {
    let mut dsp = KaossEngine::new();
    dsp.set_program(opts.program);
    dsp.set_bpm(f32::from(opts.bpm));
    let engine = Arc::new(Mutex::new(dsp));
    let evdev = TouchpadInput::start(opts.grab);
    let hid = SenselForceFeed::start();
    let audio = AudioEngine::start(Arc::clone(&engine), opts.audio);
    (engine, evdev, hid, audio)
}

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
            println!("senselpad built-in programs (1..8):");
            for p in Program::ALL {
                println!("  {}  {:<13}  {}", p.number(), p.name(), p.role_hint());
            }
        }
        Command::Tui(opts) => {
            let (engine, evdev, hid, audio) = build_runtime(&opts);
            let res = tui::run(engine, &evdev, &hid, &audio.active_backend);
            drop(audio);
            drop(evdev);
            drop(hid);
            if let Err(e) = res {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Command::Web { port, opts } => {
            let (engine, evdev, hid, audio) = build_runtime(&opts);
            let res = web::run(port, engine, &evdev, &hid, &audio.active_backend);
            drop(audio);
            drop(evdev);
            drop(hid);
            if let Err(e) = res {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    }
}
