//! Minimal Pro DJ Link listener, based on Deep Symmetry's "dysentery" protocol notes.
//! Port 50000: device announcements. 50001: beats. 50002: status.
//! To receive status packets we announce ourselves as a virtual player.

use crate::dbserver::TrackRef;
use crate::metadata::Job;
use crate::model::{device_mut, Iface, Shared, Track};
use std::sync::mpsc::Sender;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const HEADER: [u8; 10] = *b"Qspt1WmJOL";
const PORT_ANNOUNCE: u16 = 50000;
const PORT_BEAT: u16 = 50001;
const PORT_STATUS: u16 = 50002;
const DEVICE_TIMEOUT: Duration = Duration::from_secs(10);

const F_ONAIR: u8 = 0x08;
const F_SYNC: u8 = 0x10;
const F_MASTER: u8 = 0x20;
const F_PLAY: u8 = 0x40;

#[derive(Clone)]
struct NetIface {
    name: String,
    addr: Ipv4Addr,
    broadcast: Ipv4Addr,
    mac: [u8; 6],
}

pub struct ProLink {
    shared: Arc<Shared>,
    player_number: u8,
    iface: Arc<Mutex<Option<NetIface>>>,
    jobs: Sender<Job>,
    link: Option<Arc<crate::link::LinkBridge>>,
}

fn bind(port: u16) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    s.set_reuse_port(true)?;
    s.set_broadcast(true)?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    Ok(s.into())
}

fn name_at(b: &[u8], off: usize) -> String {
    b[off..off + 20].iter().take_while(|&&c| c != 0).map(|&c| c as char).collect()
}

fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([b[off], b[off + 1]])
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Pitch is a 3-byte value where 0x100000 means 0%.
fn pitch_at(b: &[u8], off: usize) -> f64 {
    let v = ((b[off] as u32) << 16) | ((b[off + 1] as u32) << 8) | b[off + 2] as u32;
    (v as f64 - 1048576.0) / 1048576.0 * 100.0
}

fn bpm(raw: u16) -> Option<f64> {
    (raw != 0xffff && raw != 0).then(|| raw as f64 / 100.0)
}

fn slot_name(v: u8) -> String {
    match v { 0 => "none", 1 => "CD", 2 => "SD", 3 => "USB", 4 => "rekordbox", _ => "other" }.into()
}

fn track_kind(v: u8) -> String {
    match v { 0 => "none", 1 => "rekordbox", 2 => "unanalyzed", 5 => "CD audio", _ => "other" }.into()
}

fn play_state(v: u8) -> String {
    match v {
        0x00 => "empty", 0x02 => "loading", 0x03 => "playing", 0x04 => "looping",
        0x05 => "paused", 0x06 => "cued", 0x07 => "cue play", 0x08 => "cue scratch",
        0x09 => "searching", 0x0e => "spun down", 0x11 => "ended", _ => "unknown",
    }.into()
}

impl ProLink {
    pub fn new(shared: Arc<Shared>, player_number: u8, link: Option<Arc<crate::link::LinkBridge>>) -> Self {
        let jobs = crate::metadata::start(shared.clone());
        Self { shared, player_number, iface: Arc::new(Mutex::new(None)), jobs, link }
    }

