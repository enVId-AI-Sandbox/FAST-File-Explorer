//! Whether this computer is on a wired (Ethernet) connection, so that things which read many
//! files over the network, such as thumbnails of network shares, can be switched on only then.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Link {
    /// The connection that carries internet traffic is Ethernet.
    Wired,
    /// Wi-Fi, mobile data or anything else that is not a cable.
    Wireless,
    /// Could not tell (not connected, or the system would not say).
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionKind {
    Wired,
    Wifi,
    Cellular,
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionState {
    pub link: Link,
    pub kind: ConnectionKind,
    pub on_wifi: bool,
    pub on_mobile_data: bool,
    #[serde(default)]
    pub metered: bool,
    #[serde(default)]
    pub hotspot: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct ClientHint {
    kind: Option<ConnectionKind>,
    metered: bool,
    hotspot: bool,
}

static CLIENT_HINT: parking_lot::Mutex<ClientHint> = parking_lot::Mutex::new(ClientHint { kind: None, metered: false, hotspot: false });
static LAST_STATE: parking_lot::Mutex<Option<(Instant, ConnectionState)>> = parking_lot::Mutex::new(None);
static HINT_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Allow the WebView host (e.g. Android Chromium NetworkInformation) to pass a transport hint when
/// OS socket inspection is unavailable or sandboxed.
pub fn set_client_hint(kind: Option<ConnectionKind>) {
    set_client_hints(kind, false, false);
}

/// Synchronize both transport kind and metered/hotspot hints from the WebView host.
pub fn set_client_hints(kind: Option<ConnectionKind>, metered: bool, hotspot: bool) {
    HINT_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    *CLIENT_HINT.lock() = ClientHint { kind, metered, hotspot };
    *LAST_STATE.lock() = None;
}

impl ConnectionState {
    pub fn from_kind(kind: ConnectionKind) -> Self {
        Self::from_parts(kind, false, false)
    }

    pub fn from_parts(kind: ConnectionKind, metered: bool, hotspot: bool) -> Self {
        let link = match kind {
            ConnectionKind::Wired => Link::Wired,
            ConnectionKind::Wifi | ConnectionKind::Cellular => Link::Wireless,
            ConnectionKind::Unknown => Link::Unknown,
        };
        let on_mobile_data = kind == ConnectionKind::Cellular;
        ConnectionState {
            link,
            kind,
            on_wifi: kind == ConnectionKind::Wifi,
            on_mobile_data,
            metered: metered || on_mobile_data || hotspot,
            hotspot,
        }
    }

    /// True when connected over cellular data, metered Wi-Fi, or a mobile hotspot/tethered AP.
    pub fn is_metered_or_hotspot(&self) -> bool {
        self.on_mobile_data || self.metered || self.hotspot || self.kind == ConnectionKind::Cellular
    }
}

/// True when a Windows `NLM_CONNECTION_COST` bitmask indicates a metered or restricted plan.
pub fn is_nlm_cost_metered(cost: u32) -> bool {
    // Fixed (0x2), Variable (0x4), OverDataLimit (0x10000), Roaming (0x40000), ApproachingDataLimit (0x80000).
    (cost & (0x2 | 0x4 | 0x10000 | 0x40000 | 0x80000)) != 0
}

/// True when NetworkManager's `Metered` property indicates a metered connection (`1` = yes, `3` = guess yes).
pub fn is_nm_metered_state(state: u32) -> bool {
    matches!(state, 1 | 3)
}

/// Heuristic check for mobile hotspot / phone-tethered Wi-Fi SSIDs and network names.
pub fn is_hotspot_ssid_or_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    let has_tok = |needle: &str| lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == needle);
    lower.contains("iphone")
        || lower.contains("ipad")
        || lower.contains("androidap")
        || lower.contains("hotspot")
        || lower.contains("mobileap")
        || lower.contains("tether")
        || has_tok("mifi")
        || has_tok("jetpack")
        || has_tok("pixel")
        || has_tok("galaxy")
        || has_tok("oneplus")
        || has_tok("redmi")
        || has_tok("poco")
        || has_tok("rndis")
        || has_tok("bnep")
}

