use super::*;
use crate::terminal::client::Client;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

fn start(dir: &Path) {
    let d = dir.to_path_buf();
    std::thread::spawn(move || {
        serve_until(&d, Arc::new(|| {}));
    });
    for _ in 0..100 {
        if super::super::client::read_info(dir).map(|i| super::super::client::ping(&i)).unwrap_or(false) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("host did not start");
}

fn spawn_req(script: &str) -> Request {
    Request::Spawn { cwd: "/".into(), program: Some("/bin/sh".into()), args: vec!["-c".into(), script.into()], cols: 80, rows: 24, title: "t".into(), elevated: false }
}

#[test]
fn runs_a_shell_keeps_its_output_and_takes_input() {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path());
    let (tx, rx) = channel::<Event>();
    let closed = Arc::new(AtomicBool::new(false));
    let c2 = closed.clone();
    let client = Client::connect(dir.path(), move |e| drop(tx.send(e)), move || c2.store(true, Ordering::SeqCst)).unwrap();
    let sid = client.call(spawn_req("echo ready; read x; echo got-$x")).unwrap()["sid"].as_str().unwrap().to_string();
    // Attach once it has printed something: the snapshot holds it, later output arrives as events.
    std::thread::sleep(Duration::from_millis(400));
    let snap = client.call(Request::Snapshot { sid: sid.clone() }).unwrap();
    let first = String::from_utf8(B64.decode(snap["data"].as_str().unwrap()).unwrap()).unwrap();
    assert!(first.contains("ready"), "snapshot was {first:?}");
    client.call(Request::Input { sid: sid.clone(), data: B64.encode(b"abc\n") }).unwrap();
    let mut text = String::new();
    let mut code = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && code.is_none() {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
            match e.ev.as_str() {
                "out" => text.push_str(&String::from_utf8_lossy(&B64.decode(e.data.unwrap()).unwrap())),
                "exit" => code = e.code,
                _ => {}
            }
        }
    }
    assert!(text.contains("got-abc"), "output was {text:?}");
    // "ready" came with the snapshot, so it is not repeated as an event.
    assert!(!text.contains("ready"), "repeated: {text:?}");
    assert_eq!(code, Some(0));
    let list = client.call(Request::List).unwrap();
    assert_eq!(list[0]["alive"], false);
    assert_eq!(list[0]["exit"], 0);
    // Clearing empties what is kept for later attachers.
    client.call(Request::Clear { sid: sid.clone() }).unwrap();
    let after = client.call(Request::Snapshot { sid: sid.clone() }).unwrap();
    assert_eq!(after["data"], "");
    client.call(Request::Remove { sid }).unwrap();
    assert_eq!(client.call(Request::List).unwrap().as_array().unwrap().len(), 0);
    client.call(Request::Shutdown).unwrap();
}

#[test]
fn refuses_a_connection_without_the_token() {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path());
    let mut info = super::super::client::read_info(dir.path()).unwrap();
    info.token = "wrong".into();
    assert!(!super::super::client::ping(&info));
    let _ = Client::connect(dir.path(), |_| {}, || {}).unwrap().call(Request::Shutdown);
}

#[test]
fn a_second_client_sees_what_the_first_started() {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path());
    let a = Client::connect(dir.path(), |_| {}, || {}).unwrap();
    let sid = a.call(spawn_req("echo from-a; sleep 3")).unwrap()["sid"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(400));
    let b = Client::connect(dir.path(), |_| {}, || {}).unwrap();
    let listed = b.call(Request::List).unwrap();
    assert_eq!(listed[0]["sid"], sid.as_str());
    let snap = b.call(Request::Snapshot { sid: sid.clone() }).unwrap();
    assert!(String::from_utf8_lossy(&B64.decode(snap["data"].as_str().unwrap()).unwrap()).contains("from-a"));
    b.call(Request::Kill { sid }).unwrap();
    a.call(Request::Shutdown).unwrap();
}