    pub fn start(&self) -> std::io::Result<()> {
        let announce = bind(PORT_ANNOUNCE)?;
        let beat = bind(PORT_BEAT)?;
        let status = bind(PORT_STATUS)?;
        let sender = announce.try_clone()?;

        self.spawn_listener(announce, Self::on_announce);
        self.spawn_listener(beat, Self::on_beat);
        self.spawn_listener(status, Self::on_status);

        // Keep-alive: announce ourselves so players send us status packets.
        let iface = self.iface.clone();
        let n = self.player_number;
        thread::spawn(move || loop {
            if let Some(i) = iface.lock().unwrap().clone() {
                let p = announce_packet(n, &i);
                let _ = sender.send_to(&p, (i.broadcast, PORT_ANNOUNCE));
            }
            thread::sleep(Duration::from_millis(1500));
        });

        // Drop devices that went quiet.
        let shared = self.shared.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(1));
            let stale = {
                let (_, s) = shared.get();
                s.devices.iter().any(|d| d.last_seen.map_or(false, |t| t.elapsed() > DEVICE_TIMEOUT))
            };
            if stale {
                shared.update(|s| s.devices.retain(|d| d.last_seen.map_or(true, |t| t.elapsed() <= DEVICE_TIMEOUT)));
            }
        });
        Ok(())
    }

    fn spawn_listener(&self, sock: UdpSocket, handler: fn(&Self, &[u8], Ipv4Addr)) {
        let me = Self { shared: self.shared.clone(), player_number: self.player_number, iface: self.iface.clone(), jobs: self.jobs.clone(), link: self.link.clone() };
        thread::spawn(move || {
            let mut buf = [0u8; 2048];
            loop {
                let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
                let b = &buf[..len];
                if len < 0x0c || b[..10] != HEADER { continue; }
                let std::net::SocketAddr::V4(from) = from else { continue };
                handler(&me, b, *from.ip());
            }
        });
    }

    fn on_announce(&self, b: &[u8], from: Ipv4Addr) {
        if b[0x0a] != 0x06 || b.len() < 0x36 { return; }
        let number = b[0x24];
        let ours = self.iface.lock().unwrap().as_ref().map(|i| i.addr == from).unwrap_or(false);
        if ours && number == self.player_number { return; }
        let ip = Ipv4Addr::new(b[0x2c], b[0x2d], b[0x2e], b[0x2f]);
        if self.iface.lock().unwrap().is_none() {
            if let Some(i) = pick_interface(ip) {
                eprintln!("Using interface {} ({}), announcing as player {}", i.name, i.addr, self.player_number);
                let shown = Iface { name: i.name.clone(), address: i.addr.to_string() };
                *self.iface.lock().unwrap() = Some(i);
                self.shared.update(|s| s.iface = Some(shown));
            }
        }
        let known = self.shared.get().1.devices.iter().any(|d| d.number == number && d.ip.is_some());
        if !known { eprintln!("Found {} (device {number}) at {ip}", name_at(b, 0x0c)); }
        self.shared.update(|s| {
            let d = device_mut(s, number);
            d.name = name_at(b, 0x0c);
            d.kind = match b[0x34] { 1 => "player", 2 => "mixer", 3 => "rekordbox", _ => "unknown" }.into();
            d.mac = Some(b[0x26..0x2c].iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":"));
            d.ip = Some(ip.to_string());
            d.last_seen = Some(Instant::now());
        });
    }

    fn on_beat(&self, b: &[u8], _from: Ipv4Addr) {
        match b[0x0a] {
            0x28 if b.len() >= 0x60 => {
              let mut master_beat = None;
              self.shared.update(|s| {
                let d = device_mut(s, b[0x21]);
                if d.name.starts_with("Device ") { d.name = name_at(b, 0x0b); }
                if d.kind == "unknown" { d.kind = "player".into(); }
                let pitch = pitch_at(b, 0x55);
                d.track_bpm = bpm(u16_at(b, 0x5a));
                d.pitch = Some(pitch);
                d.bpm = d.track_bpm.map(|t| t * (1.0 + pitch / 100.0));
                d.beat_in_bar = Some(b[0x5c]);
                d.last_seen = Some(Instant::now());
                if d.master { master_beat = d.bpm.map(|bpm| (bpm, b[0x5c], d.number)); }
              });
              if let (Some(link), Some((bpm, beat, n))) = (&self.link, master_beat) {
                  link.beat(bpm, beat, n);
              }
            }
            // CDJ-3000 precise position, about every 30ms.
            0x0b if b.len() >= 0x3c => self.shared.update(|s| {
                let d = device_mut(s, b[0x21]);
                d.position_ms = Some(u32_at(b, 0x28));
                d.position_at = Some(Instant::now());
                if let Some(t) = d.track.as_mut() {
                    if t.duration.is_none() { t.duration = Some(u32_at(b, 0x24)); }
                }
                d.last_seen = Some(Instant::now());
            }),
            // Mixer "channels on air". Subtype 0x03 is the 6-channel version (DJM-V10).
            0x03 if b.len() >= 0x28 => self.shared.update(|s| {
                let mut on: Vec<bool> = (0..4).map(|i| b[0x24 + i] == 1).collect();
                if b[0x1f] == 0x03 && b.len() >= 0x2f {
                    on.push(b[0x2d] == 1);
                    on.push(b[0x2e] == 1);
                }
                s.mixer_on_air = Some(on);
            }),
            _ => {}
        }
    }

    fn on_status(&self, b: &[u8], _from: Ipv4Addr) {
        let mut new_track = None;
        let mut master_tempo = None;
        match b[0x0a] {
            // Player status
            0x0a if b.len() >= 0xa8 => self.shared.update(|s| {
                let src_ip = s.devices.iter().find(|x| x.number == b[0x28])
                    .and_then(|x| x.ip.as_ref()?.parse::<Ipv4Addr>().ok());
                let d = device_mut(s, b[0x21]);
                let f = b[0x89];
                if d.name.starts_with("Device ") { d.name = name_at(b, 0x0b); }
                if d.kind == "unknown" { d.kind = "player".into(); }
                d.play_state = Some(play_state(b[0x7b]));
                d.playing = f & F_PLAY != 0;
                d.master = f & F_MASTER != 0;
                d.sync = f & F_SYNC != 0;
                d.on_air = f & F_ONAIR != 0;
                d.track_bpm = bpm(u16_at(b, 0x92));
                d.pitch = Some(pitch_at(b, 0x8d));
                let effective = pitch_at(b, 0x99);
                d.bpm = d.track_bpm.map(|t| t * (1.0 + effective / 100.0));
                let beat = u32_at(b, 0xa0);
                d.beat = (beat != 0xffffffff && beat != 0).then_some(beat);
                d.beat_in_bar = Some(b[0xa6]);
                if d.master && d.playing { master_tempo = d.bpm.map(|bpm| (bpm, d.number)); }
                d.firmware = Some(b[0x7c..0x80].iter().filter(|&&c| c != 0).map(|&c| c as char).collect());
                let id = u32_at(b, 0x2c);
                let (src, slot, kind) = (b[0x28], b[0x29], b[0x2a]);
                let key = format!("{src}-{slot}-{id}");
                if id == 0 {
                    d.track = None;
                    d.position_ms = None;
                } else if d.track.as_ref().map(|t| t.key != key).unwrap_or(true) {
                    d.track = Some(Track {
                        id, from_player: src, slot: slot_name(slot), kind: track_kind(kind),
                        number: u16_at(b, 0x32), key: key.clone(), ..Default::default()
                    });
                    d.position_ms = None;
                }
                // Queue a metadata fetch once we know the IP of the player holding the media.
                // Only rekordbox-analysed tracks have metadata and waveforms in the dbserver.
                if let Some(t) = d.track.as_mut().filter(|t| !t.requested && kind == 1) {
                    if let Some(ip) = src_ip {
                        t.requested = true;
                        new_track = Some((t.key.clone(), src, slot, kind, id, ip));
                    }
                }
                d.last_seen = Some(Instant::now());
            }),
            // Mixer status
            0x29 if b.len() >= 0x38 => self.shared.update(|s| {
                let d = device_mut(s, b[0x21]);
                if d.kind == "unknown" { d.kind = "mixer".into(); }
                d.master = b[0x27] & F_MASTER != 0;
                d.track_bpm = bpm(u16_at(b, 0x2e));
                d.bpm = d.track_bpm;
                d.beat_in_bar = Some(b[0x37]);
                d.last_seen = Some(Instant::now());
            }),
            _ => {}
        }
        if let (Some(link), Some((bpm, n))) = (&self.link, master_tempo) {
            link.tempo(bpm, n);
        }
        if let Some((key, src, slot, kind, id, ip)) = new_track {
            let _ = self.jobs.send(Job { key, ip, player: src, track: TrackRef { slot, track_type: kind, id } });
        }
    }
}

