//! Phones, cameras, players and other devices that are plugged in but are not drives.
//!
//! Drives (USB sticks, cards, discs) are listed by [`crate::drives`]. This is for the rest:
//! what Explorer calls "portable devices", what Finder keeps out of sight, and what Linux
//! file managers show as a phone you can open. Each platform finds them its own way:
//!
//! * Linux reads `/sys/bus/usb/devices` and the GVFS mounts (`mtp:`, `gphoto2:`, `afc:`), and
//!   can mount a phone through `gio mount`.
//! * macOS asks `system_profiler SPUSBDataType`.
//! * Windows walks the "This PC" shell folder for items that are not file-system folders.
//!
//! Where the app can open the device's files itself, `path` is set. Otherwise `open` names
//! what the system's own tool should be asked to open.

use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "linux", test))]
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    Phone,
    Camera,
    Printer,
    Audio,
    Input,
    Bluetooth,
    Other,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Stable while the device stays connected.
    pub id: String,
    pub name: String,
    pub maker: String,
    pub kind: DeviceKind,
    /// A folder the app can browse itself (a phone mounted through GVFS, say).
    pub path: Option<String>,
    /// True when the device can be mounted on request, after which `path` appears.
    pub connectable: bool,
    /// What the system's own tool opens it with, when the app cannot browse it:
    /// a shell location on Windows, an application name on macOS.
    pub open: Option<String>,
    /// What the person may need to do, e.g. unlock the phone.
    pub note: String,
}

const PHONE_WORDS: &[&str] = &[
    "android", "pixel", "galaxy", "iphone", "ipad", "ipod", "xiaomi", "redmi", "poco", "oneplus", "oppo", "vivo",
    "realme", "huawei", "honor", "motorola", "moto ", "nokia", "sony xperia", "xperia", "lg-", "nothing phone",
    "samsung", "kindle", "fire tablet", "tablet", "phone",
];
const CAMERA_WORDS: &[&str] = &["camera", "canon", "nikon", "gopro", "fujifilm", "olympus", "panasonic lumix", "eos", "dslr", "webcam"];

#[cfg(any(target_os = "linux", target_os = "macos", test))]
const UNLOCK: &str = "Unlock the phone and choose \"File transfer\" in its USB notification.";

fn has_word(name: &str, words: &[&str]) -> bool {
    let n = name.to_lowercase();
    words.iter().any(|w| n.contains(w))
}

/// Guess what a device with this name is.
pub fn kind_from_name(name: &str) -> Option<DeviceKind> {
    if has_word(name, CAMERA_WORDS) {
        Some(DeviceKind::Camera)
    } else if has_word(name, PHONE_WORDS) {
        Some(DeviceKind::Phone)
    } else {
        None
    }
}

/// Whether to include devices that are neither phones nor cameras (printers, keyboards,
/// receivers...). Phones and cameras are always listed.
pub fn is_main(kind: DeviceKind) -> bool {
    matches!(kind, DeviceKind::Phone | DeviceKind::Camera)
}

pub fn list_devices(show_other: bool) -> Vec<Device> {
    let mut all = list_all();
    all.retain(|d| show_other || is_main(d.kind));
    all.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    all
}

