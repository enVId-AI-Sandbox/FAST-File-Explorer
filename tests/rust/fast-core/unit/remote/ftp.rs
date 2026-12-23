use super::*;
use crate::remote::{Protocol, Server};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// Only one test at a time may set the app-wide proxy.
static PROXY_LOCK: Mutex<()> = Mutex::new(());

fn data() -> Vec<u8> {
    (0..100_000u32).map(|i| (i % 251) as u8).collect()
}

/// A very small FTP server: login, SIZE, REST, PASV and RETR of one file called `file.bin`. Returns its port and
/// the offsets it was asked to continue from.
fn fake_ftp() -> (u16, Arc<Mutex<Vec<usize>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let rests = Arc::new(Mutex::new(Vec::new()));
    let seen = rests.clone();
    thread::spawn(move || {
        for control in listener.incoming().flatten() {
            let rests = seen.clone();
            thread::spawn(move || {
                let mut w = control.try_clone().unwrap();
                let mut r = BufReader::new(control);
                w.write_all(b"220 ready\r\n").unwrap();
                let mut rest = 0usize;
                let mut pasv: Option<TcpListener> = None;
                let mut line = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let (cmd, arg) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
                    match cmd.to_ascii_uppercase().as_str() {
                        "USER" => w.write_all(b"331 password please\r\n").unwrap(),
                        "PASS" => w.write_all(b"230 welcome\r\n").unwrap(),
                        "TYPE" => w.write_all(b"200 ok\r\n").unwrap(),
                        "SIZE" => w.write_all(format!("213 {}\r\n", data().len()).as_bytes()).unwrap(),
                        "REST" => {
                            rest = arg.parse().unwrap();
                            rests.lock().unwrap().push(rest);
                            w.write_all(b"350 restarting\r\n").unwrap();
                        }
                        "PASV" => {
                            let l = TcpListener::bind("127.0.0.1:0").unwrap();
                            let p = l.local_addr().unwrap().port();
                            w.write_all(format!("227 Entering Passive Mode (127,0,0,1,{},{})\r\n", p >> 8, p & 255).as_bytes()).unwrap();
                            pasv = Some(l);
                        }
                        "RETR" => {
                            w.write_all(b"150 here it comes\r\n").unwrap();
                            let (mut d, _) = pasv.take().unwrap().accept().unwrap();
                            d.write_all(&data()[rest..]).unwrap();
                            drop(d);
                            rest = 0;
                            w.write_all(b"226 done\r\n").unwrap();
                        }
                        "MLSD" => {
                            w.write_all(b"150 listing\r\n").unwrap();
                            let (mut d, _) = pasv.take().unwrap().accept().unwrap();
                            d.write_all(b"type=cdir;modify=20240101000000; .\r\ntype=file;size=5;modify=20240102030405; a.txt\r\ntype=dir;modify=20240101000000; sub\r\n").unwrap();
                            d.flush().unwrap();
                            thread::sleep(std::time::Duration::from_millis(250));
                            d.write_all(b"type=file;size=7;modify=20240102030405; b c.txt\r\n").unwrap();
                            drop(d);
                            w.write_all(b"226 done\r\n").unwrap();
                        }
                        "QUIT" => {
                            w.write_all(b"221 bye\r\n").unwrap();
                            break;
                        }
                        _ => w.write_all(b"502 not here\r\n").unwrap(),
                    }
                }
            });
        }
    });
    (port, rests)
}

/// A SOCKS5 proxy that needs no login and relays; counts the connections it carried.
fn fake_socks() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let seen = seen.clone();
            thread::spawn(move || {
                let mut g = [0u8; 3];
                c.read_exact(&mut g).unwrap();
                c.write_all(&[5, 0]).unwrap();
                let mut head = [0u8; 4];
                c.read_exact(&mut head).unwrap();
                let target: std::net::SocketAddr = match head[3] {
                    1 => {
                        let mut b = [0u8; 6];
                        c.read_exact(&mut b).unwrap();
                        (std::net::Ipv4Addr::new(b[0], b[1], b[2], b[3]), u16::from_be_bytes([b[4], b[5]])).into()
                    }
                    _ => {
                        let mut l = [0u8; 1];
                        c.read_exact(&mut l).unwrap();
                        let mut name = vec![0u8; l[0] as usize + 2];
                        c.read_exact(&mut name).unwrap();
                        let port = u16::from_be_bytes([name[name.len() - 2], name[name.len() - 1]]);
                        ([127, 0, 0, 1], port).into()
                    }
                };
                let up = TcpStream::connect(target).unwrap();
                seen.fetch_add(1, Ordering::SeqCst);
                c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                let (mut a, b) = (c.try_clone().unwrap(), up.try_clone().unwrap());
                let t = thread::spawn(move || {
                    let _ = std::io::copy(&mut a, &mut &b);
                    let _ = b.shutdown(std::net::Shutdown::Write);
                });
                let (mut up, mut c) = (up, c);
                let _ = std::io::copy(&mut up, &mut c);
                // The server is done sending: tell the client too, or it waits for more.
                let _ = c.shutdown(std::net::Shutdown::Write);
                let _ = t.join();
            });
        }
    });
    (port, count)
}

