//! Bridge from the Pro DJ Link tempo master into an Ableton Link session.
//! On every beat from the master player (or mixer), Link's tempo is set to the master's BPM
//! and Link's bar phase is lined up so Link beat 1 falls on the player's downbeat.

use rusty_link::{AblLink, SessionState};
use std::sync::Mutex;

const QUANTUM: f64 = 4.0;
/// Phase errors smaller than this (in beats, about 6 ms at 128 BPM) are left alone so Link
/// isn't nudged on every beat by network jitter.
const PHASE_TOLERANCE: f64 = 0.012;

pub struct LinkBridge {
    link: AblLink,
    state: Mutex<SessionState>,
    source: Mutex<Option<u8>>,
}

#[derive(Clone, serde::Serialize, Default)]
pub struct LinkInfo {
    pub enabled: bool,
    pub peers: u64,
    pub tempo: f64,
    /// Device number currently driving Link, if any.
    pub source: Option<u8>,
}

impl LinkBridge {
    pub fn new() -> Self {
        let link = AblLink::new(120.0);
        link.enable(true);
        Self { link, state: Mutex::new(SessionState::new()), source: Mutex::new(None) }
    }

    /// Call when a beat packet arrives from the tempo master.
    pub fn beat(&self, bpm: f64, beat_in_bar: u8, device: u8) {
        if !(20.0..=999.0).contains(&bpm) || !(1..=4).contains(&beat_in_bar) { return; }
        *self.source.lock().unwrap() = Some(device);
        let now = self.link.clock_micros();
        let mut s = self.state.lock().unwrap();
        self.link.capture_app_session_state(&mut s);
        if (s.tempo() - bpm).abs() > 0.005 {
            s.set_tempo(bpm, now);
        }
        // The beat that should be happening right now: the nearest Link beat whose
        // position in the bar matches the player's beat within the bar.
        let current = s.beat_at_time(now, QUANTUM);
        let want_phase = (beat_in_bar - 1) as f64;
        let bar_start = (current / QUANTUM).floor() * QUANTUM;
        let candidates = [bar_start - QUANTUM, bar_start, bar_start + QUANTUM].map(|b| b + want_phase);
        let target = candidates.into_iter().min_by(|a, b| (a - current).abs().total_cmp(&(b - current).abs())).unwrap();
        if (target - current).abs() > PHASE_TOLERANCE {
            s.force_beat_at_time(target, now, QUANTUM);
        }
        self.link.commit_app_session_state(&s);
    }

    /// Call when the master's tempo changes between beats (pitch fader moves).
    pub fn tempo(&self, bpm: f64, device: u8) {
        if !(20.0..=999.0).contains(&bpm) { return; }
        *self.source.lock().unwrap() = Some(device);
        let mut s = self.state.lock().unwrap();
        self.link.capture_app_session_state(&mut s);
        if (s.tempo() - bpm).abs() > 0.005 {
            s.set_tempo(bpm, self.link.clock_micros());
            self.link.commit_app_session_state(&s);
        }
    }

    pub fn info(&self) -> LinkInfo {
        let source = *self.source.lock().unwrap();
        let mut s = self.state.lock().unwrap();
        self.link.capture_app_session_state(&mut s);
        LinkInfo { enabled: self.link.is_enabled(), peers: self.link.num_peers(), tempo: s.tempo(), source }
    }
}
