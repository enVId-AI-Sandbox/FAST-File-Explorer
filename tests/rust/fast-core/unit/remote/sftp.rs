use super::*;
use russh::keys::ssh_key::PublicKey;
use std::net::TcpListener;

#[test]
fn host_key_verification_enforces_strict_tofu_and_rejects_mismatch() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let key = PublicKey::from_openssh("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl test@local").unwrap();
    let expected_fp = key.fingerprint(HashAlg::Sha256).to_string();
    let pub_key = PublicKeyOrCertificate::PublicKey {
        key,
        hash_alg: None,
    };

    let seen = Arc::new(Mutex::new(None));
    let mut untrusted = Client { accept: None, seen: seen.clone() };
    let ok_untrusted = rt.block_on(untrusted.check_server_key(&pub_key)).unwrap();
    if ok_untrusted {
        crate::test_strict::log_error("sftp.check_server_key", "accepted untrusted key when accept=None");
        panic!("sftp.check_server_key accepted untrusted key when accept=None");
    }
    assert_eq!(seen.lock().unwrap().as_deref(), Some(expected_fp.as_str()));

    let mut mismatch = Client {
        accept: Some("SHA256:wrongfingerprint".into()),
        seen: Arc::new(Mutex::new(None)),
    };
    assert!(!rt.block_on(mismatch.check_server_key(&pub_key)).unwrap());

    let mut trusted = Client { accept: Some(expected_fp), seen: Arc::new(Mutex::new(None)) };
    assert!(rt.block_on(trusted.check_server_key(&pub_key)).unwrap());
}

#[test]
fn connect_handle_refuses_closed_port_and_missing_key_without_panic() {
    let sock = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = sock.local_addr().unwrap().port();
    drop(sock);

    let dir = tempfile::tempdir().unwrap();
    let kh = dir.path().join("known_hosts");
    let server = Server {
        protocol: super::super::Protocol::Sftp,
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        password: "pw".into(),
        key_file: Some(dir.path().join("does_not_exist.pem").to_string_lossy().into()),
        tls: false,
        trust: None,
    };
    let err = crate::test_strict::strict_err("sftp.connect_closed_port", connect_handle(&server, &kh).map(|_| ()));
    assert!(!err.to_string().is_empty());
}

#[test]
fn sftp_error_classification_and_latency_budget() {
    use russh_sftp::client::error::Error as SftpError;
    let not_found = sftp_err("/missing.txt", SftpError::Timeout);
    assert!(not_found.to_string().contains("/missing.txt"));
    crate::test_strict::strict_budget_ms("sftp_err_5k", 200, || {
        for i in 0..5_000 {
            let e = sftp_err("/etc/passwd", SftpError::UnexpectedBehavior(format!("Permission denied {i}")));
            assert!(e.to_string().contains("does not allow"));
        }
    });
}