/// Feeds what is connected into `h`, cheaply, so a change can be noticed.
pub fn signature(h: &mut impl std::hash::Hasher) {
    #[allow(unused_imports)] // not every system hashes through it
    use std::hash::Hash;
    #[cfg(target_os = "macos")]
    {
        // Far cheaper than system_profiler; the full listing is only built when this moves.
        if let Ok(o) = std::process::Command::new("ioreg").args(["-p", "IOUSB", "-w0"]).output() {
            o.stdout.hash(h);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut ids: Vec<String> = std::fs::read_dir(usb_root())
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        ids.sort();
        ids.hash(h);
        // A phone being mounted or unmounted through GVFS changes the device, not the USB bus.
        let mut mounts: Vec<String> = gvfs_dir()
            .and_then(|d| std::fs::read_dir(d).ok())
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        mounts.sort();
        mounts.hash(h);
    }
    #[cfg(windows)]
    {
        // Only the USB bus, not the shell's whole "This PC" listing: that walk is slow, and
        // anything it alone would notice is picked up by the periodic full refresh.
        let mut keys: Vec<String> = crate::remote::mtp::found_devices().into_iter().map(|f| f.key).collect();
        keys.sort();
        keys.hash(h);
    }
    let _ = h;
}

#[cfg(target_os = "linux")]
fn list_all() -> Vec<Device> {
    let usb = parse_usb(&usb_root());
    let mounts = gvfs_dir().map(|d| gvfs_mounts(&d)).unwrap_or_default();
    let roots = gio_roots();
    build_linux(&usb, &mounts, &roots)
}

/// Which of Windows' own entries for devices (`(name, shell path)`) is the same phone as each
/// MTP device found. By serial number, then by USB vendor and product ids, then, when exactly
/// as many are left over on both sides, one to one. An entry that matches nothing stays on its
/// own and opens in File Explorer.
#[cfg(any(windows, test))]
pub fn pair_with_shell(found: &[crate::remote::mtp::Found], shell: &[(String, String)]) -> Vec<Option<usize>> {
    let mut taken = vec![false; shell.len()];
    let mut out: Vec<Option<usize>> = vec![None; found.len()];
    let lower: Vec<String> = shell.iter().map(|(_, p)| p.to_lowercase()).collect();
    let claim = |out: &mut Vec<Option<usize>>, taken: &mut Vec<bool>, test: &dyn Fn(&crate::remote::mtp::Found, &str, &str) -> bool| {
        for (fi, f) in found.iter().enumerate() {
            if out[fi].is_some() {
                continue;
            }
            if let Some(si) = (0..shell.len()).find(|&si| !taken[si] && test(f, &lower[si], &shell[si].0)) {
                taken[si] = true;
                out[fi] = Some(si);
            }
        }
    };
    claim(&mut out, &mut taken, &|f, parsing, _| !f.serial.is_empty() && parsing.contains(&f.serial.to_lowercase()));
    claim(&mut out, &mut taken, &|f, parsing, _| parsing.contains(&format!("vid_{:04x}&pid_{:04x}", f.vendor_id, f.product_id)));
    claim(&mut out, &mut taken, &|f, _, name| name.eq_ignore_ascii_case(&f.name));
    let left_found: Vec<usize> = (0..found.len()).filter(|&i| out[i].is_none()).collect();
    let left_shell: Vec<usize> = (0..shell.len()).filter(|&i| !taken[i]).collect();
    if left_found.len() == left_shell.len() {
        for (f, s) in left_found.into_iter().zip(left_shell) {
            out[f] = Some(s);
        }
    }
    out
}

/// Phones the app can browse itself (over MTP) get their address; the helper app stays as a
/// fallback in `open`. A phone the system listing missed is added.
#[cfg(any(target_os = "macos", test))]
pub fn attach_mtp(devices: &mut Vec<Device>, found: &[crate::remote::mtp::Found]) {
    for f in found {
        let serial = f.serial.to_lowercase();
        let at = devices.iter().position(|d| {
            d.path.is_none() && matches!(d.kind, DeviceKind::Phone | DeviceKind::Camera) && ((!serial.is_empty() && d.id.to_lowercase().ends_with(&format!(":{serial}"))) || d.name.eq_ignore_ascii_case(&f.name))
        });
        let path = Some(format!("mtp://{}/", f.key));
        let note = "Unlock the phone and choose File transfer if it looks empty.".to_string();
        match at {
            Some(i) => {
                devices[i].path = path;
                devices[i].note = note;
            }
            None => devices.push(Device {
                id: format!("mtp:{}", f.key),
                name: f.name.clone(),
                maker: f.maker.clone(),
                kind: kind_from_name(&format!("{} {}", f.maker, f.name)).filter(|k| *k == DeviceKind::Camera).unwrap_or(DeviceKind::Phone),
                path,
                connectable: false,
                open: None,
                note,
            }),
        }
    }
}

#[cfg(target_os = "macos")]
fn list_all() -> Vec<Device> {
    let json = std::process::Command::new("system_profiler")
        .args(["SPUSBDataType", "-json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut devices = parse_system_profiler(&json, |app| std::path::Path::new("/Applications").join(format!("{app}.app")).exists());
    attach_mtp(&mut devices, &crate::remote::mtp::found_devices());
    devices
}

#[cfg(windows)]
fn list_all() -> Vec<Device> {
    win::list()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn list_all() -> Vec<Device> {
    Vec::new()
}

// ---------------------------------------------------------------------------
// Linux
// ---------------------------------------------------------------------------

/// One USB device as the kernel describes it.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usb {
    pub id: String,
    pub vendor_id: String,
    pub product_id: String,
    pub maker: String,
    pub product: String,
    pub serial: String,
    pub device_class: u8,
    /// `(class, interface name)` for each interface.
    pub interfaces: Vec<(u8, String)>,
}

#[cfg(any(target_os = "linux", test))]
fn read_attr(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).map(|s| s.trim().to_string()).unwrap_or_default()
}

#[cfg(any(target_os = "linux", test))]
fn hex_attr(dir: &Path, name: &str) -> u8 {
    u8::from_str_radix(&read_attr(dir, name), 16).unwrap_or(0)
}

/// Read the devices under a sysfs USB directory (`/sys/bus/usb/devices`).
#[cfg(any(target_os = "linux", test))]
pub fn parse_usb(root: &Path) -> Vec<Usb> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let mut out = Vec::new();
    for name in &names {
        // Interfaces are "1-2:1.0"; root hubs are "usb1". Neither is a device of its own.
        if name.contains(':') || name.starts_with("usb") {
            continue;
        }
        let dir = root.join(name);
        let mut interfaces = Vec::new();
        for n in &names {
            if let Some(rest) = n.strip_prefix(name.as_str()) {
                if rest.starts_with(':') {
                    let d = root.join(n);
                    interfaces.push((hex_attr(&d, "bInterfaceClass"), read_attr(&d, "interface")));
                }
            }
        }
        interfaces.sort();
        out.push(Usb {
            id: name.clone(),
            vendor_id: read_attr(&dir, "idVendor"),
            product_id: read_attr(&dir, "idProduct"),
            maker: read_attr(&dir, "manufacturer"),
            product: read_attr(&dir, "product"),
            serial: read_attr(&dir, "serial"),
            device_class: hex_attr(&dir, "bDeviceClass"),
            interfaces,
        });
    }
    out
}

/// What kind of thing a USB device is, or `None` for what is not worth listing (hubs, and mass
/// storage, which is listed as a drive once mounted).
#[cfg(any(target_os = "linux", test))]
pub fn classify_usb(u: &Usb) -> Option<DeviceKind> {
    let classes: Vec<u8> = std::iter::once(u.device_class).chain(u.interfaces.iter().map(|i| i.0)).collect();
    let has = |c: u8| classes.contains(&c);
    if has(0x08) {
        return None;
    }
    if classes.iter().all(|&c| c == 0x09 || c == 0) && has(0x09) {
        return None;
    }
    let name = format!("{} {}", u.maker, u.product);
    let mtp = u.interfaces.iter().any(|(_, n)| n.to_lowercase().contains("mtp") || n.to_lowercase().contains("android") || n.to_lowercase().contains("adb"));
    if has(0x06) || mtp {
        return Some(kind_from_name(&name).filter(|k| *k == DeviceKind::Camera).unwrap_or(DeviceKind::Phone));
    }
    if let Some(k) = kind_from_name(&name) {
        return Some(k);
    }
    if u.vendor_id == "05ac" && u.interfaces.iter().any(|i| i.0 == 0xff) {
        return Some(DeviceKind::Phone); // Apple's device interface (iPhone, iPad)
    }
    Some(if has(0x07) {
        DeviceKind::Printer
    } else if has(0x01) {
        DeviceKind::Audio
    } else if has(0x03) {
        DeviceKind::Input
    } else if has(0xe0) {
        DeviceKind::Bluetooth
    } else if has(0x0e) {
        DeviceKind::Camera
    } else {
        DeviceKind::Other
    })
}

/// A GVFS mount of a device: `mtp:host=Name_1234` is `("mtp", "Name_1234", path)`.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq)]
pub struct Mounted {
    pub scheme: String,
    pub host: String,
    pub path: String,
}

/// Where the kernel lists USB devices. `FAST_EXPLORER_USB_ROOT` points it at a made-up tree for tests.
#[cfg(target_os = "linux")]
fn usb_root() -> std::path::PathBuf {
    std::env::var_os("FAST_EXPLORER_USB_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|| "/sys/bus/usb/devices".into())
}

#[cfg(target_os = "linux")]
fn gvfs_dir() -> Option<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("FAST_EXPLORER_GVFS_DIR") {
        return Some(std::path::PathBuf::from(d));
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).or_else(|| {
        let uid = unsafe { libc::getuid() };
        Some(std::path::PathBuf::from(format!("/run/user/{uid}")))
    })?;
    let d = base.join("gvfs");
    d.is_dir().then_some(d)
}

/// The devices GVFS has mounted in `dir` (`$XDG_RUNTIME_DIR/gvfs`).
#[cfg(any(target_os = "linux", test))]
pub fn gvfs_mounts(dir: &Path) -> Vec<Mounted> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (scheme, rest) = name.split_once(':')?;
            if !matches!(scheme, "mtp" | "gphoto2" | "afc") {
                return None;
            }
            let host = rest.split(',').find_map(|p| p.strip_prefix("host="))?;
            Some(Mounted { scheme: scheme.into(), host: percent_decode(host), path: e.path().to_string_lossy().into_owned() })
        })
        .collect()
}

