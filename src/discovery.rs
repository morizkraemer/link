//! Bonjour / mDNS-SD advertising, so other apps on the network can find linkscope
//! as `_linkscope._tcp.local.` without anyone typing an IP address.

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::time::Duration;

pub const SERVICE_TYPE: &str = "_linkscope._tcp.local.";

pub struct Announcer {
    daemon: ServiceDaemon,
    fullname: String,
}

/// The computer's name, e.g. "Moriz-MacBook" (without any ".local" suffix).
pub fn host_name() -> String {
    let raw = hostname::get().ok().and_then(|h| h.into_string().ok()).unwrap_or_else(|| "linkscope".into());
    let name = raw.trim_end_matches('.').trim_end_matches(".local").to_string();
    if name.is_empty() { "linkscope".into() } else { name }
}

impl Announcer {
    /// Starts advertising. Returns an error (and advertises nothing) if mDNS can't start;
    /// the caller logs it and carries on without discovery.
    pub fn start(port: u16, link_on: bool) -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        // IPv4 only, on every interface. The daemon re-checks interfaces every few seconds
        // and re-announces with the new addresses when they change.
        let _ = daemon.disable_interface(IfKind::IPv6);
        let host = host_name();
        let txt = [
            ("v", "1"),
            ("events", "/events"),
            ("assets", "/asset/"),
            ("link", if link_on { "on" } else { "off" }),
        ];
        let info = ServiceInfo::new(SERVICE_TYPE, &host, &format!("{host}.local."), "", port, &txt[..])
            .map_err(|e| e.to_string())?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info).map_err(|e| e.to_string())?;
        Ok(Self { daemon, fullname })
    }

    pub fn fullname(&self) -> &str { &self.fullname }

    /// Sends the goodbye packet so browsers drop us right away, then stops the daemon.
    pub fn stop(&self) {
        if let Ok(rx) = self.daemon.unregister(&self.fullname) {
            let _ = rx.recv_timeout(Duration::from_secs(1));
        }
        if let Ok(rx) = self.daemon.shutdown() {
            let _ = rx.recv_timeout(Duration::from_secs(1));
        }
    }
}
