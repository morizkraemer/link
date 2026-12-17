//! Client for the players' track database server ("dbserver"), used to fetch track titles and
//! waveform previews. Message layout follows Deep Symmetry's dysentery notes and beat-link.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const QUERY_PORT: u16 = 12523;
const MAGIC: u32 = 0x872349ae;
const TIMEOUT: Duration = Duration::from_secs(5);

const MENU_MAIN: u8 = 1;
const MENU_DATA: u8 = 8;

const REQ_SETUP: u16 = 0x0000;
const REQ_TEARDOWN: u16 = 0x0100;
const REQ_METADATA: u16 = 0x2002;
const REQ_WAVE_PREVIEW: u16 = 0x2004;
const REQ_ANLZ_TAG: u16 = 0x2c04;
const REQ_RENDER_MENU: u16 = 0x3000;
const REQ_CUE_LIST: u16 = 0x2104;
const REQ_BEAT_GRID: u16 = 0x2204;
const REQ_WAVE_DETAIL: u16 = 0x2904;
const REQ_CUE_LIST_EXT: u16 = 0x2b04;
const RES_BEAT_GRID: u16 = 0x4602;
const RES_CUE_LIST: u16 = 0x4702;
const RES_WAVE_DETAIL: u16 = 0x4a02;
const RES_CUE_LIST_EXT: u16 = 0x4e02;
const RES_ANLZ_TAG: u16 = 0x4f02;

const RES_MENU_AVAILABLE: u16 = 0x4000;
const RES_MENU_HEADER: u16 = 0x4001;
const RES_UNAVAILABLE: u16 = 0x4003;
const RES_MENU_ITEM: u16 = 0x4101;
const RES_MENU_FOOTER: u16 = 0x4201;

const TAG_COLOR_PREVIEW: u32 = 0x34565750; // "PWV4"
const TAG_COLOR_DETAIL: u32 = 0x35565750; // "PWV5"
const FILE_EXT: u32 = 0x00545845; // ".EXT"

#[derive(Debug, Clone)]
pub enum Field {
    Num(u32, u8),
    Blob(Vec<u8>),
    Str(String),
}

impl Field {
    fn num(v: u32) -> Self { Field::Num(v, 4) }
    fn arg_tag(&self) -> u8 {
        match self { Field::Num(..) => 0x06, Field::Blob(_) => 0x03, Field::Str(_) => 0x02 }
    }
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Field::Num(v, 1) => { out.push(0x0f); out.push(*v as u8); }
            Field::Num(v, 2) => { out.push(0x10); out.extend_from_slice(&(*v as u16).to_be_bytes()); }
            Field::Num(v, _) => { out.push(0x11); out.extend_from_slice(&v.to_be_bytes()); }
            Field::Blob(b) => { out.push(0x14); out.extend_from_slice(&(b.len() as u32).to_be_bytes()); out.extend_from_slice(b); }
            Field::Str(s) => {
                let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
                out.push(0x26);
                out.extend_from_slice(&(units.len() as u32).to_be_bytes());
                for u in units { out.extend_from_slice(&u.to_be_bytes()); }
            }
        }
    }
    pub fn as_num(&self) -> Option<u32> { if let Field::Num(v, _) = self { Some(*v) } else { None } }
    pub fn as_str(&self) -> Option<&str> { if let Field::Str(s) = self { Some(s) } else { None } }
    pub fn as_blob(&self) -> Option<&[u8]> { if let Field::Blob(b) = self { Some(b) } else { None } }
}

