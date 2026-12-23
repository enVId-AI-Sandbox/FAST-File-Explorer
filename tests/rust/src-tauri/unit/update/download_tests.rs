use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

#[derive(Clone, Copy, PartialEq)]
enum Server {
    Parts,
    /// Always sends the whole file, whatever is asked.
    Whole,
    /// Cuts the first few requests for a later part off halfway.
    Breaks,
}

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

/// A small file server on this computer; returns its address and how many connections it has seen.
fn serve(body: Vec<u8>, mode: Server) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/file.bin", listener.local_addr().unwrap());
    let seen = Arc::new(AtomicUsize::new(0));
    let (count, body) = (seen.clone(), Arc::new(body));
    std::thread::spawn(move || {
        let cut = Arc::new(AtomicUsize::new(0));
        for conn in listener.incoming().flatten() {
            count.fetch_add(1, Ordering::Relaxed);
            let (body, cut) = (body.clone(), cut.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                let mut range = None;
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (a, b) = r.trim().split_once('-').unwrap();
                        range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                    }
                }
                let mut out = conn;
                let total = body.len();
                let (status, a, b) = match (mode, range) {
                    (Server::Whole, _) | (_, None) => ("200 OK", 0, total - 1),
                    (_, Some((a, b))) => ("206 Partial Content", a, b.min(total - 1)),
                };
                let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", b - a + 1);
                if status.starts_with("206") {
                    head += &format!("Content-Range: bytes {a}-{b}/{total}\r\n");
                }
                let _ = out.write_all(format!("{head}\r\n").as_bytes());
                let mut end = b + 1;
                if mode == Server::Breaks && status.starts_with("206") && a > 0 && cut.fetch_add(1, Ordering::Relaxed) < 4 {
                    end = a + (b - a) / 2;
                }
                let _ = out.write_all(&body[a..end]);
            });
        }
    });
    (addr, seen)
}

fn fetch(url: &str, size: u64, cancel: &AtomicBool) -> (Result<u64, String>, PathBuf) {
    let dir = tempfile::tempdir().unwrap().keep();
    let dest = dir.join("out.bin");
    let calls = AtomicUsize::new(0);
    let progress = |_: u64, _: u64| {
        calls.fetch_add(1, Ordering::Relaxed);
    };
    (http::download(url, "", "application/octet-stream", &dest, size, cancel, &progress), dest)
}

#[test]
fn parts_are_split_without_gaps_or_overlap() {
    for size in [1u64, 2, 7, 1000, (10 << 20) + 3] {
        for n in 1..=8 {
            let parts = http::split(size, n);
            assert_eq!(parts.first().unwrap().0, 0);
            assert_eq!(parts.last().unwrap().1, size - 1);
            assert!(parts.windows(2).all(|w| w[0].1 + 1 == w[1].0), "{size} in {n}: {parts:?}");
        }
    }
    assert_eq!(http::streams_for(100), 1);
    assert_eq!(http::streams_for(6 << 20), 3);
    assert_eq!(http::streams_for(500 << 20), 8);
}

#[test]
fn a_big_file_arrives_whole_over_several_connections() {
    let body = data(9 << 20);
    let (url, seen) = serve(body.clone(), Server::Parts);
    let (r, dest) = fetch(&url, body.len() as u64, &AtomicBool::new(false));
    assert_eq!(r.unwrap(), body.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(seen.load(Ordering::Relaxed) >= 4, "{} connections", seen.load(Ordering::Relaxed));
}

#[test]
fn a_server_that_ignores_parts_is_still_fine() {
    let body = data(5 << 20);
    let (url, _) = serve(body.clone(), Server::Whole);
    let (r, dest) = fetch(&url, body.len() as u64, &AtomicBool::new(false));
    assert_eq!(r.unwrap(), body.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[test]
fn a_wrong_size_in_the_listing_does_not_matter() {
    let body = data(5 << 20);
    let (url, _) = serve(body.clone(), Server::Parts);
    // The listing said 8 MB; the file is 5.
    let (r, dest) = fetch(&url, 8 << 20, &AtomicBool::new(false));
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[test]
fn a_connection_that_breaks_is_picked_up_where_it_stopped() {
    let body = data(9 << 20);
    let (url, _) = serve(body.clone(), Server::Breaks);
    let (r, dest) = fetch(&url, body.len() as u64, &AtomicBool::new(false));
    assert_eq!(r.unwrap(), body.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), body, "every byte is where it belongs");
}

#[test]
fn a_small_file_uses_one_connection() {
    let body = data(300_000);
    let (url, seen) = serve(body.clone(), Server::Parts);
    let (r, dest) = fetch(&url, body.len() as u64, &AtomicBool::new(false));
    assert_eq!(r.unwrap(), body.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(seen.load(Ordering::Relaxed), 1);
}

#[test]
fn cancelling_stops_the_download() {
    let body = data(9 << 20);
    let (url, _) = serve(body.clone(), Server::Parts);
    let (r, _) = fetch(&url, body.len() as u64, &AtomicBool::new(true));
    assert_eq!(r.unwrap_err(), "cancelled");
}
