//! Zero-dependency non-blocking HTTP + SSE server for `senselpad web`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::dsp::{ActiveNote, KaossEngine, Program, TouchInput, fuse_touches};
use crate::evdev::TouchpadInput;
use crate::hid::SenselForceFeed;
use crate::protocol::json_escape;

const INDEX_HTML: &str = include_str!("web_ui.html");
static STOP_WEB: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sig(_sig: libc::c_int) {
    STOP_WEB.store(true, Ordering::Relaxed);
}

#[derive(Default, Clone, Copy)]
struct WebPointer {
    active: bool,
    x: f32,
    y: f32,
    z: f32,
}

pub fn run(
    port: u16,
    engine: Arc<Mutex<KaossEngine>>,
    evdev: Arc<TouchpadInput>,
    hid: Arc<SenselForceFeed>,
    audio_backend: &str,
) -> Result<(), String> {
    STOP_WEB.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGINT, on_sig as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_sig as *const () as libc::sighandler_t);
    }

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr).map_err(|e| format!("failed to bind {addr}: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed to set non-blocking listener: {e}"))?;

    println!("senselpad KP3 studio listening at http://{addr}/");
    println!("Press Ctrl+C to stop.");

    let subscribers: Arc<Mutex<Vec<TcpStream>>> = Arc::new(Mutex::new(Vec::new()));
    let web_pointer: Arc<Mutex<WebPointer>> = Arc::new(Mutex::new(WebPointer::default()));

    // Accept HTTP requests on a dedicated thread so idle browser preconnect sockets
    // never stall real-time touch processing or SSE streaming.
    let accept_handle = {
        let engine = Arc::clone(&engine);
        let subscribers = Arc::clone(&subscribers);
        let web_pointer = Arc::clone(&web_pointer);
        let evdev = Arc::clone(&evdev);
        let hid = Arc::clone(&hid);
        thread::spawn(move || {
            while !STOP_WEB.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let engine = Arc::clone(&engine);
                        let subscribers = Arc::clone(&subscribers);
                        let web_pointer = Arc::clone(&web_pointer);
                        let evdev = Arc::clone(&evdev);
                        let hid = Arc::clone(&hid);
                        thread::spawn(move || {
                            handle_http_client(
                                stream,
                                engine,
                                subscribers,
                                web_pointer,
                                evdev,
                                hid,
                            );
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        })
    };

    let mut tick: u32 = 0;
    while !STOP_WEB.load(Ordering::Relaxed) {
        let ev_snap = evdev.snapshot();
        let hid_snap = hid.snapshot();
        let ptr_snap = web_pointer.lock().map(|g| *g).unwrap_or_default();

        let ptr_touch = ptr_snap.active.then_some(TouchInput {
            id: 9999,
            x: ptr_snap.x,
            y: ptr_snap.y,
            force_z: ptr_snap.z.max(hid_snap.force_z),
        });
        let (touches, input_source) = fuse_touches(&ev_snap, &hid_snap, ptr_touch);

        let json_payload = if let Ok(mut g) = engine.lock() {
            g.update_touches(&touches, hid_snap.force_z);
            if tick.is_multiple_of(4) {
                let notes = g.active_notes();
                let scope = g.scope_ordered();
                format_sse_state(
                    &g,
                    &notes,
                    &scope,
                    &ev_snap,
                    &hid_snap,
                    input_source,
                    audio_backend,
                )
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        if !json_payload.is_empty()
            && let Ok(mut subs) = subscribers.lock()
        {
            let msg = format!("data: {json_payload}\n\n");
            subs.retain_mut(|s| s.write_all(msg.as_bytes()).is_ok());
        }

        tick = tick.wrapping_add(1);
        thread::sleep(Duration::from_millis(8));
    }

    let _ = accept_handle.join();
    Ok(())
}

fn parse_query(target: &str) -> (&str, HashMap<String, String>) {
    let Some((path, qs)) = target.split_once('?') else {
        return (target, HashMap::new());
    };
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_owned(), v.replace('+', " "));
        }
    }
    (path, map)
}

