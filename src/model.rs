use serde::Serialize;

#[derive(Clone, Serialize, Default)]
pub struct Track {
    pub id: u32,
    #[serde(rename = "fromPlayer")]
    pub from_player: u8,
    pub slot: String,
    pub kind: String,
    pub number: u16,
    /// Cache key: source player, slot and rekordbox id.
    pub key: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// Seconds.
    pub duration: Option<u32>,
    /// Set once track data has been fetched and is available under /asset/.
    pub loaded: bool,
    /// Whether a metadata fetch has been queued.
    #[serde(skip)]
    pub requested: bool,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub number: u8,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub firmware: Option<String>,
    pub bpm: Option<f64>,
    pub track_bpm: Option<f64>,
    pub pitch: Option<f64>,
    pub play_state: Option<String>,
    pub playing: bool,
    pub master: bool,
    pub sync: bool,
    pub on_air: bool,
    pub beat: Option<u32>,
    pub beat_in_bar: Option<u8>,
    pub track: Option<Track>,
    /// Playhead in ms, from CDJ-3000 precise position packets.
    pub position_ms: Option<u32>,
    /// When the last position packet arrived, to correct for its age when sending.
    #[serde(skip)]
    pub position_at: Option<std::time::Instant>,
    #[serde(skip)]
    pub last_seen: Option<std::time::Instant>,
}

#[derive(Clone, Serialize)]
pub struct Iface {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub iface: Option<Iface>,
    pub virtual_player: u8,
    pub mixer_on_air: Option<Vec<bool>>,
    pub link: Option<crate::link::LinkInfo>,
    pub devices: Vec<Device>,
}

/// Shared state: a snapshot plus a version counter bumped on every change.
pub struct Shared {
    pub snap: std::sync::Mutex<(u64, Snapshot)>,
    /// Fetched track data served over HTTP: path -> (content type, body).
    /// Paths: preview/<key>, detail/<key>, track/<key>.
    pub assets: std::sync::Mutex<std::collections::HashMap<String, (&'static str, Vec<u8>)>>,
}

impl Shared {
    pub fn new(snap: Snapshot) -> Self {
        Self { snap: std::sync::Mutex::new((0, snap)), assets: Default::default() }
    }
    pub fn update(&self, f: impl FnOnce(&mut Snapshot)) {
        let mut g = self.snap.lock().unwrap();
        f(&mut g.1);
        g.0 += 1;
    }
    pub fn get(&self) -> (u64, Snapshot) {
        self.snap.lock().unwrap().clone()
    }
}

pub fn device_mut(s: &mut Snapshot, number: u8) -> &mut Device {
    if let Some(i) = s.devices.iter().position(|d| d.number == number) {
        return &mut s.devices[i];
    }
    s.devices.push(Device {
        number,
        name: format!("Device {number}"),
        kind: "unknown".into(),
        ..Default::default()
    });
    s.devices.sort_by_key(|d| d.number);
    let i = s.devices.iter().position(|d| d.number == number).unwrap();
    &mut s.devices[i]
}
