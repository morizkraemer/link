//! Background worker that fetches titles and waveforms for newly loaded tracks.

use crate::dbserver::{Client, TrackRef};
use crate::model::Shared;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread;

pub struct Job {
    pub key: String,
    pub ip: Ipv4Addr,
    pub player: u8,
    pub track: TrackRef,
}

pub fn start(shared: Arc<Shared>) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    thread::spawn(move || {
        let mut cache: HashMap<String, Info> = HashMap::new();
        for job in rx {
            if let Some(info) = cache.get(&job.key) {
                apply(&shared, &job.key, info);
                continue;
            }
            match fetch(&shared, &job) {
                Ok(info) => {
                    apply(&shared, &job.key, &info);
                    cache.insert(job.key.clone(), info);
                }
                Err(e) => eprintln!("Could not fetch track {} from player {} ({}): {e}", job.track.id, job.player, job.ip),
            }
        }
    });
    tx
}

type Info = (Option<String>, Option<String>, Option<u32>);

fn fetch(shared: &Shared, job: &Job) -> std::io::Result<Info> {
    // Pose as the player that holds the media; this works because our own number is above 4.
    let mut c = Client::connect(job.ip, job.player)?;
    let md = c.metadata(&job.track)?;
    let preview = c.waveform_preview(&job.track)?;
    let detail = c.waveform_detail(&job.track)?;
    let grid = c.beat_grid(&job.track)?;
    let cues = c.cues(&job.track)?;
    c.close();
    let mut assets = shared.assets.lock().unwrap();
    if let Some(w) = preview {
        assets.insert(format!("preview/{}", job.key), ("application/json", w.to_json().into_bytes()));
    }
    if let Some(d) = detail {
        assets.insert(format!("detail/{}", job.key), ("application/octet-stream", d));
    }
    let track = serde_json::json!({
        "beats": grid.iter().map(|(b, t)| [*b as u32, *t]).collect::<Vec<_>>(),
        "cues": cues,
    });
    assets.insert(format!("track/{}", job.key), ("application/json", track.to_string().into_bytes()));
    Ok((md.title, md.artist, md.duration))
}

fn apply(shared: &Shared, key: &str, (title, artist, duration): &Info) {
    shared.update(|s| {
        for d in s.devices.iter_mut() {
            if let Some(t) = d.track.as_mut().filter(|t| t.key == key) {
                t.title = title.clone();
                t.artist = artist.clone();
                if duration.is_some() { t.duration = *duration; }
                t.loaded = true;
            }
        }
    });
}
