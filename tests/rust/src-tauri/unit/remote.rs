use super::*;

#[test]
fn saves_looks_up_and_strips_ssh_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ssh-logins.json");
    let cred = SavedCredential {
        key: "ssh://me@example.com".into(),
        protocol: Protocol::Ssh,
        host: "example.com".into(),
        port: 22,
        user: "me".into(),
        key_file: Some("/home/me/.ssh/id_ed25519".into()),
        passphrase: "secret".into(),
    };
    upsert_credential(&file, cred.clone()).unwrap();
    assert_eq!(load_credentials(&file), vec![cred]);

    strip_passphrases(&file).unwrap();
    let loaded = load_credentials(&file);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].key_file.as_deref(), Some("/home/me/.ssh/id_ed25519"));
    assert!(loaded[0].passphrase.is_empty());

    remove_credential(&file, "ssh://me@example.com").unwrap();
    assert!(load_credentials(&file).is_empty());
    assert!(!file.exists());
}

#[test]
fn finalize_staged_open_rejects_failures_and_missing_files_and_cleans_stage() {
    let dir = tempfile::tempdir().unwrap();
    let stage = dir.path().join("job-1");
    std::fs::create_dir_all(&stage).unwrap();
    let missing = stage.join("shadow.bak");

    let err = finalize_staged_open(Some(&stage), &missing, &[("shadow.bak".into(), "The server does not allow this".into())], 0).unwrap_err();
    assert!(err.contains("The server does not allow this"));
    assert!(!stage.exists());

    std::fs::create_dir_all(&stage).unwrap();
    let err = finalize_staged_open(Some(&stage), &missing, &[], 0).unwrap_err();
    assert!(err.contains("could not be fetched"));
    assert!(!stage.exists());

    std::fs::create_dir_all(&stage).unwrap();
    let present = stage.join("ok.txt");
    std::fs::write(&present, b"hello").unwrap();
    finalize_staged_open(Some(&stage), &present, &[], 1).unwrap();
    assert!(present.exists());
}

#[test]
fn classifies_remote_text_and_binary_filenames() {
    assert_eq!(classify_remote_filename("shadow.bak"), Some(true));
    assert_eq!(classify_remote_filename("gshadow.bak"), Some(true));
    assert_eq!(classify_remote_filename("notes.txt"), Some(true));
    assert_eq!(classify_remote_filename("Makefile"), Some(true));
    assert_eq!(classify_remote_filename("alternatives.tar.0"), Some(false));
    assert_eq!(classify_remote_filename("archive.tar.gz"), Some(false));
    assert_eq!(classify_remote_filename("photo.png"), Some(false));
    assert_eq!(classify_remote_filename("mystery_file"), None);
}

#[test]
fn rclone_env_spec_isolates_credentials_and_skips_unsupported_protocols() {
    let srv = Server {
        protocol: Protocol::Sftp,
        host: "nas.local".into(),
        port: 2222,
        user: "alice".into(),
        password: "raw-secret-never-in-args".into(),
        key_file: None,
        tls: false,
        trust: None,
    };
    assert!(rclone_env_spec("fastremote", &srv, None).is_none());
    let (prefix, envs) = rclone_env_spec("fastremote", &srv, Some("OBSCURED")).unwrap();
    assert_eq!(prefix, "fastremote:");
    assert!(envs.contains(&("RCLONE_CONFIG_FASTREMOTE_TYPE".into(), "sftp".into())));
    assert!(envs.contains(&("RCLONE_CONFIG_FASTREMOTE_PASS".into(), "OBSCURED".into())));
    assert!(!envs.iter().any(|(_, v)| v.contains("raw-secret-never-in-args")));

    let mtp = Server { protocol: Protocol::Mtp, ..srv };
    assert!(rclone_env_spec("fastremote", &mtp, None).is_none());
}

#[test]
fn sweep_staging_respects_prefix_age_and_concurrent_cleanups() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let clip_a = root.join("clip-100");
    let clip_b = root.join("clip-200");
    let keep_dir = root.join("keep-999");
    std::fs::create_dir_all(&clip_a).unwrap();
    std::fs::create_dir_all(&clip_b).unwrap();
    std::fs::create_dir_all(&keep_dir).unwrap();
    std::fs::write(clip_a.join("part.bin"), b"1").unwrap();

    // Active (just created) folders must survive a TTL sweep.
    sweep_staging(root, "clip-", Some(std::time::Duration::from_secs(3600)));
    assert!(clip_a.exists() && clip_b.exists() && keep_dir.exists());

    // Startup unconditional sweep (`None`) removes matching prefix concurrently without panicking, keeping other prefixes intact.
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let r = root.to_path_buf();
            std::thread::spawn(move || sweep_staging(&r, "clip-", None))
        })
        .collect();
    for h in handles {
        h.join().expect("concurrent sweep must not panic");
    }
    assert!(!clip_a.exists() && !clip_b.exists());
    assert!(keep_dir.exists());
}