/// True when an IPv4 address belongs to known phone-hotspot subnets (iOS `172.20.10.*`, Android `192.168.43.*`).
pub fn is_hotspot_ipv4_prefix(octets: [u8; 4]) -> bool {
    (octets[0] == 172 && octets[1] == 20 && octets[2] == 10)
        || (octets[0] == 192 && octets[1] == 168 && octets[2] == 43)
}

/// The kind of connection in use. Looked at at most every few seconds.
pub fn link() -> Link {
    connection_state().link
}

/// Detailed network transport status (wired, Wi-Fi, cellular, metered Wi-Fi, or mobile hotspot).
pub fn connection_state() -> ConnectionState {
    if let Some((at, st)) = *LAST_STATE.lock() {
        if at.elapsed() < Duration::from_secs(4) {
            return st;
        }
    }
    let gen_before = HINT_GEN.load(std::sync::atomic::Ordering::Acquire);
    // Probe OS/COM network interfaces without holding LAST_STATE so concurrent hint updates never stall.
    let detected = detect_state();
    let mut kind = detected.kind;
    let hint = *CLIENT_HINT.lock();
    if let Some(h) = hint.kind {
        // Prefer an explicit Cellular/Wifi/Wired hint when native probing could not classify or disagrees with cellular.
        if kind == ConnectionKind::Unknown || h == ConnectionKind::Cellular {
            kind = h;
        }
    }
    let st = ConnectionState::from_parts(kind, detected.metered || hint.metered, detected.hotspot || hint.hotspot);
    if HINT_GEN.load(std::sync::atomic::Ordering::Acquire) == gen_before {
        *LAST_STATE.lock() = Some((Instant::now(), st));
    }
    st
}

#[derive(Clone, Copy, Debug)]
struct DetectedState {
    kind: ConnectionKind,
    metered: bool,
    hotspot: bool,
}

/// Classify a Unix network interface name into a connection kind.
pub fn classify_unix_interface(name: &str) -> ConnectionKind {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() || n == "lo" || n.starts_with("tun") || n.starts_with("tap") || n.starts_with("utun") || n.starts_with("wg") || n.starts_with("tailscale") || n.starts_with("docker") || n.starts_with("br-") || n.starts_with("veth") {
        return ConnectionKind::Unknown;
    }
    if n.starts_with("rmnet")
        || n.starts_with("ccmni")
        || n.starts_with("pdp")
        || n.starts_with("v4-rmnet")
        || n.starts_with("seth_w")
        || n.starts_with("wwan")
        || n.starts_with("ppp")
        || n.starts_with("cdc_mbim")
        || n.starts_with("qmi")
    {
        return ConnectionKind::Cellular;
    }
    if n.starts_with("wlan") || n.starts_with("wlp") || n.starts_with("wifi") || n.starts_with("ath") || n.starts_with("wlx") || (cfg!(target_os = "ios") && (n == "en0" || n.starts_with("ap"))) {
        return ConnectionKind::Wifi;
    }
    if n.starts_with("eth") || n.starts_with("enp") || n.starts_with("eno") || n.starts_with("ens") || n.starts_with("em") {
        return ConnectionKind::Wired;
    }
    ConnectionKind::Unknown
}

/// Classify a macOS hardware port description (`networksetup -listallhardwareports`).
pub fn port_kind(port: &str) -> ConnectionKind {
    let p = port.to_lowercase();
    if p.contains("cellular") || p.contains("wwan") || p.contains("bluetooth") {
        ConnectionKind::Cellular
    } else if p.contains("wi-fi") || p.contains("wifi") || p.contains("wlan") || p.contains("airport") {
        ConnectionKind::Wifi
    } else if p.contains("ethernet") || p.contains("lan") || p.contains("iphone") || p.contains("ipad") || p.contains("android") || p.contains("usb") || (p.contains("thunderbolt") && p.contains("eth")) {
        ConnectionKind::Wired
    } else {
        ConnectionKind::Unknown
    }
}

