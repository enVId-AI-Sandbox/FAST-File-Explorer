use super::*;
use std::net::TcpListener;
use std::thread;

fn spawn_server(handler: impl FnOnce(TcpStream) + Send + 'static) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((s, _)) = l.accept() {
            handler(s);
        }
    });
    port
}

#[test]
fn parses_addresses() {
    assert_eq!(parse("socks5://u:p@h:9").unwrap(), Proxy { kind: Kind::Socks5, host: "h".into(), port: 9, user: Some("u".into()), password: Some("p".into()) });
    assert_eq!(parse("proxy.example").unwrap().port, 1080);
    assert_eq!(parse("http://p").unwrap().port, 8080);
    assert!(parse("ftp://x").is_err());
    assert!(parse("socks5://:80").is_err());
}

#[test]
fn socks5_with_login_carries_the_name_to_the_proxy() {
    let port = spawn_server(|mut s| {
        let mut g = [0u8; 4];
        s.read_exact(&mut g).unwrap();
        assert_eq!(g, [5, 2, 0, 2]);
        s.write_all(&[5, 2]).unwrap();
        let mut a = [0u8; 2];
        s.read_exact(&mut a).unwrap();
        let mut user = vec![0u8; a[1] as usize];
        s.read_exact(&mut user).unwrap();
        let mut pl = [0u8; 1];
        s.read_exact(&mut pl).unwrap();
        let mut pw = vec![0u8; pl[0] as usize];
        s.read_exact(&mut pw).unwrap();
        assert_eq!((user, pw), (b"bob".to_vec(), b"pw".to_vec()));
        s.write_all(&[1, 0]).unwrap();
        let mut head = [0u8; 5];
        s.read_exact(&mut head).unwrap();
        assert_eq!(&head[..4], &[5, 1, 0, 3]);
        let mut name = vec![0u8; head[4] as usize + 2];
        s.read_exact(&mut name).unwrap();
        assert_eq!(&name[..name.len() - 2], b"files.example");
        assert_eq!(&name[name.len() - 2..], &21u16.to_be_bytes());
        s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        s.write_all(b"220 hello\r\n").unwrap();
    });
    let p = Proxy { kind: Kind::Socks5, host: "127.0.0.1".into(), port, user: Some("bob".into()), password: Some("pw".into()) };
    let mut c = connect_via(&p, "files.example", 21, Duration::from_secs(5)).unwrap();
    let mut greeting = [0u8; 11];
    c.read_exact(&mut greeting).unwrap();
    assert_eq!(&greeting, b"220 hello\r\n");
}

#[test]
fn socks5_refusal_is_explained() {
    let port = spawn_server(|mut s| {
        let mut g = [0u8; 3];
        s.read_exact(&mut g).unwrap();
        s.write_all(&[5, 0]).unwrap();
        let mut req = [0u8; 10];
        s.read_exact(&mut req).unwrap();
        s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
    });
    let p = Proxy { kind: Kind::Socks5, host: "127.0.0.1".into(), port, user: None, password: None };
    let e = connect_via(&p, "10.0.0.5", 21, Duration::from_secs(5)).unwrap_err().to_string();
    assert!(e.contains("connection refused"), "{e}");
}

#[test]
fn socks4a_sends_the_name() {
    let port = spawn_server(|mut s| {
        let mut buf = [0u8; 64];
        let n = s.read(&mut buf).unwrap();
        assert_eq!(&buf[..2], &[4, 1]);
        assert_eq!(&buf[4..8], &[0, 0, 0, 1]);
        assert!(buf[..n].ends_with(b"files.example\0"));
        s.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).unwrap();
    });
    let p = Proxy { kind: Kind::Socks4, host: "127.0.0.1".into(), port, user: None, password: None };
    connect_via(&p, "files.example", 21, Duration::from_secs(5)).unwrap();
}

#[test]
fn http_connect_with_login_and_no_lost_bytes() {
    let port = spawn_server(|mut s| {
        let mut got = Vec::new();
        let mut b = [0u8; 1];
        while !got.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).unwrap();
            got.push(b[0]);
        }
        let text = String::from_utf8(got).unwrap();
        assert!(text.starts_with("CONNECT files.example:21 HTTP/1.1"));
        assert!(text.contains("Proxy-Authorization: Basic Ym9iOnB3"));
        s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n220 hi\r\n").unwrap();
    });
    let p = Proxy { kind: Kind::Http, host: "127.0.0.1".into(), port, user: Some("bob".into()), password: Some("pw".into()) };
    let mut c = connect_via(&p, "files.example", 21, Duration::from_secs(5)).unwrap();
    let mut greeting = [0u8; 8];
    c.read_exact(&mut greeting).unwrap();
    assert_eq!(&greeting, b"220 hi\r\n");
}

#[test]
fn http_connect_refusal() {
    let port = spawn_server(|mut s| {
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf);
        s.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").unwrap();
    });
    let p = Proxy { kind: Kind::Http, host: "127.0.0.1".into(), port, user: None, password: None };
    assert!(connect_via(&p, "x.example", 21, Duration::from_secs(5)).unwrap_err().to_string().contains("403"));
}

#[test]
fn rejects_https_proxies_and_crlf_injection() {
    assert!(parse("https://user:pass@proxy.example:8443").is_err());
    assert!(parse("http://bad\r\nhost:8080").is_err());
    assert!(parse("http://user\r\n:pass@proxy.example:8080").is_err());
}
