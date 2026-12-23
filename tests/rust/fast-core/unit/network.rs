use super::*;

static TEST_NET_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[test]
fn reads_the_default_route() {
    let t = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
             wlan0\t00000000\t0102A8C0\t0003\t0\t0\t600\t00000000\n\
             enp3s0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\n\
             enp3s0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\n";
    assert_eq!(default_route_interface(t).as_deref(), Some("enp3s0"), "the lowest metric wins");
    assert_eq!(default_route_interface("Iface\tDestination\n"), None);
}

#[test]
fn reads_macos_ports() {
    let listing = "Hardware Port: Wi-Fi\nDevice: en0\nEthernet Address: aa\n\nHardware Port: USB 10/100/1000 LAN\nDevice: en7\nEthernet Address: bb\n\nHardware Port: Thunderbolt Bridge\nDevice: bridge0\n";
    assert_eq!(port_of_device(listing, "en7").as_deref(), Some("USB 10/100/1000 LAN"));
    assert_eq!(port_of_device(listing, "en9"), None);
    assert_eq!(port_is_wired("USB 10/100/1000 LAN"), Some(true));
    assert_eq!(port_is_wired("Ethernet"), Some(true));
    assert_eq!(port_is_wired("Wi-Fi"), Some(false));
    assert_eq!(port_is_wired("Thunderbolt Bridge"), Some(false));
    assert_eq!(port_is_wired("iPhone USB"), Some(false));
    assert_eq!(port_is_wired("Something odd"), None);
    assert_eq!(default_interface("   route to: default\ninterface: en7\n  flags: <UP>").as_deref(), Some("en7"));
}

#[test]
fn answers_without_failing() {
    let _guard = TEST_NET_LOCK.lock();
    set_client_hints(None, false, false);
    let _ = link();
    assert_eq!(link(), link(), "answers are reused for a few seconds");
    let st = connection_state();
    assert_eq!(st.link, link());
}

#[test]
fn classifies_cellular_wifi_and_wired_transports() {
    assert_eq!(classify_unix_interface("rmnet_data0"), ConnectionKind::Cellular);
    assert_eq!(classify_unix_interface("pdp_ip0"), ConnectionKind::Cellular);
    assert_eq!(classify_unix_interface("ccmni1"), ConnectionKind::Cellular);
    assert_eq!(classify_unix_interface("wlan0"), ConnectionKind::Wifi);
    assert_eq!(classify_unix_interface("wlp3s0"), ConnectionKind::Wifi);
    assert_eq!(classify_unix_interface("eth0"), ConnectionKind::Wired);

    assert_eq!(classify_windows_adapter(243, "Cellular"), ConnectionKind::Cellular);
    assert_eq!(classify_windows_adapter(6, "Apple Mobile Device Ethernet (iPhone)"), ConnectionKind::Wired);
    assert_eq!(classify_windows_adapter(6, "Remote NDIS based Internet Sharing Device"), ConnectionKind::Wired);
    assert_eq!(classify_windows_adapter(71, "Intel Wi-Fi 6E AX210"), ConnectionKind::Wifi);
    assert_eq!(classify_windows_adapter(6, "Realtek PCIe 2.5GbE Family Controller"), ConnectionKind::Wired);

    assert_eq!(port_kind("iPhone USB"), ConnectionKind::Wired);
    assert_eq!(port_kind("Wi-Fi"), ConnectionKind::Wifi);
    assert_eq!(port_kind("USB 10/100/1000 LAN"), ConnectionKind::Wired);
}

#[test]
fn parses_malformed_routes_and_classifies_at_high_rate_without_panicking() {
    assert_eq!(default_route_interface(""), None);
    assert_eq!(default_route_interface("header\ngarbage_row_short\neth0 00000000 0 0 0 0 not_a_num 0\n"), Some("eth0".into()));
    assert_eq!(port_of_device("", "en0"), None);
    assert_eq!(default_interface("no interface line"), None);

    crate::test_strict::strict_budget_ms("network.classify_10k", 80, || {
        for i in 0..10_000 {
            let kind = classify_windows_adapter(if i % 2 == 0 { 6 } else { 71 }, "Intel Wi-Fi");
            assert_ne!(kind, ConnectionKind::Cellular);
        }
    });
}

#[test]
fn detects_metered_cost_hotspot_ssids_subnets_and_client_hints() {
    assert!(!is_nlm_cost_metered(0x0));
    assert!(!is_nlm_cost_metered(0x1)); // NLM_CONNECTION_COST_UNRESTRICTED
    assert!(is_nlm_cost_metered(0x2)); // FIXED
    assert!(is_nlm_cost_metered(0x4)); // VARIABLE
    assert!(is_nlm_cost_metered(0x10000)); // OVERDATALIMIT
    assert!(is_nlm_cost_metered(0x40000)); // ROAMING
    assert!(is_nlm_cost_metered(0x80000)); // APPROACHINGDATALIMIT

    assert!(is_nm_metered_state(1));
    assert!(is_nm_metered_state(3));
    assert!(!is_nm_metered_state(0));
    assert!(!is_nm_metered_state(2));
    assert!(!is_nm_metered_state(4));

    assert!(is_hotspot_ssid_or_name("Erick's iPhone"));
    assert!(is_hotspot_ssid_or_name("Pixel 9 Hotspot"));
    assert!(is_hotspot_ssid_or_name("Galaxy S25 Ultra"));
    assert!(is_hotspot_ssid_or_name("AndroidAP_4210"));
    assert!(!is_hotspot_ssid_or_name("Home-Fiber-5G"));
    assert!(!is_hotspot_ssid_or_name("Studio_Ethernet"));

    assert!(is_hotspot_ipv4_prefix([172, 20, 10, 1]));
    assert!(is_hotspot_ipv4_prefix([192, 168, 43, 1]));
    assert!(!is_hotspot_ipv4_prefix([192, 168, 1, 1]));
    assert!(!is_hotspot_ipv4_prefix([10, 0, 0, 1]));

    let wifi_metered = ConnectionState::from_parts(ConnectionKind::Wifi, true, false);
    assert!(wifi_metered.metered);
    assert!(!wifi_metered.hotspot);
    assert!(wifi_metered.is_metered_or_hotspot());

    let wifi_hotspot = ConnectionState::from_parts(ConnectionKind::Wifi, false, true);
    assert!(wifi_hotspot.metered);
    assert!(wifi_hotspot.hotspot);
    assert!(wifi_hotspot.is_metered_or_hotspot());

    let wifi_clean = ConnectionState::from_parts(ConnectionKind::Wifi, false, false);
    assert!(!wifi_clean.is_metered_or_hotspot());

    let wired_clean = ConnectionState::from_parts(ConnectionKind::Wired, false, false);
    assert!(!wired_clean.is_metered_or_hotspot());
}

#[test]
fn client_hints_never_stall_behind_probe_and_update_cached_state() {
    let _guard = TEST_NET_LOCK.lock();
    set_client_hints(None, false, false);
    let _ = connection_state();
    crate::test_strict::strict_budget_ms("network.hint_set_and_cached_read", 150, || {
        for i in 0..200 {
            set_client_hints(Some(ConnectionKind::Cellular), i % 2 == 0, false);
        }
        let st = connection_state();
        assert!(st.metered);
    });
    set_client_hints(None, false, false);
}