/// Classify a Windows network adapter using `IfType` and adapter name/description.
pub fn classify_windows_adapter(if_type: u32, desc: &str) -> ConnectionKind {
    let d = desc.to_ascii_lowercase();
    let has_word = |w: &str| d.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| tok == w);
    if d.contains("rndis") || d.contains("apple mobile device ethernet") || (d.contains("usb") && d.contains("ethernet")) {
        return ConnectionKind::Wired;
    }
    if matches!(if_type, 243 | 244)
        || d.contains("wwan")
        || d.contains("mobile broadband")
        || d.contains("cellular")
        || d.contains("iphone")
        || d.contains("android")
        || has_word("lte")
        || has_word("5g")
        || has_word("4g")
    {
        return ConnectionKind::Cellular;
    }
    if if_type == 71 || d.contains("wi-fi") || d.contains("wifi") || d.contains("wireless") || d.contains("802.11") {
        return ConnectionKind::Wifi;
    }
    if matches!(if_type, 6 | 62 | 69 | 117) {
        return ConnectionKind::Wired;
    }
    ConnectionKind::Unknown
}

/// Whether an interface name that the system gives for a hardware port is a cable.
/// macOS: the port names in `networksetup -listallhardwareports`.
pub fn port_is_wired(port: &str) -> Option<bool> {
    let p = port.to_lowercase();
    if p.contains("wi-fi") || p.contains("wifi") || p.contains("wlan") || p.contains("airport") || p.contains("bluetooth") || p.contains("iphone") || p.contains("ipad") || p.contains("bridge") || p.contains("vpn") {
        Some(false)
    } else if p.contains("ethernet") || p.contains("lan") || p.contains("thunderbolt") && p.contains("eth") {
        Some(true)
    } else {
        None
    }
}

/// `networksetup -listallhardwareports` text -> the hardware port name of `device` (`en0`).
pub fn port_of_device(listing: &str, device: &str) -> Option<String> {
    let mut port = None;
    for line in listing.lines() {
        if let Some(v) = line.strip_prefix("Hardware Port:") {
            port = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("Device:") {
            if v.trim() == device {
                return port;
            }
        }
    }
    None
}

/// `route -n get default` text -> the interface it names.
pub fn default_interface(route_output: &str) -> Option<String> {
    route_output.lines().find_map(|l| l.trim().strip_prefix("interface:").map(|v| v.trim().to_string()))
}

/// Linux: the interface of the default route, from `/proc/net/route`.
pub fn default_route_interface(table: &str) -> Option<String> {
    let mut best: Option<(u32, String)> = None;
    for line in table.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 7 || f[1] != "00000000" {
            continue;
        }
        let metric: u32 = f[6].parse().unwrap_or(u32::MAX);
        if best.as_ref().is_none_or(|(m, _)| metric < *m) {
            best = Some((metric, f[0].to_string()));
        }
    }
    best.map(|(_, i)| i)
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "ios"))]
fn active_outbound_ip() -> Option<std::net::IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    sock.local_addr().ok().map(|a| a.ip())
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "ios"))]
fn unix_interface_for_active_route() -> ConnectionKind {
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let target_ip = active_outbound_ip();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: libc fills a newly allocated linked list; freed unconditionally with freeifaddrs below.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 || ifap.is_null() {
        return ConnectionKind::Unknown;
    }
    let mut matched = ConnectionKind::Unknown;
    let mut fallback = ConnectionKind::Unknown;
    let mut cur = ifap;
    while !cur.is_null() {
        // SAFETY: `cur` is non-null inside the getifaddrs list until null terminator.
        let ifa = unsafe { &*cur };
        let up = (ifa.ifa_flags as i32 & libc::IFF_UP) != 0;
        let loopback = (ifa.ifa_flags as i32 & libc::IFF_LOOPBACK) != 0;
        if up && !loopback && !ifa.ifa_name.is_null() {
            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy();
            let k = classify_unix_interface(&name);
            if k != ConnectionKind::Unknown {
                if !ifa.ifa_addr.is_null() {
                    let family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
                    let ip = if family == libc::AF_INET {
                        let sin = unsafe { std::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in) };
                        Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr))))
                    } else if family == libc::AF_INET6 {
                        let sin6 = unsafe { std::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in6) };
                        Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)))
                    } else {
                        None
                    };
                    if let (Some(want), Some(have)) = (target_ip, ip) {
                        if want == have {
                            matched = k;
                            break;
                        }
                    }
                }
                if fallback == ConnectionKind::Unknown || matches!(k, ConnectionKind::Wired | ConnectionKind::Wifi) && fallback == ConnectionKind::Cellular {
                    fallback = k;
                }
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    if matched != ConnectionKind::Unknown { matched } else { fallback }
}

