use super::*;

#[test]
fn ssd_life_is_projected_from_wear_and_hours() {
    // 10% used after 1 year of use: about 9 more years at the same pace.
    let l = estimate_drive_life("NVMe SSD", Some(8766), Some(10.0), Some("Healthy")).unwrap();
    assert_eq!(l.basis, "projection");
    assert!((l.years_left.unwrap() - 9.0).abs() < 0.1);
}

#[test]
fn unused_ssd_gets_no_projection() {
    let l = estimate_drive_life("SSD", Some(500), Some(0.0), Some("Healthy")).unwrap();
    assert_eq!(l.years_left, None);
}

#[test]
fn failing_drive_says_replace() {
    let l = estimate_drive_life("HDD", Some(100), None, Some("Failing")).unwrap();
    assert_eq!(l.years_left, Some(0.0));
    assert!(l.summary.contains("Back up"));
}

#[test]
fn hdd_is_labelled_a_rule_of_thumb() {
    let l = estimate_drive_life("HDD", Some(2 * 8766), None, Some("Healthy")).unwrap();
    assert_eq!(l.basis, "rule of thumb");
    assert!((l.years_left.unwrap() - 3.0).abs() < 0.1);
    assert!(estimate_drive_life("HDD", None, None, None).is_none());
}

#[test]
fn battery_projects_cycles_to_eighty_percent() {
    let l = estimate_battery_life(Some(90.0), Some(200)).unwrap();
    assert!(l.summary.contains("200 more cycles"), "{}", l.summary);
    assert!(estimate_battery_life(Some(70.0), Some(900)).unwrap().summary.contains("replacing"));
    assert!(estimate_battery_life(None, None).is_none());
}

#[test]
fn parses_the_windows_report() {
    let json = r#"{"system":{"Manufacturer":"LENOVO","Model":"82JW"},
      "bios":{"Manufacturer":"LENOVO","SMBIOSBIOSVersion":"GKCN40WW"},
      "board":{"Manufacturer":"LENOVO","Product":"LNVNB161216"},
      "gpu":{"Name":"NVIDIA GeForce RTX 3050","AdapterRAM":4293918720,"DriverVersion":"31.0.15.3623"},
      "memory":[{"Manufacturer":"Samsung","Speed":3200,"Capacity":8589934592},{"Manufacturer":"0000","Speed":3200,"Capacity":8589934592}],
      "disks":[{"Name":"WDC PC SN730","Model":"WDC PC SN730","Media":"SSD","Bus":"NVMe","Size":512110190592,"Health":"Healthy","Temp":38,"Hours":4380,"Wear":4,"ReadErrors":0},
               {"Name":"ST1000","Model":"ST1000","Media":"HDD","Bus":"SATA","Size":1000204886016,"Health":"Healthy","Temp":null,"Hours":null,"Wear":null}]}"#;
    let w = parse_windows(json).unwrap();
    assert_eq!(w.machine.model.as_deref(), Some("82JW"));
    assert_eq!(w.machine.firmware.as_deref(), Some("LENOVO GKCN40WW"));
    assert_eq!(w.gpus.len(), 1);
    assert!(w.gpus[0].contains("RTX 3050") && w.gpus[0].contains("driver 31.0"));
    assert_eq!(w.modules, vec!["8 GB at 3200 MT/s · Samsung", "8 GB at 3200 MT/s"]);
    assert_eq!(w.disks.len(), 2);
    assert_eq!(w.disks[0].kind, "NVMe SSD");
    assert_eq!(w.disks[0].wear_percent, Some(4.0));
    assert!(w.disks[0].lifespan.as_ref().unwrap().years_left.unwrap() > 10.0);
    assert_eq!(w.disks[1].kind, "HDD");
    assert!(w.disks[1].source.contains("no detailed counters"));
    assert!(parse_windows("not json").is_none());
}

#[test]
fn parses_nvme_smartctl() {
    let json = r#"{"model_name":"Samsung SSD 980","device":{"protocol":"NVMe"},"smart_status":{"passed":true},
      "temperature":{"current":41},"power_on_time":{"hours":1200},
      "nvme_smart_health_information_log":{"percentage_used":3,"data_units_written":1000000,"media_errors":0}}"#;
    let s = parse_smartctl(json).unwrap();
    assert!(s.nvme);
    assert_eq!(s.passed, Some(true));
    assert_eq!(s.wear_percent, Some(3.0));
    assert_eq!(s.bytes_written, Some(512_000_000_000));
    assert_eq!(s.power_on_hours, Some(1200));
}

