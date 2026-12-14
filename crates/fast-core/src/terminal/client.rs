//! Talking to the terminal host.

use super::proto::*;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

pub fn read_info(dir: &Path) -> Option<HostInfo> {
    let bytes = std::fs::read(super::host::info_path(dir)).ok()?;
    serde_json::from_slice(&bytes).ok().filter(|i: &HostInfo| i.version == VERSION)
}

fn open(info: &HostInfo) -> std::io::Result<(TcpStream, BufReader<TcpStream>)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut write = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let hello = serde_json::to_string(&Frame { id: 0, req: Request::Hello { token: info.token.clone() } }).unwrap_or_default();
    write.write_all(format!("{hello}\n").as_bytes())?;
    let mut answer = String::new();
    reader.read_line(&mut answer)?;
    let ok = serde_json::from_str::<Reply>(&answer).map(|r| r.ok).unwrap_or(false);
    if !ok {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the terminal host did not accept the connection"));
    }
    reader.get_ref().set_read_timeout(None)?;
    Ok((write, reader))
}

/// Is a host answering at this address?
pub fn ping(info: &HostInfo) -> bool {
    open(info).is_ok()
}

pub struct Client {
    write: Mutex<TcpStream>,
    pending: Arc<Mutex<HashMap<u64, Sender<Reply>>>>,
    next: AtomicU64,
    closed: Arc<AtomicBool>,
}

impl Client {
    /// Connect to the host that `dir` says is running. `on_event` gets output and exits (on the
    /// reading thread: keep it quick); `on_close` runs once if the host goes away.
    pub fn connect(dir: &Path, on_event: impl Fn(Event) + Send + 'static, on_close: impl FnOnce() + Send + 'static) -> std::io::Result<Client> {
        let info = read_info(dir).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no terminal host is running"))?;
        let (write, mut reader) = open(&info)?;
        let pending: Arc<Mutex<HashMap<u64, Sender<Reply>>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        {
            let pending = pending.clone();
            let closed = closed.clone();
            std::thread::Builder::new().name("term-client".into()).spawn(move || {
                let mut buf = String::new();
                loop {
                    buf.clear();
                    match reader.read_line(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&buf) else { continue };
                    if v.get("re").is_some() {
                        if let Ok(r) = serde_json::from_value::<Reply>(v) {
                            if let Some(tx) = pending.lock().remove(&r.re) {
                                let _ = tx.send(r);
                            }
                        }
                    } else if let Ok(e) = serde_json::from_value::<Event>(v) {
                        on_event(e);
                    }
                }
                closed.store(true, Ordering::SeqCst);
                // Anyone still waiting for an answer is told it will not come.
                pending.lock().clear();
                on_close();
            })?;
        }
        Ok(Client { write: Mutex::new(write), pending, next: AtomicU64::new(1), closed })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Send a request and wait for its answer.
    pub fn call(&self, req: Request) -> Result<serde_json::Value, String> {
        if self.is_closed() {
            return Err("The terminal host is not running.".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().insert(id, tx);
        let text = serde_json::to_string(&Frame { id, req }).map_err(|e| e.to_string())?;
        if let Err(e) = self.write.lock().write_all(format!("{text}\n").as_bytes()) {
            self.pending.lock().remove(&id);
            return Err(e.to_string());
        }
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(r) if r.ok => Ok(r.data.unwrap_or(serde_json::Value::Null)),
            Ok(r) => Err(r.error.unwrap_or_else(|| "The terminal host refused.".into())),
            Err(_) => {
                self.pending.lock().remove(&id);
                Err("The terminal host did not answer.".into())
            }
        }
    }

    /// Send a request without waiting (keystrokes).
    pub fn send(&self, req: Request) -> Result<(), String> {
        if self.is_closed() {
            return Err("The terminal host is not running.".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let text = serde_json::to_string(&Frame { id, req }).map_err(|e| e.to_string())?;
        self.write.lock().write_all(format!("{text}\n").as_bytes()).map_err(|e| e.to_string())
    }
}

/// Make sure a host is running for `dir`, starting one with `launch` when none answers.
pub fn ensure_host(dir: &Path, launch: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    if read_info(dir).map(|i| ping(&i)).unwrap_or(false) {
        return Ok(());
    }
    // A leftover file from a host that is gone points nowhere.
    let _ = std::fs::remove_file(super::host::info_path(dir));
    launch()?;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(100));
        if read_info(dir).map(|i| ping(&i)).unwrap_or(false) {
            return Ok(());
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the terminal host did not start"))
}

/// Start the host as a background process of this program (`<exe> --terminal-host <dir>`), detached from the app.
pub fn launch_host(exe: &Path, dir: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--terminal-host").arg(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
    }
    cmd.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn read_info_rejects_missing_corrupt_and_wrong_version() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_info(dir.path()).is_none());

        let path = super::super::host::info_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{not-json").unwrap();
        assert!(read_info(dir.path()).is_none());

        let stale = HostInfo { version: VERSION + 99, pid: 1, port: 5000, token: "tok".into() };
        std::fs::write(&path, serde_json::to_vec(&stale).unwrap()).unwrap();
        assert!(read_info(dir.path()).is_none());

        let valid = HostInfo { version: VERSION, pid: 1, port: 5000, token: "tok".into() };
        std::fs::write(&path, serde_json::to_vec(&valid).unwrap()).unwrap();
        assert_eq!(read_info(dir.path()).unwrap().token, "tok");
    }

    #[test]
    fn connect_handles_auth_rejection_events_and_disconnect_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let path = super::super::host::info_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec(&HostInfo { version: VERSION, pid: 1, port, token: "secret".into() }).unwrap()).unwrap();

        let srv = std::thread::spawn(move || {
            // 1. Refuse bad token on first connection.
            let (s1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut w1 = s1;
            let mut line = String::new();
            let _ = r1.read_line(&mut line);
            let _ = w1.write_all(b"{\"re\":0,\"ok\":false,\"error\":\"bad\"}\n");
            drop(w1);

            // 2. Accept second connection, answer one Request::List, then drop socket.
            let (s2, _) = listener.accept().unwrap();
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            let mut w2 = s2;
            line.clear();
            let _ = r2.read_line(&mut line);
            let _ = w2.write_all(b"{\"re\":0,\"ok\":true}\n");
            line.clear();
            let _ = r2.read_line(&mut line);
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = frame["id"].as_u64().unwrap();
            let reply = format!("{{\"re\":{id},\"ok\":true,\"data\":[]}}\n");
            let _ = w2.write_all(reply.as_bytes());
            let _ = w2.flush();
            std::thread::sleep(Duration::from_millis(20));
        });

        assert!(!ping(&HostInfo { version: VERSION, pid: 1, port, token: "wrong".into() }));

        let closed = Arc::new(AtomicBool::new(false));
        let closed_ref = closed.clone();
        let client = crate::test_strict::strict_ok(
            "terminal.client_connect",
            Client::connect(dir.path(), |_| {}, move || closed_ref.store(true, Ordering::SeqCst)),
        );
        let res = crate::test_strict::strict_ok("terminal.client_call", client.call(Request::List));
        assert_eq!(res, serde_json::json!([]));
        srv.join().unwrap();

        for _ in 0..150 {
            if client.is_closed() && closed.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(client.is_closed());
        let after_close = crate::test_strict::strict_err("terminal.call_after_close", client.call(Request::List));
        assert!(after_close.contains("not running"));
    }
}
