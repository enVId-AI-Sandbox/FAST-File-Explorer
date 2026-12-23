use super::*;
const ALL: &[Method] = &[Method::Native, Method::Robocopy, Method::Rclone, Method::Smb];

#[test]
fn many_small_files_use_a_tool_and_big_files_stay_built_in() {
    let r = Rules::default();
    assert_eq!(rule_choice(5000, 200 << 20, false, ALL, &r), Method::Rclone);
    assert_eq!(rule_choice(5000, 200 << 20, false, &[Method::Native, Method::Robocopy], &r), Method::Robocopy);
    assert_eq!(rule_choice(3, 4 << 30, false, ALL, &r), Method::Native);
    assert_eq!(rule_choice(10, 1 << 20, false, ALL, &r), Method::Native, "too few files to bother");
    assert_eq!(rule_choice(5000, 200 << 20, true, ALL, &r), Method::Native, "moves stay built-in");
    assert_eq!(rule_choice(5000, 200 << 20, false, &[Method::Native], &r), Method::Native);
}

#[test]
fn a_chosen_method_wins_when_it_can_run() {
    let r = Rules { small: MethodPref::Robocopy, large: MethodPref::Smb, ..Rules::default() };
    assert_eq!(rule_choice(5000, 200 << 20, false, ALL, &r), Method::Robocopy);
    assert_eq!(rule_choice(3, 4 << 30, false, ALL, &r), Method::Smb);
    let r = Rules { small: MethodPref::Rsync, ..Rules::default() };
    assert_eq!(rule_choice(5000, 200 << 20, false, ALL, &r), Method::Native, "not installed: built-in");
}

#[test]
fn network_routes_prefer_smb_or_nfs_and_large_robocopy_enables_unbuffered_io() {
    let r = Rules::default();
    let net_can = &[Method::Native, Method::Robocopy, Method::Rclone, Method::Smb];
    assert_eq!(rule_choice_for_route(200, 10 << 20, false, true, net_can, &r), Method::Smb);
    assert_eq!(rule_choice_for_route(4, 100 << 20, false, true, net_can, &r), Method::Smb);
    let linux_can = &[Method::Native, Method::Rsync, Method::Nfs];
    assert_eq!(rule_choice_for_route(10, 64 << 20, false, true, linux_can, &r), Method::Nfs);

    let top = Top { src: "C:\\a\\big.iso".into(), dst: "\\\\nas\\a\\big.iso".into(), is_dir: false };
    let c = command_for(Method::Robocopy, &top, Conflict::Overwrite, true, 4, true);
    let a: Vec<_> = c.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
    assert!(a.contains(&"/J".to_string()));
}
