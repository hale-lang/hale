//! Whether a program uses `std::io::tls`, and which ML-KEM groups its
//! `std::io::tls::Options` literals require by name: what `hale build`
//! holds against the OpenSSL it links (`hale_codegen::openssl_probe`,
//! spec/stdlib.md § std::io::tls).
//!
//! Read off the program's own declarations as they parsed: the stdlib
//! files appended to the program because it names them (`io_tls.hl`
//! among them, `rpc_expand`) are left out, so the stdlib's own
//! `std::io::tls` calls (the https client's) never count as the
//! program's.

use hale_syntax::ast::{Expr, Literal, Program, TopDecl};
use hale_syntax::Span;

use crate::listener_window::{for_each_expression_root, visit_block, visit_expr, Root, Visited};

/// What the program asks of `std::io::tls`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TlsUse {
    /// Its own source names a path under `std::io::tls`.
    pub uses: bool,
    /// Each ML-KEM group an `Options` (or `ServerOptions`) literal's
    /// string-literal `groups` names without the `?` that makes it
    /// optional, and the literal.
    pub required_mlkem: Vec<(String, Span)>,
}

/// Whether `name` (a group, its `?` stripped) is an ML-KEM group, pure or
/// hybrid (`X25519MLKEM768`, `SecP256r1MLKEM768`, `MLKEM768`).
pub fn is_mlkem_group(name: &str) -> bool {
    name.to_ascii_lowercase().contains("mlkem")
}

/// The default `groups` list (`std::io::tls::Options`): written out, it
/// is the default, whose ML-KEM group is dropped where the library lacks
/// it, as `lotus_tls.c` drops it.
pub const DEFAULT_GROUPS: &str = "X25519MLKEM768:X25519:P-256";

/// The ML-KEM groups a `groups` list requires: every one not written
/// `?name`, and none in the default list written out.
pub fn required_mlkem_groups(groups: &str) -> Vec<String> {
    if groups.trim() == DEFAULT_GROUPS {
        return Vec::new();
    }
    groups
        .split(':')
        .map(str::trim)
        .filter(|g| !g.starts_with('?') && is_mlkem_group(g))
        .map(str::to_string)
        .collect()
}

fn is_options_path(segs: &[hale_syntax::ast::Ident]) -> bool {
    let names: Vec<&str> = segs.iter().map(|s| s.name.as_str()).collect();
    names == ["std", "io", "tls", "Options"]
        || names == ["__StdIoTlsOptions"]
        || names == ["std", "io", "tls", "ServerOptions"]
        || names == ["__StdIoTlsServerOptions"]
}

/// [`TlsUse`] over the programs' own declarations.
pub fn tls_use<'a>(programs: impl IntoIterator<Item = &'a Program>) -> TlsUse {
    use hale_syntax::names::{for_each_spelled_in_item, Spelled};
    let mut out = TlsUse::default();
    for program in programs {
        for item in &program.items {
            if crate::rpc_expand::is_runtime_pos(item.span().start.0) {
                continue;
            }
            let mut window: [&str; 3] = ["", "", ""];
            for_each_spelled_in_item(item, &mut |s| {
                if let Spelled::Name(n) = s {
                    window = [window[1], window[2], n];
                    // a path as written, or as a rename already spelled it
                    if window == ["std", "io", "tls"]
                        || n.starts_with("__std_io_tls_")
                        || n == "__StdIoTlsOptions"
                        || n == "__StdIoTlsServerOptions"
                    {
                        out.uses = true;
                    }
                }
            });
            let mut on_expr = |v: Visited<'_>| {
                let Visited::Expr(Expr::Struct { path, inits, span, .. }) = v else { return };
                if !is_options_path(&path.segments) {
                    return;
                }
                out.uses = true;
                for init in inits.iter().filter(|i| i.name.name == "groups") {
                    if let Expr::Literal(Literal::String(text), _) = &init.value {
                        for g in required_mlkem_groups(text) {
                            out.required_mlkem.push((g, *span));
                        }
                    }
                }
            };
            for_each_expression_root(std::slice::from_ref::<TopDecl>(item), &mut |root| match root {
                Root::Block(b) => visit_block(b, &mut on_expr),
                Root::Expr(e) => visit_expr(e, &mut on_expr),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(src: &str) -> TlsUse {
        let p = hale_syntax::parse_source(src).expect("parses");
        tls_use([&p])
    }

    #[test]
    fn a_path_under_std_io_tls_is_a_use() {
        assert!(of("fn main() { let h = std::io::tls::connect(\"a\", 443) or 0; }").uses);
        assert!(!of("fn main() { let h = std::io::tcp::connect(\"a\", 80) or 0; }").uses);
    }

    #[test]
    fn a_literal_ml_kem_group_is_required_unless_optional() {
        let u = of("fn main() { let o = std::io::tls::Options { groups: \"X25519MLKEM768:X25519\" }; }");
        assert!(u.uses);
        assert_eq!(u.required_mlkem.iter().map(|(g, _)| g.as_str()).collect::<Vec<_>>(), ["X25519MLKEM768"]);
        let u = of("fn main() { let o = std::io::tls::Options { groups: \"?X25519MLKEM768:X25519\" }; }");
        assert!(u.uses && u.required_mlkem.is_empty());
        // the default, and a groups that is no literal, require nothing
        let u = of("fn main() { let o = std::io::tls::Options { }; }");
        assert!(u.uses && u.required_mlkem.is_empty());
        // the default written out is the default (#2310 review)
        let u = of("fn main() { let o = std::io::tls::Options { groups: \"X25519MLKEM768:X25519:P-256\" }; }");
        assert!(u.uses && u.required_mlkem.is_empty());
        let u = of("fn g() -> String { return \"MLKEM768\"; } fn main() { let o = std::io::tls::Options { groups: g() }; }");
        assert!(u.required_mlkem.is_empty());
        // a server's options are read as a client's
        let u = of("fn main() { let o = std::io::tls::ServerOptions { cert_file: \"c\", groups: \"X25519MLKEM768\" }; }");
        assert!(u.uses);
        assert_eq!(u.required_mlkem.iter().map(|(g, _)| g.as_str()).collect::<Vec<_>>(), ["X25519MLKEM768"]);
    }
}
