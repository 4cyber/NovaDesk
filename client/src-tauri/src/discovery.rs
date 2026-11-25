//! LAN discovery over mDNS/DNS-SD: every host announces `_novadesk._tcp.local.`
//! (unless hidden in the settings) and browses for the others, so the
//! dashboard can list the computers on the network. Announcements carry only
//! what the dashboard shows (ID, computer name, OS, port), never credentials.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;

pub const SERVICE_TYPE: &str = "_novadesk._tcp.local.";

#[derive(Clone, Serialize)]
pub struct LanDevice {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub os: String,
    /// Milliseconds since the epoch when the device was last resolved.
    pub last_seen: u64,
}

pub struct Discovery {
    daemon: ServiceDaemon,
    own_id: String,
    port: u16,
    /// Full mDNS name of our announcement while visible.
    registered: Mutex<Option<String>>,
    /// Other hosts by full mDNS name.
    devices: Arc<Mutex<HashMap<String, LanDevice>>>,
    /// Which browse may still update `devices`: the listener of a browse that
    /// `refresh` replaced stops at its next event instead of putting back stale hosts.
    generation: Arc<std::sync::atomic::AtomicU64>,
    /// Last `refresh` (ms): hosts not seen again since then leave the list after `REFRESH_GRACE_MS`.
    refreshed_at: std::sync::atomic::AtomicU64,
}

/// After a refresh, hosts still on the network answer the new queries within a second
/// or two: until then the list keeps what it had instead of going empty.
const REFRESH_GRACE_MS: u64 = 5000;

/// Computer name as shown to the other devices.
pub fn computer_name() -> String {
    let name = gethostname::gethostname().to_string_lossy().trim().to_string();
    if name.is_empty() { "PC".into() } else { name }
}

/// mDNS host label: letters, digits and dashes only.
fn host_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    if label.is_empty() { "novadesk".into() } else { label }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Picks the address to show: a private IPv4 if there is one.
fn pick_address(addrs: &[Ipv4Addr]) -> Option<Ipv4Addr> {
    let usable = || addrs.iter().copied().filter(|a| !a.is_loopback() && !a.is_link_local() && !a.is_unspecified());
    usable().find(|a| a.is_private()).or_else(|| usable().next())
}