fn server(port: u16) -> Server {
    Server { protocol: Protocol::Ftp, host: "127.0.0.1".into(), port, user: "u".into(), password: "p".into(), key_file: None, tls: false, trust: None }
}

fn fetch(port: u16, dir: &Path) -> Vec<u8> {
    let mut s = connect(&server(port)).unwrap();
    let cancel = AtomicBool::new(false);
    let moved = |_: u64| {};
    let ctl = Control { cancel: &cancel, on_bytes: &moved };
    let local = dir.join("file.bin");
    s.download("file.bin", &local, &ctl).unwrap();
    std::fs::read(&local).unwrap()
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fast-ftp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn part_names_carry_the_announced_size() {
    let p = part_path(Path::new("/tmp/a/movie.mkv"), 1234);
    assert_eq!(p, Path::new("/tmp/a/movie.mkv.1234.fastpart"));
}

#[test]
fn a_finished_part_replaces_the_file() {
    let dir = temp("finish");
    let local = dir.join("f.bin");
    let part = part_path(&local, 3);
    std::fs::write(&local, b"old old old").unwrap();
    std::fs::write(&part, b"new").unwrap();
    assert_eq!(finish_part(&part, &local, 3).unwrap(), 3);
    assert_eq!(std::fs::read(&local).unwrap(), b"new");
    assert!(!part.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn downloads_a_whole_file() {
    let _g = PROXY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::remote::proxy::set("").unwrap();
    let (port, rests) = fake_ftp();
    let dir = temp("whole");
    assert_eq!(fetch(port, &dir), data());
    assert!(rests.lock().unwrap().is_empty());
    assert!(!dir.join(format!("file.bin.{}.fastpart", data().len())).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn continues_a_cut_off_download_where_it_stopped() {
    let _g = PROXY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::remote::proxy::set("").unwrap();
    let (port, rests) = fake_ftp();
    let dir = temp("resume");
    std::fs::write(dir.join(format!("file.bin.{}.fastpart", data().len())), &data()[..40_000]).unwrap();
    assert_eq!(fetch(port, &dir), data());
    assert_eq!(*rests.lock().unwrap(), vec![40_000]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_and_data_connections_go_through_the_proxy() {
    let _g = PROXY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (port, _) = fake_ftp();
    let (proxy_port, carried) = fake_socks();
    crate::remote::proxy::set(&format!("socks5://127.0.0.1:{proxy_port}")).unwrap();
    let dir = temp("proxy");
    let got = fetch(port, &dir);
    crate::remote::proxy::set("").unwrap();
    assert_eq!(got, data());
    assert_eq!(carried.load(Ordering::SeqCst), 2, "one control and one data connection");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_is_listed_as_its_lines_arrive() {
    let (port, _) = fake_ftp();
    let mut s = connect(&server(port)).unwrap();
    let mut batches: Vec<usize> = Vec::new();
    let all = s.list_streaming("/", &AtomicBool::new(false), &mut |b, _| batches.push(b.len())).unwrap();
    let names: Vec<_> = all.iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect();
    assert_eq!(names, [("a.txt", false, 5), ("sub", true, 0), ("b c.txt", false, 7)]);
    assert!(batches.len() >= 2 && batches[0] < 3, "{batches:?}");
    assert_eq!(batches.iter().sum::<usize>(), 3);
    // The connection is still good for the next command.
    assert_eq!(s.list_streaming("/", &AtomicBool::new(false), &mut |_, _| {}).unwrap().len(), 3);
}