#[cfg(target_os = "linux")]
fn linux_nm_metered() -> bool {
    let Ok(conn) = zbus::blocking::Connection::system() else {
        return false;
    };
    let Ok(proxy) = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
    ) else {
        return false;
    };
    proxy.get_property::<u32>("Metered").is_ok_and(is_nm_metered_state)
}

#[cfg(target_os = "linux")]
fn detect_state() -> DetectedState {
    use std::path::Path;
    let sys = Path::new("/sys/class/net");
    let linux_kind = |name: &str| -> ConnectionKind {
        let by_name = classify_unix_interface(name);
        if by_name != ConnectionKind::Unknown {
            return by_name;
        }
        let d = sys.join(name);
        if d.join("wireless").exists() || d.join("phy80211").exists() {
            return ConnectionKind::Wifi;
        }
        if d.join("device").exists() && !d.join("bridge").exists() && std::fs::read_to_string(d.join("type")).map(|t| t.trim() == "1").unwrap_or(false) {
            return ConnectionKind::Wired;
        }
        ConnectionKind::Unknown
    };
    let route_iface = std::fs::read_to_string("/proc/net/route").ok().and_then(|t| default_route_interface(&t));
    let mut kind = ConnectionKind::Unknown;
    let mut hotspot = false;
    if let Some(name) = route_iface.as_deref() {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("bnep") || lower.starts_with("rndis") || lower.starts_with("usb") {
            hotspot = true;
        }
        let k = linux_kind(name);
        if k != ConnectionKind::Unknown {
            kind = k;
        }
    }
    if kind == ConnectionKind::Unknown {
        let from_ifaddrs = unix_interface_for_active_route();
        if from_ifaddrs != ConnectionKind::Unknown {
            kind = from_ifaddrs;
        } else {
            let any = std::fs::read_dir(sys)
                .map(|rd| rd.flatten().any(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    linux_kind(&n) == ConnectionKind::Wired && std::fs::read_to_string(e.path().join("carrier")).map(|c| c.trim() == "1").unwrap_or(false)
                }))
                .unwrap_or(false);
            if any {
                kind = ConnectionKind::Wired;
            }
        }
    }
    let metered = linux_nm_metered();
    DetectedState { kind, metered, hotspot }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn detect_state() -> DetectedState {
    let kind = unix_interface_for_active_route();
    DetectedState { kind, metered: kind == ConnectionKind::Cellular, hotspot: false }
}

#[cfg(target_os = "macos")]
fn detect_state() -> DetectedState {
    let run = |cmd: &str, args: &[&str]| std::process::Command::new(cmd).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let Some(device) = run("route", &["-n", "get", "default"]).and_then(|t| default_interface(&t)) else {
        return DetectedState { kind: ConnectionKind::Unknown, metered: false, hotspot: false };
    };
    let Some(port) = run("networksetup", &["-listallhardwareports"]).and_then(|t| port_of_device(&t, &device)) else {
        return DetectedState { kind: ConnectionKind::Unknown, metered: false, hotspot: false };
    };
    let kind = port_kind(&port);
    let mut hotspot = is_hotspot_ssid_or_name(&port);
    if kind == ConnectionKind::Wifi {
        if let Some(ssid_out) = run("networksetup", &["-getairportnetwork", &device]) {
            if let Some((_, ssid)) = ssid_out.split_once(':') {
                if is_hotspot_ssid_or_name(ssid) {
                    hotspot = true;
                }
            }
        }
    }
    DetectedState { kind, metered: hotspot || kind == ConnectionKind::Cellular, hotspot }
}