fn read_exact<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn read_field(r: &mut impl Read) -> io::Result<Field> {
    let [tag] = read_exact::<1>(r)?;
    Ok(match tag {
        0x0f => Field::Num(read_exact::<1>(r)?[0] as u32, 1),
        0x10 => Field::Num(u16::from_be_bytes(read_exact::<2>(r)?) as u32, 2),
        0x11 => Field::Num(u32::from_be_bytes(read_exact::<4>(r)?), 4),
        0x14 => {
            let len = u32::from_be_bytes(read_exact::<4>(r)?) as usize;
            if len > 4 << 20 { return Err(io::Error::other("blob too large")); }
            let mut b = vec![0u8; len];
            r.read_exact(&mut b)?;
            Field::Blob(b)
        }
        0x26 => {
            let chars = u32::from_be_bytes(read_exact::<4>(r)?) as usize;
            if chars > 1 << 16 { return Err(io::Error::other("string too large")); }
            let mut b = vec![0u8; chars * 2];
            r.read_exact(&mut b)?;
            let units: Vec<u16> = b.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            Field::Str(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
        }
        t => return Err(io::Error::other(format!("unknown field tag 0x{t:02x}"))),
    })
}

#[derive(Debug)]
pub struct Message {
    pub kind: u16,
    pub args: Vec<Field>,
}

fn read_message(r: &mut impl Read) -> io::Result<Message> {
    if read_field(r)?.as_num() != Some(MAGIC) { return Err(io::Error::other("bad message start")); }
    let _tx = read_field(r)?;
    let kind = read_field(r)?.as_num().ok_or_else(|| io::Error::other("bad type"))? as u16;
    let argc = read_field(r)?.as_num().ok_or_else(|| io::Error::other("bad arg count"))? as usize;
    let tags = match read_field(r)? { Field::Blob(b) => b, _ => return Err(io::Error::other("bad arg tags")) };
    let mut args: Vec<Field> = Vec::with_capacity(argc);
    for i in 0..argc.min(12) {
        // A zero-length blob after a zero length number is not sent at all.
        if tags.get(i) == Some(&0x03) && matches!(args.last(), Some(Field::Num(0, _))) {
            args.push(Field::Blob(Vec::new()));
        } else {
            args.push(read_field(r)?);
        }
    }
    Ok(Message { kind, args })
}

pub struct Client {
    stream: TcpStream,
    tx: u32,
    posing_as: u8,
}

pub struct TrackRef {
    pub slot: u8,
    pub track_type: u8,
    pub id: u32,
}

#[derive(Default, Debug)]
pub struct Metadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub duration: Option<u32>,
}

/// Normalised waveform: per column a height 0..=255 and an RGB colour.
pub struct Waveform {
    pub style: &'static str,
    pub heights: Vec<u8>,
    pub colors: Vec<[u8; 3]>,
}

