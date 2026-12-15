//! A downstream handoff: `for it in self.items` over a `@form(vec)` locus
//! passed `hale check` and `hale verify`, and `hale build` refused it
//! ("for-loop iterator must be an array"). A form is walked through its
//! pseudo-field (`v.items`, `m.entries`, spec/forms.md), and the check
//! refuses the loop over the locus itself, naming that field.

#[path = "support/entries.rs"]
mod entries;
use entries::check_program;
use hale_syntax::parse_source;

fn messages(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse");
    check_program(&prog).into_iter().map(|d| d.message).collect()
}

const VEC: &str = "type Item { n: Int = 0; }\n@form(vec)\nlocus Items {\n    capacity { heap items of Item; }\n}\n";

#[test]
fn a_for_over_a_vec_locus_field_is_refused_naming_items() {
    let src = format!(
        "{VEC}locus Holder {{\n    params {{ items: Items = Items {{ }}; }}\n    fn total() -> Int {{\n        let mut sum = 0;\n        for it in self.items {{ sum = sum + it.n; }}\n        return sum;\n    }}\n}}\nfn main() {{ println(Holder {{ }}.total()); }}\n"
    );
    let got = messages(&src);
    assert!(
        got.iter().any(|m| m.contains("`@form(vec)` locus `Items` itself") && m.contains("for x in self.items.items")),
        "{got:?}"
    );
}

#[test]
fn a_for_over_a_vec_local_is_refused_and_its_items_are_walked() {
    let refused = format!("{VEC}fn main() {{\n    let v = Items {{ }};\n    for it in v {{ println(it.n); }}\n}}\n");
    let got = messages(&refused);
    assert!(got.iter().any(|m| m.contains("for x in v.items")), "{got:?}");
    let walked = format!("{VEC}fn main() {{\n    let v = Items {{ }};\n    for it in v.items {{ println(it.n); }}\n}}\n");
    let got = messages(&walked);
    assert!(!got.iter().any(|m| m.contains("itself")), "{got:?}");
}

#[test]
fn a_for_over_a_hashmap_locus_names_entries() {
    let src = "type Row { k: String = \"\"; n: Int = 0; }\n@form(hashmap)\nlocus Rows {\n    capacity { pool rows of Row indexed_by k; }\n}\nfn main() {\n    let m = Rows { };\n    for r in m { println(r.n); }\n}\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`@form(hashmap)` locus `Rows` itself") && m.contains("for x in m.entries")), "{got:?}");
}

const GENERIC: &str = "@form(vec)\nlocus ItemList<T> {\n    capacity { heap cells of Int; }\n}\n";

#[test]
fn a_generic_vec_is_refused_bare_and_walked_through_items() {
    let refused = format!("{GENERIC}fn main() {{\n    let v: ItemList<Int> = ItemList {{ }};\n    for x in v {{ println(x); }}\n}}\n");
    let got = messages(&refused);
    assert!(got.iter().any(|m| m.contains("itself") && m.contains("for x in v.items")), "{got:?}");
    let walked = format!("{GENERIC}fn main() {{\n    let v: ItemList<Int> = ItemList {{ }};\n    for x in v.items {{ println(x); }}\n}}\n");
    let got = messages(&walked);
    assert!(!got.iter().any(|m| m.contains("itself") || m.contains("no field")), "{got:?}");
}
