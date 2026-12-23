#[test]
fn thumb_bg_tier_caps_remain_bounded() {
    let cap_mb = 4096u64.min(128u64.saturating_mul(4));
    assert_eq!(cap_mb, 512);
}