impl Client {
    /// Ask the player which port its dbserver listens on, then connect and say hello.
    pub fn connect(ip: Ipv4Addr, posing_as: u8) -> io::Result<Self> {
        let mut q = TcpStream::connect_timeout(&SocketAddr::from((ip, QUERY_PORT)), TIMEOUT)?;
        q.set_read_timeout(Some(TIMEOUT))?;
        q.write_all(&[0, 0, 0, 0x0f])?;
        q.write_all(b"RemoteDBServer\0")?;
        let port = u16::from_be_bytes(read_exact::<2>(&mut q)?);
        if port == 0xffff || port == 0 { return Err(io::Error::other("dbserver not ready")); }

        let stream = TcpStream::connect_timeout(&SocketAddr::from((ip, port)), TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut c = Client { stream, tx: 0, posing_as };
        let mut hello = Vec::new();
        Field::num(1).write(&mut hello);
        c.stream.write_all(&hello)?;
        if read_field(&mut c.stream)?.as_num() != Some(1) { return Err(io::Error::other("bad greeting")); }
        c.send(0xfffffffe, REQ_SETUP, &[Field::num(posing_as as u32)])?;
        let r = read_message(&mut c.stream)?;
        if r.kind != RES_MENU_AVAILABLE { return Err(io::Error::other(format!("setup refused: 0x{:04x}", r.kind))); }
        Ok(c)
    }

    fn send(&mut self, tx: u32, kind: u16, args: &[Field]) -> io::Result<()> {
        let mut out = Vec::new();
        Field::num(MAGIC).write(&mut out);
        Field::num(tx).write(&mut out);
        Field::Num(kind as u32, 2).write(&mut out);
        Field::Num(args.len() as u32, 1).write(&mut out);
        let mut tags = [0u8; 12];
        for (i, a) in args.iter().enumerate() { tags[i] = a.arg_tag(); }
        Field::Blob(tags.to_vec()).write(&mut out);
        for a in args { a.write(&mut out); }
        self.stream.write_all(&out)
    }

    fn request(&mut self, kind: u16, args: &[Field]) -> io::Result<Message> {
        self.tx += 1;
        self.send(self.tx, kind, args)?;
        read_message(&mut self.stream)
    }

    fn rmst(&self, menu: u8, t: &TrackRef) -> Field {
        Field::num(((self.posing_as as u32) << 24) | ((menu as u32) << 16) | ((t.slot as u32) << 8) | t.track_type as u32)
    }

    pub fn metadata(&mut self, t: &TrackRef) -> io::Result<Metadata> {
        let r = self.request(REQ_METADATA, &[self.rmst(MENU_MAIN, t), Field::num(t.id)])?;
        let count = r.args.get(1).and_then(Field::as_num).unwrap_or(0);
        let mut md = Metadata::default();
        if r.kind != RES_MENU_AVAILABLE || count == 0 || count == 0xffffffff { return Ok(md); }
        self.tx += 1;
        let tx = self.tx;
        let args = [self.rmst(MENU_MAIN, t), Field::num(0), Field::num(count), Field::num(0), Field::num(count), Field::num(0)];
        self.send(tx, REQ_RENDER_MENU, &args)?;
        if read_message(&mut self.stream)?.kind != RES_MENU_HEADER { return Err(io::Error::other("expected menu header")); }
        loop {
            let m = read_message(&mut self.stream)?;
            match m.kind {
                RES_MENU_ITEM => {
                    let item = m.args.get(6).and_then(Field::as_num).unwrap_or(0) & 0xffff;
                    let label = m.args.get(3).and_then(Field::as_str).map(str::to_string);
                    let num = m.args.get(1).and_then(Field::as_num);
                    match item {
                        0x04 => md.title = label,
                        0x07 => md.artist = label,
                        0x0b => md.duration = num,
                        _ => {}
                    }
                }
                RES_MENU_FOOTER => break,
                k => return Err(io::Error::other(format!("unexpected 0x{k:04x} in menu"))),
            }
        }
        Ok(md)
    }

    /// Colour preview if the track has one (rekordbox 6 / NXS2 analysis), otherwise blue.
    pub fn waveform_preview(&mut self, t: &TrackRef) -> io::Result<Option<Waveform>> {
        let r = self.request(REQ_ANLZ_TAG, &[self.rmst(MENU_MAIN, t), Field::num(t.id), Field::num(TAG_COLOR_PREVIEW), Field::num(FILE_EXT)])?;
        if r.kind != RES_UNAVAILABLE {
            if let Some(b) = r.args.get(3).and_then(Field::as_blob) {
                if b.len() > 28 + 6 { return Ok(Some(parse_color(&b[28..]))); }
            }
        }
        let r = self.request(REQ_WAVE_PREVIEW, &[self.rmst(MENU_DATA, t), Field::num(1), Field::num(t.id), Field::num(0)])?;
        if r.kind == RES_UNAVAILABLE { return Ok(None); }
        Ok(r.args.get(3).and_then(Field::as_blob).filter(|b| !b.is_empty()).map(parse_blue))
    }

    /// Scrolling waveform, 150 entries per second. Encoded as 4 bytes per entry: height 0-255, r, g, b.
    pub fn waveform_detail(&mut self, t: &TrackRef) -> io::Result<Option<Vec<u8>>> {
        let r = self.request(REQ_ANLZ_TAG, &[self.rmst(MENU_MAIN, t), Field::num(t.id), Field::num(TAG_COLOR_DETAIL), Field::num(FILE_EXT)])?;
        if r.kind == RES_ANLZ_TAG {
            if let Some(b) = r.args.get(3).and_then(Field::as_blob).filter(|b| b.len() > 28 + 2) {
                return Ok(Some(parse_color_detail(&b[28..])));
            }
        }
        let r = self.request(REQ_WAVE_DETAIL, &[self.rmst(MENU_MAIN, t), Field::num(t.id), Field::num(0)])?;
        if r.kind != RES_WAVE_DETAIL { return Ok(None); }
        Ok(r.args.get(3).and_then(Field::as_blob).filter(|b| b.len() > 19).map(|b| parse_blue_detail(&b[19..])))
    }

    /// Beat grid: (beat within bar, time in ms) for every beat.
    pub fn beat_grid(&mut self, t: &TrackRef) -> io::Result<Vec<(u8, u32)>> {
        let r = self.request(REQ_BEAT_GRID, &[self.rmst(MENU_DATA, t), Field::num(t.id)])?;
        if r.kind != RES_BEAT_GRID { return Ok(Vec::new()); }
        let b = r.args.get(3).and_then(Field::as_blob).unwrap_or(&[]);
        Ok(b.get(20..).unwrap_or(&[]).chunks_exact(16)
            .map(|e| (u16::from_le_bytes([e[0], e[1]]) as u8, u32::from_le_bytes([e[4], e[5], e[6], e[7]])))
            .collect())
    }

    /// Hot cues, memory points and loops. Tries the newer format with colours first.
    pub fn cues(&mut self, t: &TrackRef) -> io::Result<Vec<Cue>> {
        let r = self.request(REQ_CUE_LIST_EXT, &[self.rmst(MENU_DATA, t), Field::num(t.id), Field::num(0)])?;
        if r.kind == RES_CUE_LIST_EXT {
            let b = r.args.get(3).and_then(Field::as_blob).unwrap_or(&[]);
            let count = r.args.get(4).and_then(Field::as_num).unwrap_or(0) as usize;
            return Ok(parse_cues_ext(b, count));
        }
        let r = self.request(REQ_CUE_LIST, &[self.rmst(MENU_DATA, t), Field::num(t.id)])?;
        if r.kind != RES_CUE_LIST { return Ok(Vec::new()); }
        Ok(parse_cues_old(r.args.get(3).and_then(Field::as_blob).unwrap_or(&[])))
    }

    pub fn close(mut self) {
        let _ = self.send(0xfffffffe, REQ_TEARDOWN, &[]);
    }
}

fn normalise(raw: Vec<u8>) -> Vec<u8> {
    let max = raw.iter().copied().max().unwrap_or(1).max(1) as u32;
    raw.into_iter().map(|h| (h as u32 * 255 / max) as u8).collect()
}

/// Blue preview: 2 bytes per column, height in the low 5 bits, whiteness in the next byte.
pub fn parse_blue(b: &[u8]) -> Waveform {
    let cols: Vec<&[u8]> = b.chunks_exact(2).collect();
    let heights = normalise(cols.iter().map(|c| c[0] & 0x1f).collect());
    let colors = cols.iter().map(|c| if c[1] & 0x07 >= 5 { [116, 246, 244] } else { [43, 89, 255] }).collect();
    Waveform { style: "blue", heights, colors }
}

/// Colour preview: 6 bytes per column, bytes 3..6 are red, green and blue band heights.
pub fn parse_color(b: &[u8]) -> Waveform {
    let cols: Vec<&[u8]> = b.chunks_exact(6).collect();
    let heights = normalise(cols.iter().map(|c| c[3].max(c[4]).max(c[5])).collect());
    let colors = cols.iter().map(|c| {
        let m = c[3].max(c[4]).max(c[5]).max(1) as u32;
        [(c[3] as u32 * 255 / m) as u8, (c[4] as u32 * 255 / m) as u8, (c[5] as u32 * 255 / m) as u8]
    }).collect();
    Waveform { style: "color", heights, colors }
}

impl Waveform {
    pub fn to_json(&self) -> String {
        let colors: Vec<String> = self.colors.iter().map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])).collect();
        serde_json::json!({ "style": self.style, "heights": self.heights, "colors": colors }).to_string()
    }
}

