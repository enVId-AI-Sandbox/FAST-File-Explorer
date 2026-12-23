use super::*;

#[test]
fn follows_the_saved_theme_or_the_system() {
    assert_eq!(resolve("system", true), "dark");
    assert_eq!(resolve("system", false), "light");
    assert_eq!(resolve("nord", false), "nord");
    assert_eq!(resolve("something-removed", false), "dark");
    let Color(r, g, b, a) = background("light", true);
    assert_eq!((r, g, b, a), (0xee, 0xf1, 0xf5, 255));
}

#[test]
fn matches_the_themes_the_page_paints() {
    // Every theme in themes.ts has the same first swatch here, so the window and the page start the same color.
    let ts = include_str!("../../../../src/util/themes.ts");
    let mut seen = 0;
    for line in ts.lines().filter(|l| l.contains("swatch: [\"")) {
        let id = line.split("id: \"").nth(1).and_then(|r| r.split('"').next()).unwrap();
        let bg = line.split("swatch: [\"").nth(1).and_then(|r| r.split('"').next()).unwrap();
        let want = u32::from_str_radix(bg.trim_start_matches('#'), 16).unwrap();
        let have = BACKGROUNDS.iter().find(|(i, _)| *i == id).unwrap_or_else(|| panic!("theme {id} is missing")).1;
        assert_eq!(have, want, "background of {id}");
        seen += 1;
    }
    assert_eq!(seen, BACKGROUNDS.len());
}