/// The interface on the same subnet as the first device we hear from.
fn pick_interface(device: Ipv4Addr) -> Option<NetIface> {
    for i in if_addrs::get_if_addrs().ok()? {
        let if_addrs::IfAddr::V4(v4) = &i.addr else { continue };
        if v4.ip.is_loopback() { continue; }
        let mask = u32::from(v4.netmask);
        if u32::from(v4.ip) & mask != u32::from(device) & mask { continue; }
        let broadcast = v4.broadcast.unwrap_or_else(|| Ipv4Addr::from(u32::from(v4.ip) | !mask));
        let mac = mac_address::mac_address_by_name(&i.name).ok().flatten().map(|m| m.bytes()).unwrap_or([0; 6]);
        return Some(NetIface { name: i.name.clone(), addr: v4.ip, broadcast, mac });
    }
    None
}

fn announce_packet(number: u8, i: &NetIface) -> Vec<u8> {
    let mut p = vec![0u8; 0x36];
    p[..10].copy_from_slice(&HEADER);
    p[0x0a] = 0x06;
    let name = b"linkscope";
    p[0x0c..0x0c + name.len()].copy_from_slice(name);
    p[0x20..0x24].copy_from_slice(&[0x01, 0x02, 0x00, 0x36]);
    p[0x24] = number;
    p[0x25] = 0x01;
    p[0x26..0x2c].copy_from_slice(&i.mac);
    p[0x2c..0x30].copy_from_slice(&i.addr.octets());
    p[0x30] = 0x01;
    p[0x34] = 0x01;
    p
}
