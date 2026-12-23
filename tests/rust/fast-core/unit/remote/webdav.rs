    use super::*;

    #[test]
    fn paths_are_encoded_and_decoded() {
        assert_eq!(encode_path("/a b/100%/ü.txt"), "/a%20b/100%25/%C3%BC.txt");
        assert_eq!(decode_path("/a%20b/100%25/%C3%BC.txt"), "/a b/100%/ü.txt");
        assert_eq!(decode_path("/plain"), "/plain");
        assert_eq!(decode_path("/trailing%"), "/trailing%");
        assert_eq!(decode_path("/bad%zzx"), "/bad%zzx");
    }

    #[test]
    fn basic_auth_encodes() {
        use super::super::http::base64;
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b""), "");
    }

    #[test]
    fn listings_are_read_from_multistatus() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
 <D:response><D:href>/dav/docs/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>
 <D:response><D:href>/dav/docs/My%20File.txt</D:href><D:propstat><D:prop>
   <D:resourcetype/><D:getcontentlength>1234</D:getcontentlength>
   <D:getlastmodified>Wed, 09 Oct 2024 14:03:22 GMT</D:getlastmodified></D:prop></D:propstat></D:response>
 <D:response><D:href>http://host:8080/dav/docs/sub/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>
</D:multistatus>"#;
        let items = parse_multistatus(xml);
        assert_eq!(items.len(), 3);
        assert_eq!(items[1].1, Entry { name: "My File.txt".into(), is_dir: false, size: 1234, modified: Some(1728482602) });
        assert_eq!(items[2].1.name, "sub");
        assert!(items[2].1.is_dir);
        assert_eq!(items[2].0, "/dav/docs/sub/");
    }

    #[test]
    fn different_namespace_prefixes_work() {
        let xml = r#"<multistatus xmlns="DAV:"><response><href>/x/a.bin</href><propstat><prop><getcontentlength>7</getcontentlength><resourcetype/></prop></propstat></response></multistatus>"#;
        let items = parse_multistatus(xml);
        assert_eq!(items[0].1.size, 7);
        assert_eq!(items[0].1.name, "a.bin");
    }

    #[test]
    fn only_whole_responses_are_cut_off() {
        let xml = b"<?xml?><d:multistatus><d:response><d:href>/a</d:href></d:response><d:response><d:href>/b";
        let upto = complete_upto(xml);
        assert!(xml[..upto].ends_with(b"</d:response>"));
        assert_eq!(complete_upto(b"<d:multistatus><d:response><d:href>/a"), 0);
        assert_eq!(complete_upto(b""), 0);
        assert!(complete_upto(b"<response></response>") > 0);
    }

    #[test]
    fn the_end_of_an_answer_is_recognised() {
        assert!(ended(b"</d:response></d:multistatus>\r\n"));
        assert!(ended(b"</multistatus>"));
        assert!(!ended(b"</d:response>"));
        assert!(!ended(b"<d:multistatus>"));
        assert!(!ended(b""));
    }

    /// A folder answer that arrives in pieces fills the list in pieces too.
    #[test]
    fn a_slow_answer_is_listed_as_it_arrives() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            // Take in the whole request, body included. Closing a socket that still has unread bytes makes Windows
            // reset the connection, which would cut the client's reading short.
            let mut seen = Vec::new();
            let mut b = [0u8; 1024];
            let head_end = loop {
                if let Some(at) = seen.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
                let n = c.read(&mut b).unwrap();
                assert!(n > 0, "the client hung up before it finished asking");
                seen.extend_from_slice(&b[..n]);
            };
            let head = String::from_utf8_lossy(&seen[..head_end]).to_ascii_lowercase();
            let body_len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            while seen.len() < head_end + body_len {
                let n = c.read(&mut b).unwrap();
                assert!(n > 0, "the client hung up before it finished asking");
                seen.extend_from_slice(&b[..n]);
            }
            c.write_all(b"HTTP/1.1 207 Multi-Status\r\nConnection: close\r\n\r\n<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">").unwrap();
            let item = |p: &str, dir: bool| format!("<d:response><d:href>{p}</d:href><d:propstat><d:prop><d:resourcetype>{}</d:resourcetype><d:getcontentlength>5</d:getcontentlength></d:prop></d:propstat></d:response>", if dir { "<d:collection/>" } else { "" });
            for group in [["/f/", "/f/a.txt", "/f/b.txt"], ["/f/c.txt", "/f/d/", "/f/e.txt"]] {
                for p in group {
                    c.write_all(item(p, p.ends_with('/') && p != "/f/").as_bytes()).unwrap();
                }
                c.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            c.write_all(b"</d:multistatus>").unwrap();
            // Say we are done, then wait for the client to finish reading and hang up, so nothing is cut off.
            c.shutdown(std::net::Shutdown::Write).unwrap();
            c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            while matches!(c.read(&mut b), Ok(n) if n > 0) {}
        });
        let mut dav = Dav { http: Client::new("127.0.0.1", port, false, "", "") };
        let mut batches: Vec<usize> = Vec::new();
        let all = dav.list_streaming("/f", &AtomicBool::new(false), &mut |b, _| batches.push(b.len())).unwrap();
        let names: Vec<_> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.txt", "c.txt", "d", "e.txt"]);
        assert!(all[3].is_dir && !all[0].is_dir);
        // The first names were handed over before the rest had even been sent.
        assert!(batches.len() >= 2, "{batches:?}");
        assert!(batches[0] < 5);
        assert_eq!(batches.iter().sum::<usize>(), 5);
    }
