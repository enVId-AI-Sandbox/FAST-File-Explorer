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
}

static CLIENT_HINT: parking_lot::Mutex<Option<ConnectionKind>> = parking_lot::Mutex::new(None);
static LAST_STATE: parking_lot::Mutex<Option<(Instant, ConnectionState)>> = parking_lot::Mutex::new(None);

/// Allow the WebView host (e.g. Android Chromium NetworkInformation) to pass a transport hint when
/// OS socket inspection is unavailable or sandboxed.
pub fn set_client_hint(kind: Option<ConnectionKind>) {
    *CLIENT_HINT.lock() = kind;
    *LAST_STATE.lock() = None;
}

impl ConnectionState {
    pub fn from_kind(kind: ConnectionKind) -> Self {
        let link = match kind {
            ConnectionKind::Wired => Link::Wired,
            ConnectionKind::Wifi | ConnectionKind::Cellular => Link::Wireless,
            ConnectionKind::Unknown => Link::Unknown,
        };
        ConnectionState {
            link,
            kind,
            on_wifi: kind == ConnectionKind::Wifi,
            on_mobile_data: kind == ConnectionKind::Cellular,
        }
    }
}

/// The kind of connection in use. Looked at at most every few seconds.
pub fn link() -> Link {
    connection_state().link
}

/// Detailed network transport status (wired, Wi-Fi, or cellular mobile data).
pub fn connection_state() -> ConnectionState {
    let mut last = LAST_STATE.lock();
    if let Some((at, st)) = *last {
        if at.elapsed() < Duration::from_secs(4) {
            return st;
        }
    }
    let mut kind = detect_kind();
    let hint = *CLIENT_HINT.lock();
    if let Some(h) = hint {
        // Prefer an explicit Cellular/Wifi/Wired hint when native probing could not classify or disagrees with cellular.
        if kind == ConnectionKind::Unknown || h == ConnectionKind::Cellular {
            kind = h;
        }
    }
    let st = ConnectionState::from_kind(kind);
    *last = Some((Instant::now(), st));
    st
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
fn detect_kind() -> ConnectionKind {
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
    if let Some(name) = std::fs::read_to_string("/proc/net/route").ok().and_then(|t| default_route_interface(&t)) {
        let k = linux_kind(&name);
        if k != ConnectionKind::Unknown {
            return k;
        }
    }
    let from_ifaddrs = unix_interface_for_active_route();
    if from_ifaddrs != ConnectionKind::Unknown {
        return from_ifaddrs;
    }
    let any = std::fs::read_dir(sys)
        .map(|rd| rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            linux_kind(&n) == ConnectionKind::Wired && std::fs::read_to_string(e.path().join("carrier")).map(|c| c.trim() == "1").unwrap_or(false)
        }))
        .unwrap_or(false);
    if any { ConnectionKind::Wired } else { ConnectionKind::Unknown }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn detect_kind() -> ConnectionKind {
    unix_interface_for_active_route()
}

#[cfg(target_os = "macos")]
fn detect_kind() -> ConnectionKind {
    let run = |cmd: &str, args: &[&str]| std::process::Command::new(cmd).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let Some(device) = run("route", &["-n", "get", "default"]).and_then(|t| default_interface(&t)) else { return ConnectionKind::Unknown };
    let Some(port) = run("networksetup", &["-listallhardwareports"]).and_then(|t| port_of_device(&t, &device)) else { return ConnectionKind::Unknown };
    port_kind(&port)
}

#[cfg(windows)]
fn detect_kind() -> ConnectionKind {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH};
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    const AF_UNSPEC: u32 = 0;
    let mut len = 16 * 1024u32;
    let mut buf: Vec<u64> = vec![0; (len as usize).div_ceil(8)];
    // SAFETY: the buffer is at least `len` bytes and 8-byte aligned; Windows fills it with a linked list that is only read while `buf` is alive.
    unsafe {
        let mut rc = GetAdaptersAddresses(AF_UNSPEC, GAA_FLAG_INCLUDE_GATEWAYS, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut len);
        if rc == 111 {
            buf = vec![0; (len as usize).div_ceil(8)];
            rc = GetAdaptersAddresses(AF_UNSPEC, GAA_FLAG_INCLUDE_GATEWAYS, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut len);
        }
        if rc != 0 {
            return ConnectionKind::Unknown;
        }
        let (mut wired, mut wifi, mut cellular) = (false, false, false);
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            if a.OperStatus == IfOperStatusUp && !a.FirstGatewayAddress.is_null() {
                let desc = wide_ptr_to_string(a.Description) + " " + &wide_ptr_to_string(a.FriendlyName);
                match classify_windows_adapter(a.IfType, &desc) {
                    ConnectionKind::Wired => wired = true,
                    ConnectionKind::Wifi => wifi = true,
                    ConnectionKind::Cellular => cellular = true,
                    ConnectionKind::Unknown => {}
                }
            }
            p = a.Next;
        }
        if wired {
            ConnectionKind::Wired
        } else if wifi {
            ConnectionKind::Wifi
        } else if cellular {
            ConnectionKind::Cellular
        } else {
            ConnectionKind::Unknown
        }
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
fn detect_kind() -> ConnectionKind {
    ConnectionKind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
