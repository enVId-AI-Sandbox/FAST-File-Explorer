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
