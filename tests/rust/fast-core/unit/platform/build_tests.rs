use super::parse_build;

#[test]
fn reads_the_build_number_however_it_is_written() {
    assert_eq!(parse_build("22621"), 22621);
    assert_eq!(parse_build("10.0.19045"), 19045);
    assert_eq!(parse_build(""), 0);
    assert_eq!(parse_build("10.0"), 0);
}