/// Colour detail: 2 bytes per entry. Bits 15-13 red, 12-10 blue, 9-7 green, 6-2 height.
pub fn parse_color_detail(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() * 2);
    for c in b.chunks_exact(2) {
        let bits = u16::from_be_bytes([c[0], c[1]]) as u32;
        let h = (bits >> 2) & 0x1f;
        let (r, bl, g) = ((bits >> 13) & 7, (bits >> 10) & 7, (bits >> 7) & 7);
        out.extend_from_slice(&[(h * 255 / 31) as u8, (r * 255 / 7) as u8, (g * 255 / 7) as u8, (bl * 255 / 7) as u8]);
    }
    out
}

/// Blue detail: 1 byte per entry, height in the low 5 bits, whiteness in the top 3.
pub fn parse_blue_detail(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() * 4);
    for &v in b {
        let h = (v & 0x1f) as u32;
        let w = ((v >> 5) & 7) as u32;
        // From deep blue towards white as intensity rises.
        let (r, g, bl) = (40 + w * 30, 90 + w * 23, 255);
        out.extend_from_slice(&[(h * 255 / 31) as u8, r as u8, g as u8, bl as u8]);
    }
    out
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct Cue {
    /// 0 for a memory point, 1 = A, 2 = B, ...
    pub hot: u8,
    pub start_ms: u32,
    pub end_ms: Option<u32>,
    pub color: Option<String>,
}

fn le32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]])).unwrap_or(0)
}

fn parse_cues_ext(b: &[u8], count: usize) -> Vec<Cue> {
    let mut out = Vec::new();
    let mut off = 0;
    for _ in 0..count {
        let size = le32(b, off) as usize;
        if size < 0x20 || off + size > b.len() { break; }
        let e = &b[off..off + size];
        let (hot, flag) = (e[4], e[6]);
        if flag != 0 || hot != 0 {
            let comment_len = if size > 0x49 { u16::from_le_bytes([e[0x48], e[0x49]]) as usize } else { 0 };
            let rgb = (hot != 0).then(|| e.get(comment_len + 0x4f..comment_len + 0x52)).flatten()
                .filter(|c| c.iter().any(|&v| v != 0))
                .map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
            out.push(Cue { hot, start_ms: le32(e, 12), end_ms: (flag == 2).then(|| le32(e, 16)), color: rgb });
        }
        off += size;
    }
    out.sort_by_key(|c| c.start_ms);
    out
}

fn parse_cues_old(b: &[u8]) -> Vec<Cue> {
    let hf = |v: u32| v * 100 / 15; // half-frames to ms
    let mut out: Vec<Cue> = b.chunks_exact(36).filter(|e| e[1] != 0 || e[2] != 0).map(|e| Cue {
        hot: e[2],
        start_ms: hf(le32(e, 12)),
        end_ms: (e[0] != 0).then(|| hf(le32(e, 16))),
        color: None,
    }).collect();
    out.sort_by_key(|c| c.start_ms);
    out
}
