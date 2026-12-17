//! linkscope: watch Pro DJ Link devices on the local network in a browser.
//! Usage: linkscope [--port 8080] [--player 7] [--no-link]

mod dbserver;
mod link;
mod metadata;
mod model;
mod prolink;

use model::{Shared, Snapshot};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const PAGE: &str = include_str!("../public/index.html");

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let port: u16 = arg("--port").and_then(|v| v.parse().ok()).unwrap_or(8080);
    let player: u8 = arg("--player").and_then(|v| v.parse().ok()).unwrap_or(7);

    let shared = Arc::new(Shared::new(Snapshot { virtual_player: player, ..Default::default() }));
    let link = (!std::env::args().any(|a| a == "--no-link")).then(|| Arc::new(link::LinkBridge::new()));
    if let Some(l) = link.clone() {
        let shared = shared.clone();
        thread::spawn(move || loop {
            let info = l.info();
            let changed = shared.get().1.link.as_ref().map(|o| (o.peers, (o.tempo * 100.0).round(), o.source)) != Some((info.peers, (info.tempo * 100.0).round(), info.source));
            if changed { shared.update(|s| s.link = Some(info)); }
            thread::sleep(Duration::from_millis(500));
        });
    }
    if let Err(e) = prolink::ProLink::new(shared.clone(), player, link).start() {
        eprintln!("Could not open the Pro DJ Link ports (50000-50002): {e}");
        eprintln!("If rekordbox is running on this computer, quit it and try again.");
        std::process::exit(1);
    }

    let listener = TcpListener::bind(("0.0.0.0", port)).unwrap_or_else(|e| {
        eprintln!("Could not listen on port {port}: {e}");
        std::process::exit(1);
    });
    println!("linkscope running at http://localhost:{port}");
    println!("Waiting for Pro DJ Link devices on the network...");

    for stream in listener.incoming().flatten() {
        let shared = shared.clone();
        thread::spawn(move || { let _ = handle(stream, shared); });
    }
}

fn handle(mut stream: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    let mut line = String::new();
    BufReader::new(stream.try_clone()?).read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    match path {
        "/events" => {
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n")?;
            let mut seen = u64::MAX;
            loop {
                let (version, mut snap) = shared.get();
                if version != seen {
                    seen = version;
                    // Move each playing position forward by how long it waited here, so the
                    // browser gets "where the player is now" rather than a stale value.
                    for d in snap.devices.iter_mut() {
                        if let (Some(ms), Some(at), true, Some(bpm), Some(tb)) = (d.position_ms, d.position_at, d.playing, d.bpm, d.track_bpm) {
                            if tb > 0.0 { d.position_ms = Some(ms + (at.elapsed().as_secs_f64() * 1000.0 * bpm / tb) as u32); }
                        }
                    }
                    let json = serde_json::to_string(&snap).unwrap_or_default();
                    stream.write_all(format!("data: {json}\n\n").as_bytes())?;
                }
                thread::sleep(Duration::from_millis(15)); // pick up changes quickly
            }
        }
        p if p.starts_with("/asset/") => {
            let body = shared.assets.lock().unwrap().get(&p["/asset/".len()..]).cloned();
            match body {
                Some((kind, body)) => {
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    stream.write_all(head.as_bytes())?;
                    stream.write_all(&body)
                }
                None => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            }
        }
        "/" | "/index.html" => {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PAGE.len());
            stream.write_all(head.as_bytes())?;
            stream.write_all(PAGE.as_bytes())
        }
        _ => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    }
}
