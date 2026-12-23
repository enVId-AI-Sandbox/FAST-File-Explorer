use super::*;

#[test]
fn pct_and_section_shares_sum_cleanly() {
    assert_eq!(pct_f32(0, 100), 0.0);
    assert_eq!(pct_f32(50, 0), 0.0);
    assert!((pct_f32(25, 100) - 25.0).abs() < 0.01);
    assert_eq!(pct_f32(200, 100), 100.0);

    let mut secs = vec![
        DirectorySectionProfile {
            id: "index".into(),
            label: "Search index".into(),
            items: 750,
            feature_total_items: 1000,
            in_memory_items: 150,
            memory_percent: 0.0,
            memory_bytes: 1024,
            disk_bytes: 2048,
            share_of_feature_percent: 75.0,
            share_of_directory_percent: 0.0,
            predicted_possible_percent: 80.0,
        },
        DirectorySectionProfile {
            id: "thumbnails".into(),
            label: "Thumbnails".into(),
            items: 250,
            feature_total_items: 500,
            in_memory_items: 0,
            memory_percent: 0.0,
            memory_bytes: 0,
            disk_bytes: 4096,
            share_of_feature_percent: 50.0,
            share_of_directory_percent: 0.0,
            predicted_possible_percent: 40.0,
        },
    ];
    compute_section_percentages(&mut secs, 1000, 7168);
    assert!((secs[0].memory_percent - 20.0).abs() < 0.01);
    assert!((secs[0].share_of_directory_percent - 75.0).abs() < 0.01);
    assert_eq!(secs[1].memory_percent, 0.0);
    assert!((secs[1].share_of_directory_percent - 25.0).abs() < 0.01);
}
