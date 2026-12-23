use super::*;

fn get(url: &str) -> (u16, Vec<u8>) {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    write!(s, "GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut out = Vec::new();
    // A reset after the reply has arrived is still a complete reply.
    match s.read_to_end(&mut out) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && !out.is_empty() => {}
        Err(e) => panic!("reading the reply failed: {e}"),
    }
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("missing HTTP header terminator in {} bytes: {:?}", out.len(), String::from_utf8_lossy(&out)));
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    let code = head.split(' ').nth(1).unwrap().parse().unwrap();
    (code, out[split + 4..].to_vec())
}

fn make(content: &[u8], name: &str) -> (tempdir::Dir, PathBuf) {
    let d = tempdir::Dir::new();
    let p = d.0.join(name);
    std::fs::write(&p, content).unwrap();
    (d, p)
}

mod tempdir {
    use std::path::PathBuf;
    pub struct Dir(pub PathBuf);
    impl Dir {
        pub fn new() -> Self {
            let p = std::env::temp_dir().join(format!("fast-share-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

const LOCAL: ShareOptions = ShareOptions { minutes: 5, max_downloads: 0, lan: false, internet: false };

#[test]
fn serves_only_the_shared_file_at_the_secret_address() {
    let (_d, p) = make(b"hello world", "a b.txt");
    let shares = Shares::default();
    let info = shares.start(&p, LOCAL).unwrap();
    assert_eq!(info.id.len(), 32);
    let (code, body) = get(&format!("{}a%20b.txt", info.url));
    assert_eq!((code, body.as_slice()), (200, b"hello world".as_slice()));
    // Landing page works; anything else, including traversal and a wrong token, is a 404.
    assert_eq!(get(&info.url).0, 200);
    assert_eq!(get(&format!("{}../x", info.url)).0, 404);
    assert_eq!(get(&format!("{}other.txt", info.url)).0, 404);
    let wrong = info.url.replace(&info.id, &"0".repeat(32));
    assert_eq!(get(&wrong).0, 404);
    shares.stop_all();
}

#[test]
fn download_limit_ends_the_share() {
    let (_d, p) = make(b"x", "one.bin");
    let shares = Shares::default();
    let info = shares.start(&p, ShareOptions { max_downloads: 1, ..LOCAL }).unwrap();
    assert_eq!(get(&format!("{}one.bin", info.url)).0, 200);
    std::thread::sleep(Duration::from_millis(300));
    // Over the limit the link is gone: the request is refused, cut off, or never connects.
    assert!(shares.list().iter().all(|i| i.id != info.id) || try_status(&format!("{}one.bin", info.url)) != Some(200));
}

/// The status of a request, or None when the connection could not be made, written to or read (a closing share).
fn try_status(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/')?;
    let mut s = TcpStream::connect(host).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    write!(s, "GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n").ok()?;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).split(' ').nth(1)?.parse().ok()
}

#[test]
fn folders_and_missing_files_are_refused() {
    let shares = Shares::default();
    assert!(shares.start(&std::env::temp_dir(), LOCAL).is_err());
    assert!(shares.start(Path::new("/definitely/not/here"), LOCAL).is_err());
}

#[test]
fn stopping_closes_the_link() {
    let (_d, p) = make(b"x", "s.bin");
    let shares = Shares::default();
    let info = shares.start(&p, LOCAL).unwrap();
    shares.stop(&info.id);
    std::thread::sleep(Duration::from_millis(400));
    let host = info.url.strip_prefix("http://").unwrap().split('/').next().unwrap().to_string();
    assert!(TcpStream::connect(host).is_err());
}

#[test]
fn finds_the_public_address_in_tunnel_output() {
    let l = "2026-11-12T01:00:00Z INF |  https://random-words-here.trycloudflare.com                                     |";
    assert_eq!(find_tunnel_url(l).as_deref(), Some("https://random-words-here.trycloudflare.com"));
    assert_eq!(find_tunnel_url("INF Requesting new quick Tunnel on trycloudflare.com..."), None);
    assert_eq!(find_tunnel_url("see https://developers.cloudflare.com/docs"), None);
    assert_eq!(find_tunnel_url("https://.trycloudflare.com"), None);
}

#[cfg(unix)]
#[test]
fn a_tunnel_that_prints_an_address_is_used() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, _f) = make(b"x", "t.txt");
    let script = dir.0.join("fake-tunnel");
    std::fs::write(&script, "#!/bin/sh\necho 'INF https://fake-one.trycloudflare.com' >&2\nsleep 30\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (mut child, url) = open_tunnel(script.to_str().unwrap(), 1234, Duration::from_secs(5)).unwrap();
    assert_eq!(url, "https://fake-one.trycloudflare.com");
    assert!(child.try_wait().unwrap().is_none(), "still running");
    let _ = child.kill();
    // One that never prints an address gives up with a message instead of hanging.
    std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
    let err = open_tunnel(script.to_str().unwrap(), 1234, Duration::from_millis(400)).unwrap_err();
    assert!(err.contains("did not come up"));
}

#[test]
fn names_are_safe_in_headers() {
    assert_eq!(header_name("a\"b\r\nc/é.txt"), "a_b__c__.txt");
    assert_eq!(pct("a b.txt"), "a%20b.txt");
}