#[cfg(windows)]
fn windows_nlm_cost_and_hotspot(check_wifi_name: bool) -> (bool, bool) {
    use windows::Win32::Networking::NetworkListManager::{
        INetworkCostManager, INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows::core::Interface;

    let mut metered = false;
    let mut hotspot = false;
    // SAFETY: Standard STA/MTA COM initialization on current thread; CoUninitialize paired only when S_OK/S_FALSE returned.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let need_uninit = hr.is_ok();
        if let Ok(nlm) = CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL) {
            if let Ok(cost_mgr) = nlm.cast::<INetworkCostManager>() {
                let mut cost = 0u32;
                if cost_mgr.GetCost(&mut cost, std::ptr::null()).is_ok() {
                    metered = is_nlm_cost_metered(cost);
                }
            }
            if check_wifi_name {
                if let Ok(enum_net) = nlm.GetNetworks(NLM_ENUM_NETWORK_CONNECTED) {
                    loop {
                        let mut arr = [None; 1];
                        let mut fetched = 0u32;
                        if enum_net.Next(&mut arr, Some(&mut fetched)).is_err() || fetched == 0 {
                            break;
                        }
                        if let Some(net) = arr[0].take() {
                            if let Ok(name) = net.GetName() {
                                if is_hotspot_ssid_or_name(&name.to_string()) {
                                    hotspot = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if need_uninit {
            CoUninitialize();
        }
    }
    (metered, hotspot)
}

#[cfg(windows)]
unsafe fn ipv4_octets(addr: *const windows_sys::Win32::Networking::WinSock::SOCKADDR) -> Option<[u8; 4]> {
    if addr.is_null() {
        return None;
    }
    if unsafe { (*addr).sa_family } as u32 == windows_sys::Win32::Networking::WinSock::AF_INET as u32 {
        let sin = unsafe { std::ptr::read_unaligned(addr as *const windows_sys::Win32::Networking::WinSock::SOCKADDR_IN) };
        let b = sin.sin_addr.S_un.S_addr.to_ne_bytes();
        return Some(b);
    }
    None
}

#[cfg(windows)]
fn detect_state() -> DetectedState {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH};
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    const AF_UNSPEC: u32 = 0;
    let mut len = 16 * 1024u32;
    let mut buf: Vec<u64> = vec![0; (len as usize).div_ceil(8)];
    // SAFETY: the buffer is at least `len` bytes and 8-byte aligned; Windows fills it with a linked list that is only read while `buf` is alive.
    let (kind, mut hotspot) = unsafe {
        let mut rc = GetAdaptersAddresses(AF_UNSPEC, GAA_FLAG_INCLUDE_GATEWAYS, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut len);
        if rc == 111 {
            buf = vec![0; (len as usize).div_ceil(8)];
            rc = GetAdaptersAddresses(AF_UNSPEC, GAA_FLAG_INCLUDE_GATEWAYS, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut len);
        }
        if rc != 0 {
            return DetectedState { kind: ConnectionKind::Unknown, metered: false, hotspot: false };
        }
        let (mut wired, mut wifi, mut cellular, mut gw_hotspot) = (false, false, false, false);
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            if a.OperStatus == IfOperStatusUp && !a.FirstGatewayAddress.is_null() {
                let desc = wide_ptr_to_string(a.Description) + " " + &wide_ptr_to_string(a.FriendlyName);
                let ckind = classify_windows_adapter(a.IfType, &desc);
                match ckind {
                    ConnectionKind::Wired => wired = true,
                    ConnectionKind::Wifi => {
                        wifi = true;
                        let mut gw = a.FirstGatewayAddress;
                        while !gw.is_null() {
                            if let Some(oct) = ipv4_octets((*gw).Address.lpSockaddr) {
                                if is_hotspot_ipv4_prefix(oct) {
                                    gw_hotspot = true;
                                }
                            }
                            gw = (*gw).Next;
                        }
                    }
                    ConnectionKind::Cellular => cellular = true,
                    ConnectionKind::Unknown => {}
                }
            }
            p = a.Next;
        }
        let k = if wired {
            ConnectionKind::Wired
        } else if wifi {
            ConnectionKind::Wifi
        } else if cellular {
            ConnectionKind::Cellular
        } else {
            ConnectionKind::Unknown
        };
        (k, gw_hotspot && k == ConnectionKind::Wifi)
    };
    let (nlm_metered, nlm_hotspot) = windows_nlm_cost_and_hotspot(kind == ConnectionKind::Wifi);
    hotspot = hotspot || nlm_hotspot;
    DetectedState {
        kind,
        metered: nlm_metered || hotspot || kind == ConnectionKind::Cellular,
        hotspot,
    }
}

#[cfg(windows)]
unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "android", target_os = "ios", windows)))]
fn detect_state() -> DetectedState {
    DetectedState { kind: ConnectionKind::Unknown, metered: false, hotspot: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_NET_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

    #[test]
    fn reads_the_default_route() {
        let t = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
                 wlan0\t00000000\t0102A8C0\t0003\t0\t0\t600\t00000000\n\
                 enp3s0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\n\
                 enp3s0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\n";
        assert_eq!(default_route_interface(t).as_deref(), Some("enp3s0"), "the lowest metric wins");
        assert_eq!(default_route_interface("Iface\tDestination\n"), None);
    }

    #[test]
    fn reads_macos_ports() {
        let listing = "Hardware Port: Wi-Fi\nDevice: en0\nEthernet Address: aa\n\nHardware Port: USB 10/100/1000 LAN\nDevice: en7\nEthernet Address: bb\n\nHardware Port: Thunderbolt Bridge\nDevice: bridge0\n";
        assert_eq!(port_of_device(listing, "en7").as_deref(), Some("USB 10/100/1000 LAN"));
        assert_eq!(port_of_device(listing, "en9"), None);
        assert_eq!(port_is_wired("USB 10/100/1000 LAN"), Some(true));
        assert_eq!(port_is_wired("Ethernet"), Some(true));
        assert_eq!(port_is_wired("Wi-Fi"), Some(false));
        assert_eq!(port_is_wired("Thunderbolt Bridge"), Some(false));
        assert_eq!(port_is_wired("iPhone USB"), Some(false));
        assert_eq!(port_is_wired("Something odd"), None);
        assert_eq!(default_interface("   route to: default\ninterface: en7\n  flags: <UP>").as_deref(), Some("en7"));
    }

    #[test]
    fn answers_without_failing() {
        let _guard = TEST_NET_LOCK.lock();
        set_client_hints(None, false, false);
        let _ = link();
        assert_eq!(link(), link(), "answers are reused for a few seconds");
        let st = connection_state();
        assert_eq!(st.link, link());
    }

    #[test]
    fn classifies_cellular_wifi_and_wired_transports() {
        assert_eq!(classify_unix_interface("rmnet_data0"), ConnectionKind::Cellular);
        assert_eq!(classify_unix_interface("pdp_ip0"), ConnectionKind::Cellular);
        assert_eq!(classify_unix_interface("ccmni1"), ConnectionKind::Cellular);
        assert_eq!(classify_unix_interface("wlan0"), ConnectionKind::Wifi);
        assert_eq!(classify_unix_interface("wlp3s0"), ConnectionKind::Wifi);
        assert_eq!(classify_unix_interface("eth0"), ConnectionKind::Wired);

        assert_eq!(classify_windows_adapter(243, "Cellular"), ConnectionKind::Cellular);
        assert_eq!(classify_windows_adapter(6, "Apple Mobile Device Ethernet (iPhone)"), ConnectionKind::Wired);
        assert_eq!(classify_windows_adapter(6, "Remote NDIS based Internet Sharing Device"), ConnectionKind::Wired);
        assert_eq!(classify_windows_adapter(71, "Intel Wi-Fi 6E AX210"), ConnectionKind::Wifi);
        assert_eq!(classify_windows_adapter(6, "Realtek PCIe 2.5GbE Family Controller"), ConnectionKind::Wired);

        assert_eq!(port_kind("iPhone USB"), ConnectionKind::Wired);
        assert_eq!(port_kind("Wi-Fi"), ConnectionKind::Wifi);
        assert_eq!(port_kind("USB 10/100/1000 LAN"), ConnectionKind::Wired);
    }

    #[test]
    fn parses_malformed_routes_and_classifies_at_high_rate_without_panicking() {
        assert_eq!(default_route_interface(""), None);
        assert_eq!(default_route_interface("header\ngarbage_row_short\neth0 00000000 0 0 0 0 not_a_num 0\n"), Some("eth0".into()));
        assert_eq!(port_of_device("", "en0"), None);
        assert_eq!(default_interface("no interface line"), None);

        crate::test_strict::strict_budget_ms("network.classify_10k", 80, || {
            for i in 0..10_000 {
                let kind = classify_windows_adapter(if i % 2 == 0 { 6 } else { 71 }, "Intel Wi-Fi");
                assert_ne!(kind, ConnectionKind::Cellular);
            }
        });
    }

    #[test]
    fn detects_metered_cost_hotspot_ssids_subnets_and_client_hints() {
        assert!(!is_nlm_cost_metered(0x0));
        assert!(!is_nlm_cost_metered(0x1)); // NLM_CONNECTION_COST_UNRESTRICTED
        assert!(is_nlm_cost_metered(0x2)); // FIXED
        assert!(is_nlm_cost_metered(0x4)); // VARIABLE
        assert!(is_nlm_cost_metered(0x10000)); // OVERDATALIMIT
        assert!(is_nlm_cost_metered(0x40000)); // ROAMING
        assert!(is_nlm_cost_metered(0x80000)); // APPROACHINGDATALIMIT

        assert!(is_nm_metered_state(1));
        assert!(is_nm_metered_state(3));
        assert!(!is_nm_metered_state(0));
        assert!(!is_nm_metered_state(2));
        assert!(!is_nm_metered_state(4));

        assert!(is_hotspot_ssid_or_name("Erick's iPhone"));
        assert!(is_hotspot_ssid_or_name("Pixel 9 Hotspot"));
        assert!(is_hotspot_ssid_or_name("Galaxy S25 Ultra"));
        assert!(is_hotspot_ssid_or_name("AndroidAP_4210"));
        assert!(!is_hotspot_ssid_or_name("Home-Fiber-5G"));
        assert!(!is_hotspot_ssid_or_name("Studio_Ethernet"));

        assert!(is_hotspot_ipv4_prefix([172, 20, 10, 1]));
        assert!(is_hotspot_ipv4_prefix([192, 168, 43, 1]));
        assert!(!is_hotspot_ipv4_prefix([192, 168, 1, 1]));
        assert!(!is_hotspot_ipv4_prefix([10, 0, 0, 1]));

        let wifi_metered = ConnectionState::from_parts(ConnectionKind::Wifi, true, false);
        assert!(wifi_metered.metered);
        assert!(!wifi_metered.hotspot);
        assert!(wifi_metered.is_metered_or_hotspot());

        let wifi_hotspot = ConnectionState::from_parts(ConnectionKind::Wifi, false, true);
        assert!(wifi_hotspot.metered);
        assert!(wifi_hotspot.hotspot);
        assert!(wifi_hotspot.is_metered_or_hotspot());

        let wifi_clean = ConnectionState::from_parts(ConnectionKind::Wifi, false, false);
        assert!(!wifi_clean.is_metered_or_hotspot());

        let wired_clean = ConnectionState::from_parts(ConnectionKind::Wired, false, false);
        assert!(!wired_clean.is_metered_or_hotspot());
    }

    #[test]
    fn client_hints_never_stall_behind_probe_and_update_cached_state() {
        let _guard = TEST_NET_LOCK.lock();
        set_client_hints(None, false, false);
        let _ = connection_state();
        crate::test_strict::strict_budget_ms("network.hint_set_and_cached_read", 150, || {
            for i in 0..200 {
                set_client_hints(Some(ConnectionKind::Cellular), i % 2 == 0, false);
            }
            let st = connection_state();
            assert!(st.metered);
        });
        set_client_hints(None, false, false);
    }
}