#[cfg(any(target_os = "linux", test))]
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Devices GVFS knows about but has not mounted, from `gio mount -li` (`activation_root=mtp://host/`).
#[cfg(any(target_os = "linux", test))]
pub fn parse_gio_roots(output: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(url) = line.strip_prefix("activation_root=") else { continue };
        let Some((scheme, rest)) = url.split_once("://") else { continue };
        if !matches!(scheme, "mtp" | "gphoto2" | "afc") {
            continue;
        }
        let host = percent_decode(rest.trim_end_matches('/'));
        if !host.is_empty() && !out.iter().any(|(s, h)| s == scheme && *h == host) {
            out.push((scheme.to_string(), host));
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn gio_roots() -> Vec<(String, String)> {
    std::process::Command::new("gio")
        .args(["mount", "-li"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_gio_roots(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

#[cfg(any(target_os = "linux", test))]
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// Whether a GVFS host name (`SAMSUNG_SAMSUNG_Android_RF8M1234`) belongs to this USB device:
/// by serial number when there is one, otherwise by maker and product name.
#[cfg(any(target_os = "linux", test))]
pub fn host_matches(host: &str, u: &Usb) -> bool {
    let h = norm(host);
    let serial = norm(&u.serial);
    if serial.len() >= 4 {
        return h.contains(&serial);
    }
    let product = norm(&u.product);
    !product.is_empty() && h.contains(&product) && (norm(&u.maker).is_empty() || h.contains(&norm(&u.maker)))
}

#[cfg(any(target_os = "linux", test))]
pub fn build_linux(usb: &[Usb], mounts: &[Mounted], roots: &[(String, String)]) -> Vec<Device> {
    let mut out = Vec::new();
    for u in usb {
        let Some(kind) = classify_usb(u) else { continue };
        let mounted = mounts.iter().find(|m| host_matches(&m.host, u));
        let root = roots.iter().find(|(_, h)| host_matches(h, u));
        let name = if !u.product.is_empty() {
            u.product.clone()
        } else if !u.maker.is_empty() {
            u.maker.clone()
        } else {
            format!("USB device {}:{}", u.vendor_id, u.product_id)
        };
        let phone_like = matches!(kind, DeviceKind::Phone | DeviceKind::Camera);
        let note = match (mounted.is_some(), root.is_some(), phone_like) {
            (true, ..) => String::new(),
            (false, true, _) => UNLOCK.to_string(),
            (false, false, true) => format!("{UNLOCK} File access needs gvfs (gvfs-mtp / gvfs-gphoto2) to be installed."),
            _ => String::new(),
        };
        out.push(Device {
            id: format!("usb:{}", u.id),
            name,
            maker: u.maker.clone(),
            kind,
            path: mounted.map(|m| m.path.clone()),
            connectable: mounted.is_none() && root.is_some(),
            open: None,
            note,
        });
    }
    out
}

/// Mount a device GVFS knows about and return the folder it appears at.
#[cfg(target_os = "linux")]
pub fn connect(id: &str) -> crate::error::Result<Option<String>> {
    use crate::error::CoreError;
    let usb = parse_usb(&usb_root());
    let u = usb.iter().find(|u| format!("usb:{}", u.id) == id).ok_or_else(|| CoreError::Invalid("That device is no longer connected.".into()))?;
    let roots = gio_roots();
    let (scheme, host) = roots.iter().find(|(_, h)| host_matches(h, u)).ok_or_else(|| CoreError::Invalid("The system does not offer this device for opening. Unlock it and allow file transfer, then try again.".into()))?;
    let out = std::process::Command::new("gio")
        .args(["mount", &format!("{scheme}://{host}/")])
        .output()
        .map_err(|e| CoreError::Invalid(format!("could not run gio: {e}")))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CoreError::Invalid(if msg.is_empty() { "The device would not open. Unlock it and choose File transfer.".into() } else { msg }));
    }
    for _ in 0..20 {
        if let Some(d) = gvfs_dir() {
            if let Some(m) = gvfs_mounts(&d).into_iter().find(|m| host_matches(&m.host, u)) {
                return Ok(Some(m.path));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// macOS
// ---------------------------------------------------------------------------

/// Devices out of `system_profiler SPUSBDataType -json`. `has_app` says whether an
/// application (by name) is installed, to pick the tool that can open a phone.
#[cfg(any(target_os = "macos", test))]
pub fn parse_system_profiler(json: &str, has_app: impl Fn(&str) -> bool) -> Vec<Device> {
    use serde_json::Value;
    fn walk(v: &Value, out: &mut Vec<Value>) {
        if let Some(items) = v.get("_items").and_then(|i| i.as_array()) {
            for it in items {
                out.push(it.clone());
                walk(it, out);
            }
        }
    }
    let Ok(root) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let mut items = Vec::new();
    for bus in root.get("SPUSBDataType").and_then(|b| b.as_array()).into_iter().flatten() {
        walk(bus, &mut items);
    }
    let text = |it: &Value, k: &str| it.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut out = Vec::new();
    for it in items {
        let name = text(&it, "_name");
        // Drives are listed as drives; hubs are plumbing.
        if name.is_empty() || it.get("Media").is_some() || name.to_lowercase().contains("hub") {
            continue;
        }
        let maker = text(&it, "manufacturer");
        let vendor = text(&it, "vendor_id");
        let kind = if vendor.contains("apple_vendor_id") && (name.contains("iPhone") || name.contains("iPad") || name.contains("iPod")) {
            DeviceKind::Phone
        } else if let Some(k) = kind_from_name(&format!("{maker} {name}")) {
            k
        } else {
            let n = name.to_lowercase();
            if n.contains("keyboard") || n.contains("mouse") || n.contains("trackpad") || n.contains("receiver") {
                DeviceKind::Input
            } else if n.contains("printer") {
                DeviceKind::Printer
            } else if n.contains("audio") || n.contains("headset") || n.contains("microphone") {
                DeviceKind::Audio
            } else if n.contains("bluetooth") {
                DeviceKind::Bluetooth
            } else {
                DeviceKind::Other
            }
        };
        let apple = name.contains("iPhone") || name.contains("iPad") || name.contains("iPod");
        let (open, note) = match kind {
            DeviceKind::Phone if apple => (
                has_app("Image Capture").then(|| "Image Capture".to_string()),
                "Unlock it and tap Trust. Photos open in Image Capture; Finder does not show an iPhone's files as a folder.".to_string(),
            ),
            DeviceKind::Phone => {
                let tool = ["Android File Transfer", "OpenMTP"].into_iter().find(|a| has_app(a)).map(String::from);
                let note = if tool.is_some() { UNLOCK.to_string() } else { format!("{UNLOCK} macOS has no built-in way to browse an Android phone; install Android File Transfer or OpenMTP.") };
                (tool, note)
            }
            DeviceKind::Camera => (has_app("Image Capture").then(|| "Image Capture".to_string()), String::new()),
            _ => (None, String::new()),
        };
        let serial = text(&it, "serial_num");
        let loc = text(&it, "location_id");
        out.push(Device {
            id: format!("usb:{}:{}", if loc.is_empty() { &name } else { &loc }, serial),
            name,
            maker,
            kind,
            path: None,
            connectable: false,
            open,
            note,
        });
    }
    out
}

/// Ask macOS to open a device in `app` (see [`Device::open`]).
#[cfg(target_os = "macos")]
pub fn open_in_system(open: &str) -> crate::error::Result<()> {
    std::process::Command::new("open")
        .args(["-a", open])
        .spawn()
        .map(|_| ())
        .map_err(|e| crate::error::CoreError::Invalid(format!("could not open {open}: {e}")))
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use super::{kind_from_name, Device, DeviceKind};
    use windows::core::PWSTR;
    use windows::Win32::System::SystemServices::SFGAO_FILESYSTEM;
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_ComputerFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem, KF_FLAG_DEFAULT,
        SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
    };

    fn name_of(item: &IShellItem, kind: SIGDN) -> String {
        unsafe {
            match item.GetDisplayName(kind) {
                Ok(p) => {
                    let s = PWSTR(p.0).to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                }
                Err(_) => String::new(),
            }
        }
    }

    /// Portable devices (phones, cameras, players), browsed inside the app through Windows
    /// Portable Devices. The same devices as the shell shows in "This PC" (not file-system
    /// folders, shell path naming a device) are kept as a fallback for File Explorer, and
    /// any the portable-device list misses (Phone Link, say) are listed with only that.
    pub fn list() -> Vec<Device> {
        // The shell part joins a COM apartment of its own, so it gets its own thread.
        let shell = std::thread::scope(|s| s.spawn(shell_items).join().unwrap_or_default());
        let found = crate::remote::mtp::found_devices();
        let pairs = super::pair_with_shell(&found, &shell);
        let mut out = Vec::new();
        let mut used = vec![false; shell.len()];
        for (f, at) in found.into_iter().zip(pairs) {
            if let Some(i) = at {
                used[i] = true;
            }
            // Windows' own name for the phone ("Chau's S24+") is nicer than the USB one.
            let name = at.map(|i| shell[i].0.clone()).unwrap_or_else(|| f.name.clone());
            out.push(Device {
                id: f.key.clone(),
                kind: kind_from_name(&format!("{name} {} {}", f.maker, f.name)).unwrap_or(DeviceKind::Phone),
                name,
                maker: f.maker,
                path: Some(format!("mtp://{}/", f.key)),
                connectable: false,
                open: at.map(|i| shell[i].1.clone()),
                note: "Unlock the phone and choose File transfer if it looks empty.".into(),
            });
        }
        for (i, (name, parsing)) in shell.into_iter().enumerate() {
            if used[i] {
                continue;
            }
            out.push(Device {
                id: parsing.clone(),
                kind: kind_from_name(&name).unwrap_or(DeviceKind::Phone),
                name,
                maker: String::new(),
                path: None,
                connectable: false,
                open: Some(parsing),
                note: "Opens in File Explorer. Unlock the phone and choose File transfer if it looks empty.".into(),
            });
        }
        out
    }

    /// `(display name, shell parsing name)` of the device items in "This PC".
    fn shell_items() -> Vec<(String, String)> {
        let mut out = Vec::new();
        unsafe {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let computer: windows::core::Result<IShellItem> = SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None);
            if let Ok(computer) = computer {
                if let Ok(en) = computer.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                    loop {
                        let mut slot: [Option<IShellItem>; 1] = [None];
                        let mut got = 0u32;
                        if en.Next(&mut slot, Some(&mut got)).is_err() || got == 0 {
                            break;
                        }
                        let Some(item) = slot[0].take() else { break };
                        // Drives and folders are listed by the drives code.
                        if item.GetAttributes(SFGAO_FILESYSTEM).map(|a| a.0 != 0).unwrap_or(false) {
                            continue;
                        }
                        let parsing = name_of(&item, SIGDN_DESKTOPABSOLUTEPARSING);
                        let lower = parsing.to_lowercase();
                        let device = lower.contains("\\\\?\\") || lower.contains("usb#") || lower.contains("wpdbusenum") || lower.contains("{6ac27878-a6fa-4155-ba85-f98f491d4f33}");
                        let name = name_of(&item, SIGDN_NORMALDISPLAY);
                        if device && !name.is_empty() {
                            out.push((name, parsing));
                        }
                    }
                }
            }
            if started {
                CoUninitialize();
            }
        }
        out
    }

    /// Open a shell location (as `Device::open` gives it) in File Explorer.
    pub fn open(target: &str) -> crate::error::Result<()> {
        std::process::Command::new("explorer.exe")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| crate::error::CoreError::Invalid(format!("could not open File Explorer: {e}")))
    }
}

#[cfg(windows)]
pub use win::open as open_in_system;

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/devices.rs"]
mod tests;
