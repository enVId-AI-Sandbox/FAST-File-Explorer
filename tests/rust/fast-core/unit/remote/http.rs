use super::*;
use std::net::TcpListener;

/// A tiny server that answers each connection with canned bytes.
fn serve(answers: Vec<&'static str>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            s.write_all(answer.as_bytes()).unwrap();
        }
    });
    port
}

#[test]
fn reads_content_length_and_chunked_bodies() {
    let port = serve(vec!["HTTP/1.1 207 Multi-Status\r\nContent-Length: 5\r\n\r\nhello", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n4;ext=1\r\ndefg\r\n0\r\nX: y\r\n\r\n", "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nuntil close"]);
    let mut c = Client::new("127.0.0.1", port, false, "", "");
    let r = c.call("PROPFIND", "/", &[], b"").unwrap();
    assert_eq!(r.status, 207);
    assert_eq!(r.text(&mut None).unwrap(), "hello");
    let mut c = Client::new("127.0.0.1", port, false, "", "");
    let r = c.call("GET", "/", &[], b"").unwrap();
    assert_eq!(r.text(&mut None).unwrap(), "abcdefg");
    let mut c = Client::new("127.0.0.1", port, false, "", "");
    let mut body = String::new();
    c.get("/").unwrap().into_reader().read_to_string(&mut body).unwrap();
    assert_eq!(body, "until close");
}

#[test]
fn follows_redirects_on_the_same_server() {
    let port = serve(vec!["HTTP/1.1 301 Moved\r\nLocation: /folder/\r\nContent-Length: 0\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"]);
    let mut c = Client::new("127.0.0.1", port, false, "", "");
    let r = c.call("GET", "/folder", &[], b"").unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.text(&mut None).unwrap(), "ok");
}

#[test]
fn short_answers_without_a_body_work() {
    let port = serve(vec!["HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n", "HTTP/1.1 204 No Content\r\n\r\n"]);
    let mut c = Client::new("127.0.0.1", port, false, "u", "p");
    assert_eq!(c.call("MKCOL", "/x", &[], b"").unwrap().status, 201);
    let mut c = Client::new("127.0.0.1", port, false, "u", "p");
    assert_eq!(c.call("DELETE", "/x", &[], b"").unwrap().status, 204);
}

#[test]
fn an_unreachable_server_is_explained() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut c = Client::new("127.0.0.1", port, false, "", "");
    let err = c.call("GET", "/", &[], b"").err().unwrap().to_string();
    // The port was free a moment ago, but another test may have taken it since (macOS hands out
    // the same numbers quickly), and then the connection is reset instead of refused. Either way
    // the person gets a sentence that names the server, not a bare system error.
    assert!(err.contains("Could not connect") || err.contains("Lost the connection to 127.0.0.1"), "{err}");
}

#[test]
fn rejects_excessive_redirects_and_malformed_http_headers_without_panicking() {
    let bad_port = serve(vec!["NOT_HTTP_AT_ALL\r\n\r\n"]);
    let mut c = Client::new("127.0.0.1", bad_port, false, "", "");
    let err = crate::test_strict::strict_err("http.malformed_status", c.call("GET", "/", &[], b"").map(|r| r.status));
    assert!(!err.to_string().is_empty());

    let loop_replies = vec![
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n",
    ];
    let loop_port = serve(loop_replies);
    let mut c2 = Client::new("127.0.0.1", loop_port, false, "", "");
    let loop_err = crate::test_strict::strict_err("http.redirect_loop", c2.call("GET", "/loop", &[], b"").map(|r| r.status));
    assert!(loop_err.to_string().contains("redirecting"));
}