#[test]
fn parses_sata_smartctl_and_rejects_errors() {
    let json = r#"{"smart_status":{"passed":true},"rotation_rate":0,"power_on_time":{"hours":900},
      "ata_smart_attributes":{"table":[{"id":5,"value":100,"raw":{"value":2}},{"id":177,"value":97,"raw":{"value":30}}]}}"#;
    let s = parse_smartctl(json).unwrap();
    assert_eq!(s.reallocated, Some(2));
    assert_eq!(s.wear_percent, Some(3.0));
    assert_eq!(s.rotational, Some(false));
    assert!(parse_smartctl(r#"{"smartctl":{"messages":[{"string":"Permission denied"}]}}"#).is_none());
}

#[test]
fn collects_every_smart_fact_and_attribute() {
    let sata = r#"{"model_name":"WDC WD10","serial_number":"WD-123","firmware_version":"01.01A01","rotation_rate":7200,
      "smart_status":{"passed":true},"power_cycle_count":321,"logical_block_size":512,"physical_block_size":4096,
      "interface_speed":{"current":{"string":"6.0 Gb/s"}},"trim":{"supported":false},
      "ata_smart_attributes":{"table":[
        {"id":1,"name":"Raw_Read_Error_Rate","value":200,"worst":200,"thresh":51,"raw":{"value":0,"string":"0"}},
        {"id":197,"name":"Current_Pending_Sector","value":10,"worst":10,"thresh":10,"raw":{"value":8,"string":"8"}}]}}"#;
    let s = parse_smartctl(sata).unwrap();
    let fact = |l: &str| s.facts.iter().find(|f| f.label == l).map(|f| f.value.clone());
    assert_eq!(fact("Serial number").as_deref(), Some("WD-123"));
    assert_eq!(fact("Rotation rate").as_deref(), Some("7200 rpm"));
    assert_eq!(fact("Physical sector size").as_deref(), Some("4096 bytes"));
    assert_eq!(fact("TRIM supported").as_deref(), Some("No"));
    assert_eq!(s.attributes.len(), 2);
    assert_eq!(s.attributes[0].name, "Raw Read Error Rate");
    assert!(!s.attributes[0].failing);
    assert!(s.attributes[1].failing, "value at its threshold is failing");

    let nvme = r#"{"model_name":"X","device":{"protocol":"NVMe"},"nvme_smart_health_information_log":{"percentage_used":3,"unsafe_shutdowns":12,"temperature_sensors":[41,44]}}"#;
    let n = parse_smartctl(nvme).unwrap();
    assert!(n.facts.iter().any(|f| f.label == "Unsafe shutdowns" && f.value == "12"));
    assert!(n.facts.iter().any(|f| f.label == "Temperature sensors" && f.value == "41 °C, 44 °C"));
}

#[test]
fn admin_command_only_accepts_plain_device_names() {
    assert_eq!(smartctl_args("/dev/sda").unwrap(), vec!["-x", "-j", "/dev/sda"]);
    assert!(smartctl_args("/dev/sda; rm -rf /").is_none());
    assert!(smartctl_args("$(id)").is_none());
    assert!(smartctl_args("").is_none());
}

#[test]
fn parses_diskutil_text() {
    let text = "   Device / Media Name:       APPLE SSD AP0512Q\n   Solid State:               Yes\n   SMART Status:              Verified\n   Disk Size:                 500.3 GB (500277792768 Bytes) (exactly 977105064 512-Byte-Units)\n   Protocol:                  Apple Fabric\n";
    let d = parse_diskutil(text);
    assert_eq!(d.name.as_deref(), Some("APPLE SSD AP0512Q"));
    assert_eq!(d.solid_state, Some(true));
    assert_eq!(d.smart.as_deref(), Some("Verified"));
    assert_eq!(d.size, Some(500_277_792_768));
}

#[test]
fn live_collection_does_not_panic() {
    let r = collect();
    assert!(r.cpu.logical >= 1);
    assert!(r.memory.total > 0);
}