fn handle_http_client(
    mut stream: TcpStream,
    engine: Arc<Mutex<KaossEngine>>,
    subscribers: Arc<Mutex<Vec<TcpStream>>>,
    web_pointer: Arc<Mutex<WebPointer>>,
    evdev: Arc<TouchpadInput>,
    hid: Arc<SenselForceFeed>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
        return;
    }
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
    }

    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let (path, params) = parse_query(raw_target);

    match (method, path) {
        ("GET", "/") => {
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                INDEX_HTML.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(INDEX_HTML.as_bytes());
        }
        ("GET", "/events") => {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            let hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
            if stream.write_all(hdr.as_bytes()).is_ok()
                && let Ok(mut guard) = subscribers.lock()
            {
                guard.push(stream);
            }
        }
        ("POST", "/api/control") => {
            let action = params.get("action").map(String::as_str).unwrap_or("");
            let value = params.get("value").map(String::as_str).unwrap_or("");
            match action {
                "program" => {
                    if let Ok(n) = value.parse::<u8>()
                        && let Some(p) = Program::from_number(n)
                        && let Ok(mut g) = engine.lock()
                    {
                        g.set_program(p);
                    }
                }
                "hold" => {
                    if let Ok(mut g) = engine.lock() {
                        g.toggle_hold();
                    }
                }
                "loop" => {
                    if let Ok(mut g) = engine.lock() {
                        g.toggle_loop();
                    }
                }
                "clear_loop" => {
                    if let Ok(mut g) = engine.lock() {
                        g.clear_loop();
                    }
                }
                "scale" => {
                    if let Ok(mut g) = engine.lock() {
                        g.scale = g.scale.next();
                    }
                }
                "root" => {
                    if let Ok(mut g) = engine.lock() {
                        g.cycle_root();
                    }
                }
                "delay" => {
                    if let Ok(mut g) = engine.lock() {
                        g.delay_mode = g.delay_mode.next();
                    }
                }
                "bpm_delta" => {
                    if let Ok(d) = value.parse::<f32>()
                        && let Ok(mut g) = engine.lock()
                    {
                        let next = g.bpm + d;
                        g.set_bpm(next);
                    }
                }
                "grab" => {
                    let _ = evdev.toggle_grab();
                }
                "tare" => {
                    hid.tare();
                }
                _ => {}
            }
            let body = "{\"ok\":true}";
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
        ("POST", "/api/pointer") => {
            let active = params.get("active").map(String::as_str) == Some("1");
            let x = params
                .get("x")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.5);
            let y = params
                .get("y")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.5);
            let z = params
                .get("z")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            if let Ok(mut g) = web_pointer.lock() {
                *g = WebPointer { active, x, y, z };
            }
            let body = "{\"ok\":true}";
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
        _ => {
            let body = "Not Found";
            let hdr = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
    }
}

fn format_sse_state(
    g: &KaossEngine,
    notes: &[ActiveNote],
    scope: &[f32],
    ev: &crate::evdev::EvdevTouchSnapshot,
    hid: &crate::hid::SenselForceSnapshot,
    input_source: &str,
    audio_backend: &str,
) -> String {
    let mut out = String::with_capacity(4096);
    let _ = write!(
        out,
        "{{\"program_num\":{},\"program_name\":{},\"role_hint\":{},\"scale\":{},\"root\":{},\"bpm\":{:.1},\"hold\":{},\"delay\":{},\"looper\":{},\"loop_progress\":{:.3},\"audio_backend\":{},\"input_source\":{},\"evdev_available\":{},\"evdev_events\":{},\"grabbed\":{},\"palm_count\":{},\"hid_available\":{},\"hid_idle\":{},\"hid_fps\":{:.1},\"force_z\":{:.3},\"max_abs_cap\":{},\"num_rows\":{},\"num_cols\":{},\"peak_l\":{:.3},\"peak_r\":{:.3},\"notes\":[",
        g.program.number(),
        json_escape(g.program.name()),
        json_escape(g.program.role_hint()),
        json_escape(g.scale.name()),
        json_escape(g.root_name()),
        g.bpm,
        g.hold,
        json_escape(g.delay_mode.name()),
        json_escape(g.looper_state.name()),
        g.loop_progress,
        json_escape(audio_backend),
        json_escape(input_source),
        ev.available,
        ev.event_count,
        ev.grabbed,
        ev.palm_count,
        hid.available,
        hid.idle,
        hid.fps,
        hid.force_z,
        hid.max_abs_cap,
        hid.num_rows,
        hid.num_cols,
        g.peak_l,
        g.peak_r,
    );
    for (i, n) in notes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"slot\":{},\"x\":{:.4},\"y\":{:.4},\"hz\":{:.2},\"note\":{}}}",
            n.slot,
            n.x,
            n.y,
            n.hz,
            json_escape(&n.note)
        );
    }
    out.push_str("],\"scope\":[");
    for (i, &s) in scope.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{s:.4}");
    }
    out.push_str("],\"mutual\":[");
    for (i, &v) in hid.mutual.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{v}");
    }
    out.push_str("]}");
    out
}
