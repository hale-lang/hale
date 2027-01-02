//! Keep the renderer independent of the checker and its proof search.

#[test]
fn the_renderer_depends_only_on_the_model() {
    let manifest = include_str!("../Cargo.toml");
    let mut deps = Vec::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.starts_with('[') {
            in_deps = line.contains("dependencies");
            if in_deps {
                assert_eq!(line, "[dependencies]", "unexpected dependency table");
            }
        } else if in_deps && !line.is_empty() {
            deps.push(line);
        }
    }
    assert_eq!(deps, [r#"hale-model = { path = "../hale-model" }"#]);
}