/// Browses for hosts and keeps `devices` up to date, on a thread that ends when the
/// daemon shuts down or a new browse replaces this one.
fn listen(
    daemon: &ServiceDaemon,
    devices: Arc<Mutex<HashMap<String, LanDevice>>>,
    own: String,
    generation: Arc<std::sync::atomic::AtomicU64>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let mine = generation.fetch_add(1, Ordering::AcqRel) + 1;
    let receiver = daemon.browse(SERVICE_TYPE).map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("novadesk-mdns".into())
        .spawn(move || {
            while let Ok(event) = receiver.recv() {
                if generation.load(Ordering::Acquire) != mine {
                    break;
                }
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        let id = info.get_property_val_str("id").unwrap_or_default().to_string();
                        if id.is_empty() || id == own {
                            continue;
                        }
                        let addrs: Vec<Ipv4Addr> = info.get_addresses_v4().into_iter().collect();
                        let Some(addr) = pick_address(&addrs) else { continue };
                        let device = LanDevice {
                            id,
                            name: info.get_property_val_str("name").unwrap_or("PC").to_string(),
                            host: addr.to_string(),
                            port: info.get_port(),
                            os: info.get_property_val_str("os").unwrap_or_default().to_string(),
                            last_seen: now_ms(),
                        };
                        devices.lock().unwrap().insert(info.get_fullname().to_string(), device);
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        devices.lock().unwrap().remove(&fullname);
                    }
                    _ => {}
                }
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl Discovery {
    /// Starts browsing; the announcement follows `visible`.
    pub fn start(own_id: &str, port: u16, visible: bool) -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let devices: Arc<Mutex<HashMap<String, LanDevice>>> = Arc::default();
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        listen(&daemon, devices.clone(), own_id.to_string(), generation.clone())?;

        let discovery = Self {
            daemon,
            own_id: own_id.to_string(),
            port,
            registered: Mutex::new(None),
            devices,
            generation,
            refreshed_at: std::sync::atomic::AtomicU64::new(0),
        };
        discovery.set_visible(visible);
        Ok(discovery)
    }

    /// Only looks for hosts, never announces anything: the phone app, which is
    /// not a host (on Android it needs the Wi-Fi multicast lock, see MainActivity.kt).
    pub fn browse_only() -> Result<Self, String> {
        Self::start("", 0, false)
    }

    /// Starts looking again from scratch. Queries are repeated less and less often
    /// (up to once an hour): the phone app calls this when it comes back to the
    /// foreground, as while in the background it missed the hosts' announcements.
    /// The list is not emptied: hosts that do not answer again leave it after a few seconds.
    pub fn refresh(&self) -> Result<(), String> {
        self.refreshed_at.store(now_ms(), std::sync::atomic::Ordering::Release);
        // A new browse replaces the old one, whose listener thread then ends
        listen(&self.daemon, self.devices.clone(), self.own_id.clone(), self.generation.clone())
    }

    /// Announces this host on the network, or withdraws the announcement.
    pub fn set_visible(&self, visible: bool) {
        let mut registered = self.registered.lock().unwrap();
        if !visible {
            if let Some(fullname) = registered.take() {
                let _ = self.daemon.unregister(&fullname);
            }
            return;
        }
        if registered.is_some() {
            return;
        }
        let name = computer_name();
        let properties = [
            ("id", self.own_id.as_str()),
            ("name", name.as_str()),
            ("os", std::env::consts::OS),
            ("proto", "1"),
        ];
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            // The ID keeps instance names unique even for computers with the same name
            &format!("NovaDesk {}", self.own_id),
            &format!("{}.local.", host_label(&name)),
            "",
            self.port,
            &properties[..],
        )
        .map(|info| info.enable_addr_auto());
        match info.and_then(|info| {
            let fullname = info.get_fullname().to_string();
            self.daemon.register(info).map(|_| fullname)
        }) {
            Ok(fullname) => *registered = Some(fullname),
            Err(e) => eprintln!("⚠️ [NovaDesk] Annuncio in rete (mDNS) non riuscito: {}", e),
        }
    }

    /// Other NovaDesk hosts currently on the network, by name.
    pub fn devices(&self) -> Vec<LanDevice> {
        let refreshed = self.refreshed_at.load(std::sync::atomic::Ordering::Acquire);
        let mut devices = self.devices.lock().unwrap();
        if refreshed > 0 && now_ms().saturating_sub(refreshed) >= REFRESH_GRACE_MS {
            devices.retain(|_, d| d.last_seen >= refreshed);
        }
        let mut list: Vec<LanDevice> = devices.values().cloned().collect();
        drop(devices);
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.host.cmp(&b.host)));
        list
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.set_visible(false);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_addresses() {
        assert_eq!(host_label("PC di Andrea"), "PC-di-Andrea");
        assert_eq!(host_label("..."), "novadesk");
        let lan: Ipv4Addr = "192.168.1.20".parse().unwrap();
        let link: Ipv4Addr = "169.254.3.4".parse().unwrap();
        let public: Ipv4Addr = "8.8.8.8".parse().unwrap();
        assert_eq!(pick_address(&[link, public, lan]), Some(lan));
        assert_eq!(pick_address(&[link, Ipv4Addr::LOCALHOST]), None);
    }

    /// Two daemons on this machine see each other (needs a network with multicast):
    /// `cargo test --lib discovery -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn finds_another_host() {
        let a = Discovery::start("111-111-111", 7901, true).unwrap();
        let b = Discovery::start("222-222-222", 7902, true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < deadline {
            if a.devices().iter().any(|d| d.id == "222-222-222") && b.devices().iter().any(|d| d.id == "111-111-111") {
                for d in a.devices() {
                    println!("{} {} {}:{} {}", d.id, d.name, d.host, d.port, d.os);
                }
                // Hiding withdraws the announcement
                b.set_visible(false);
                std::thread::sleep(std::time::Duration::from_secs(3));
                println!("dopo set_visible(false): {}", a.devices().iter().any(|d| d.id == "222-222-222"));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        panic!("i due host non si sono visti");
    }

    /// The phone app: finds a host without announcing itself, and finds it again
    /// after `refresh`. Needs a network with multicast, like the test above.
    #[test]
    #[ignore]
    fn browse_only_finds_host_and_refreshes() {
        let host = Discovery::start("333-333-333", 7903, true).unwrap();
        let phone = Discovery::browse_only().unwrap();
        let sees = |d: &Discovery| d.devices().iter().any(|x| x.id == "333-333-333");
        let wait = |d: &Discovery| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < deadline && !sees(d) {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            sees(d)
        };
        assert!(wait(&phone), "il telefono non vede l'host");
        // The phone is not announced (other tests' hosts may be around)
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(phone.registered.lock().unwrap().is_none());
        assert!(host.devices().iter().all(|d| d.port != 0));
        phone.refresh().unwrap();
        assert!(wait(&phone), "dopo refresh il telefono non rivede l'host");
    }
}
