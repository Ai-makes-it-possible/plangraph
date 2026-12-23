use super::*;

const PAGE: &str = r#"<div id="root"></div><script src="./assets/a.js"></script>"#;

#[test]
fn every_way_a_build_names_a_file_is_followed() {
    let quoted = "<div id='root'></div><script src='./assets/a.js'></script>";
    let gone = "<div id='root'></div><script src='./assets/gone.js'></script>";
    for (page, script, accepted) in [
        (PAGE, "", true),
        (quoted, "", true),
        (gone, "", false),
        (PAGE, r#"import"./b.js";"#, true),
        (PAGE, r#"import"./gone.js";"#, false),
        (PAGE, "import './gone.js'", false),
    ] {
        let files = Files::from([
            ("index.html".into(), page.into()),
            ("assets/a.js".into(), script.into()),
            ("assets/b.js".into(), Vec::new()),
        ]);
        let refused = refusal(&files);
        assert_eq!(refused.is_none(), accepted, "{page} {script}: {refused:?}");
    }
}
