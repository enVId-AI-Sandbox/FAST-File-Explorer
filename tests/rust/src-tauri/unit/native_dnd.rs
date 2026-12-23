use super::percent_decode;

#[test]
fn percent_decode_handles_stray_percent_before_multibyte_utf8() {
    assert_eq!(percent_decode("%C3%A9"), "é");
    assert_eq!(percent_decode("foo%🦀bar"), "foo%🦀bar");
    assert_eq!(percent_decode("%ZZ%20ok"), "%ZZ ok");
}
