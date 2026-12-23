//! Abstract syntax tree types.
//!
//! Each node carries a [`Span`] so diagnostics can locate it in
//! source. Nodes are owned values (no arenas, no string interning
//! at this layer) — Phase 1 prioritizes simplicity over allocator
//! optimization. Compile-time perf is secondary per F.1.

use crate::span::Span;

/// GH #1674: the text of the `///` doc comment written before a
/// declaration (spec/tokens.md § Doc comments, spec/api.md § Documenting
/// a surface): its lines with the `///` and one space after it removed,
/// joined by `\n`; `None` when the declaration has none. The parser
/// attaches it (`docs::attach`); the generated documents carry it.
///
/// Prose is not shape. A doc carries no position (`shift` leaves it be),
/// and its `Debug` form is the same whatever it says, so a fingerprint
/// built from a declaration's `Debug` text (the duplicate-declaration
/// rule's, the secret-reveal fingerprint) does not move when a comment is
/// reworded. Equality compares the text, so an edit to a doc is an edit
/// to the declaration for the editor's reuse.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Doc(pub Option<String>);

impl std::fmt::Debug for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Doc")
    }
}

impl Doc {
    /// No doc comment.
    pub const NONE: Doc = Doc(None);

    /// The whole text, when there is one.
    pub fn text(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// The first line: an OpenAPI operation's `summary`.
    pub fn summary(&self) -> Option<&str> {
        self.text().map(|t| t.lines().next().unwrap_or(""))
    }

    /// Everything after the first line, its leading blank lines dropped:
    /// an OpenAPI operation's `description`. `None` for a one-line doc.
    pub fn rest(&self) -> Option<&str> {
        let t = self.text()?;
        let (_, rest) = t.split_once('\n')?;
        let rest = rest.trim_start_matches('\n');
        (!rest.is_empty()).then_some(rest)
    }
}

/// GH #1674: a `///` doc comment no declaration reads (spec/tokens.md §
/// Doc comments): the checker warns at it. `trailing` when it follows code
/// on its own line, which documents nothing after it.
#[derive(Debug, Clone, PartialEq)]
pub struct StrayDoc {
    pub span: Span,
    pub trailing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// #345: names of user-declared effect classes, indexed by
    /// `EffectClass::User`. Interned by the parser as names are
    /// encountered; `declared_effects` records which were actually
    /// declared, so an undeclared name is an error rather than a
    /// silently-inert class.
    ///
    /// A load parses every seed through one [`EffectClasses`], so these
    /// three fields are that table as the program's parse left it: a
    /// class has one index in every seed of the load, and merging two
    /// seeds' items renumbers nothing.
    pub effect_names: Vec<String>,
    pub declared_effects: Vec<u16>,
    /// #354: `effect io = { syscall, block };` — a class DEFINED as a
    /// union of others. Indexed like `effect_names`; `None` = atomic
    /// (owns a bit in the mask), `Some(members)` = composed (owns no
    /// bit; its mask is the union of its members').
    ///
    /// Because a composed class has no bit of its own, both useful
    /// directions fall out of the existing subset test with no new
    /// analysis: forbidding `io` forbids every member, and a fn that
    /// reaches a member satisfies "carries `io`".
    pub effect_defs: Vec<Option<Vec<EffectClass>>>,
    pub imports: Vec<Import>,
    pub items: Vec<TopDecl>,
    pub span: Span,
    /// GH #1674: the `///` doc comments of this seed's files that document
    /// nothing, which the checker warns at.
    pub stray_docs: Vec<StrayDoc>,
}

/// #345, F.40 phase 3: the user effect-class table of one load, the
/// declaration layer's. Every seed the load parses interns its class
/// names here (`parse_source_at_in`), so a class is one index — one
/// `EffectClass::User(i)` — in every seed, keyed by the class's name,
/// which is its identity in the program's one class namespace. Nothing
/// downstream renumbers a class.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectClasses {
    /// Every class name met, in the order the load met it.
    pub names: Vec<String>,
    /// The indices an `effect NAME;` declaration introduced, in any seed.
    pub declared: Vec<u16>,
    /// #354: index-parallel to `names`; `Some(members)` for a class
    /// defined as a union of others.
    pub defs: Vec<Option<Vec<EffectClass>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub path: String,
    pub alias: Option<String>,
    pub span: Span,
    /// GH #860: the span of the PATH LITERAL alone, inside `span`.
    ///
    /// `span` covers the whole statement, `import` keyword through
    /// `;`, which is the right underline for "this statement is
    /// malformed" and the wrong one for "this path names nothing":
    /// an unresolvable import is about the string the author typed,
    /// so the caret belongs under it.
    pub path_span: Span,
    /// GH #1951 item 6: the import list, `{ Name, Other as Mine }`
    /// after the alias, in source order. Each listed name is bare in
    /// the importing seed and re-exported through its alias (F.51).
    /// Empty when the import has no list.
    pub items: Vec<ImportItem>,
}

/// One entry of an import list: the imported seed's top-level `name`,
/// bound in the importing seed as `rename` when given, else as `name`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportItem {
    pub name: Ident,
    pub rename: Option<Ident>,
    pub span: Span,
}

impl ImportItem {
    /// The name the importing seed spells it by.
    pub fn local(&self) -> &Ident {
        self.rename.as_ref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TopDecl {
    Locus(LocusDecl),
    Type(TypeDecl),
    Const(ConstDecl),
    Fn(FnDecl),
    Interface(InterfaceDecl),
    Topic(TopicDecl),
    /// shm-ring-interop Proposal B (2026-06-06): `ring_layout Name
    /// { ... }` — declares the byte layout of an externally-defined
    /// SHM broadcast ring so a `shm_ring(..., layout: Name)` binding
    /// can read it. Pure declaration; lowers to a bounded accessor.
    RingLayout(RingLayoutDecl),
    /// FUv0.8.2 #7 (2026-05-25): `target <name> { cap.path,
    /// cap.path, ... }` — names a substrate (e.g.
    /// `browser-js`, `native`) plus its capability profile.
    /// A program reaches only what its target offers; reaching
    /// further fails at the translation boundary with
    /// CAP-MISSING. v0.2 surface lands here as a parser /
    /// AST commit; the capability-enforcement pass is v0.3.
    Target(TargetDecl),
    /// GH #382 phase 1: `group NAME = { member, ... };` — declared
    /// vocabulary for bundle-level claims. A group names a set of
    /// declared program elements (loci, free fns, imported decls);
    /// membership is spelled out, never pattern-matched. Unknown
    /// names are errors, not empty sets — the misspelt-effect-class
    /// lesson applied at the group layer. Lowers to zero code.
    Group(GroupDecl),
    /// GH #1109: `role NAME [includes A, B];` — declared authorization
    /// vocabulary, like `group` and `effect`.
    Role(RoleDecl),
    /// F.69 (LN4): `principal NAME [holds A, B];` — on whose authority a
    /// locus runs (`@runs_under(NAME)`), the `runs_under` relation's
    /// vocabulary.
    Principal(PrincipalDecl),
    /// #392 thread 2: a TOP-LEVEL `claims { }` block — the LIBRARY
    /// tier. A seed swears about itself and its own boundary; the
    /// claims travel with the import and re-evaluate in every
    /// closing build over the merged world. World-quantification
    /// stays main's: a seed that declares `main locus` states its
    /// law inside that locus, and a top-level block there is a
    /// check error (the enforcement surface for "a dependency may
    /// not brick downstream builds with world-claims" — a library
    /// can only NAME what it can see, its own decls and imports).
    Claims(ClaimsBlock),
    /// GH #409: `constitution NAME [extends A, B] { ... }` — a named
    /// claimset declared outside any main, adopted by entrypoints.
    ///
    /// One codebase with many entrypoints needs its law stated once
    /// rather than copy-pasted into twenty main loci, where the copy
    /// somebody forgets fails open silently.
    ///
    /// `extends` composes by UNION and nothing else. Letting a
    /// derived constitution OVERRIDE an inherited clause would make
    /// weakening expressible and indistinguishable from ordinary
    /// composition at the adoption site — and telling strengthening
    /// from weakening means proving one sentence implies another,
    /// which fails open when it gets that wrong. With union only, a
    /// stricter bound is simply a second named claim coexisting with
    /// the inherited one: weakening is not rejected, it is
    /// unexpressible.
    Constitution(ConstitutionDecl),
    /// GH #1076: `unit NAME;` or `unit NAME = FACTOR [TARGET];` — a
    /// node of the unit graph, and the edge that relates it to
    /// another. Seed-global, as `role` is.
    Unit(UnitDecl),
    /// GH #1417: `api NAME { rpc Locus::fn [requires: [ROLE, …]]; … }`
    /// — a surface. Seed-global, as `role` is.
    Api(ApiDecl),
    /// Phase 4 (C2): `fleet locus NAME { params { … } placement { … }
    /// bindings { … } claims { … } }` — a deployment of other seeds'
    /// `main` loci. A locus KIND, not a typed param: a fleet is checked
    /// as one graph (the routes between its instances, the claims across
    /// them) and never runs itself, where a param is a thing a running
    /// program holds. It lowers to nothing; the `deployment` family's
    /// rows are derived from it (spec/verification.md § Fleet
    /// composition).
    Fleet(FleetDecl),
}

/// Phase 4 (C2): `fleet locus NAME { … }`. `fleet` is contextual, a
/// word only in front of `locus` at the top level.
#[derive(Debug, Clone, PartialEq)]
pub struct FleetDecl {
    pub name: Ident,
    /// The instances: each param's type names another seed's `main
    /// locus` through an import alias (`oms: oms::Oms;`). A param takes
    /// no value; the instance is built from its own seed.
    pub params: ParamsBlock,
    /// Each param's placement default: the host it names or its replica
    /// count. A default only: the habitat's allocation rows bind
    /// instances to hosts.
    pub placement: Vec<FleetPlacement>,
    /// The topics the instances are wired by, each with the route's
    /// transport: the shape of a `main locus` binding.
    pub bindings: Option<BindingsBlock>,
    /// The law across the instances, each group operand an instance
    /// param.
    pub claims: Option<ClaimsBlock>,
    pub span: Span,
    /// The param names as written, before the import renames rewrite
    /// their types: `(param, alias, main locus)` for `oms: oms::Oms`.
    pub written: Vec<(String, String, String)>,
}

/// One fleet placement entry: `oms: host("box-a");`, one instance per
/// host `gw: host("box-a"), host("box-b");`, or `gw: replicas(2);`.
#[derive(Debug, Clone, PartialEq)]
pub struct FleetPlacement {
    pub instance: Ident,
    pub spec: FleetPlacementSpec,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FleetPlacementSpec {
    /// `host("a")` or `host("a"), host("b"), …`: one instance per host
    /// named, on that host (`name-0` … for more than one).
    Hosts(Vec<String>),
    /// `replicas(n)`: n instances of the one seed, `name-0` … `name-(n-1)`.
    Replicas(u64),
}

impl TopDecl {
    pub fn span(&self) -> Span {
        match self {
            TopDecl::Locus(l) => l.span,
            TopDecl::Type(t) => t.span,
            TopDecl::Const(c) => c.span,
            TopDecl::Fn(f) => f.span,
            TopDecl::Interface(i) => i.span,
            TopDecl::Topic(t) => t.span,
            TopDecl::RingLayout(r) => r.span,
            TopDecl::Target(t) => t.span,
            TopDecl::Group(g) => g.span,
            TopDecl::Role(r) => r.span,
            TopDecl::Principal(p) => p.span,
            TopDecl::Claims(c) => c.span,
            TopDecl::Constitution(c) => c.span,
            TopDecl::Unit(u) => u.span,
            TopDecl::Api(a) => a.span,
            TopDecl::Fleet(f) => f.span,
        }
    }
}

/// GH #1109: `role refund_support;` / `role owner includes refund_support;`.
/// A role a `requires` clause may name; `includes` is the
/// hierarchy, grant-only and union-only: whoever holds the role holds
/// every role it includes, transitively.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleDecl {
    pub name: Ident,
    pub includes: Vec<Ident>,
    pub span: Span,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// F.69 (LN4): `principal reviewer;` / `principal operator holds reviewer;`.
/// A principal is what a locus runs under (`@runs_under(reviewer)`), the
/// `runs_under(locus, principal)` relation's vocabulary. `holds` is the
/// hierarchy, as a role's `includes` is: a principal holds itself and every
/// principal it names, transitively, and a locus may run under a principal
/// its owner holds. Names are never mangled: one program, one vocabulary.
#[derive(Debug, Clone, PartialEq)]
pub struct PrincipalDecl {
    pub name: Ident,
    pub holds: Vec<Ident>,
    pub span: Span,
    /// The `///` doc comment before it.
    pub doc: Doc,
}

/// GH #1417: `api NAME { rpc Locus::fn [requires: [ROLE, …]]; … }` — a
/// surface, a named table of operations, each row naming a handler and
/// the roles a caller must hold (spec/api.md § Surfaces and their rows).
/// Seed-global, as `role` is: its name is the description's, never a
/// mangled symbol.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiDecl {
    pub name: Ident,
    pub rows: Vec<RpcRow>,
    pub span: Span,
    /// The surface's identity in the import table when an imported seed
    /// declares it (`mangle::api_origin`): the loader registers it under
    /// the importer's alias in the surfaces' own namespace (`api:<name>`),
    /// so `alias::Name` names this block and no other seed's.
    /// `None` for a block of the entry seed, which no alias reaches.
    pub origin: Option<String>,
    /// `from openapi "…"` / `from mcp "…"`: the document or endpoint an
    /// imported surface was read from, which the drift check reads again
    /// (spec/api.md § Imported surfaces). `None` for a surface the program
    /// declares itself.
    pub source: Option<ApiSource>,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// Where an imported surface came from: the kind of document and its
/// location as `hale api import` wrote it (a URL, or a path relative to
/// the file that holds the block).
#[derive(Debug, Clone, PartialEq)]
pub struct ApiSource {
    /// `openapi` or `mcp`.
    pub kind: Ident,
    pub location: String,
    pub span: Span,
}

/// A row that names its operation's shape and no handler: `rpc
/// name(Request) -> Response wire: "…";`, a row of a surface the program
/// consumes (spec/api.md § Imported surfaces).
#[derive(Debug, Clone, PartialEq)]
pub struct RpcSignature {
    pub request: Option<TypeExpr>,
    pub response: Option<TypeExpr>,
    /// The operation as its endpoint names it: an OpenAPI operation's
    /// `METHOD /path`, an MCP tool's name.
    pub wire: Option<String>,
}

/// The `at "METHOD /path" [status: N]` of an `rpc` row: the HTTP route
/// `http::Rest` serves it at (spec/api.md § The REST transport).
#[derive(Debug, Clone, PartialEq)]
pub struct RpcRoute {
    /// `METHOD /path/{param}`, as written.
    pub text: String,
    /// The success status, when the row states one.
    pub status: Option<i64>,
    pub span: Span,
}

/// One `rpc` line of an `api` block.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcRow {
    /// The handler's locus, its path joined by `::` into one identifier
    /// (`Orders`, `lib::Orders`), canonicalized by the import renames as
    /// a binding's topic is.
    pub locus: Ident,
    /// The locus as the author wrote it: the member's spelling
    /// (`lib::Orders::cancel`), which no rename touches.
    pub written: String,
    /// The handler: a member fn of the locus.
    pub method: Ident,
    /// The roles a caller must hold, as written.
    pub requires: Vec<Ident>,
    pub span: Span,
    /// A signature row's shape: `locus` is then empty and `method` is the
    /// row's name.
    pub signature: Option<RpcSignature>,
    /// The route the row is served at over `http::Rest`.
    pub route: Option<RpcRoute>,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// GH #1417: `@rpc` or `@rpc(requires: [ROLE, …])` on a locus fn: the
/// row it contributes to the seed's default surface, named after the
/// seed (spec/api.md § Surfaces and their rows).
#[derive(Debug, Clone, PartialEq)]
pub struct RpcAttr {
    pub requires: Vec<Ident>,
    pub span: Span,
}

/// GH #1417: the struct literal an `api::serve(…)` call's named
/// arguments ride in (`as:`, `receivers:`, `bound:`, `on_full:`), its
/// last argument. R1 names a serve site and neither checks nor lowers it
/// (R2), so the parser keeps the call an ordinary call and every walker
/// reads the named arguments as the expressions they are.
pub const SERVE_OPTIONS: &str = "__api_serve";
/// The struct literal `receivers: { TYPE: INSTANCE, … }` rides in: one
/// init per bound type, its name the type as written.
pub const SERVE_RECEIVERS: &str = "__api_receivers";

/// An `api::serve(SURFACE, TRANSPORT, as: NAME, receivers: { … }, bound:
/// N, on_full: POLICY)` call, read back from the call it parsed to.
#[derive(Debug, Clone, Copy)]
pub struct ServeSite<'a> {
    pub surface: &'a Expr,
    pub transport: Option<&'a Expr>,
    /// The named arguments, by name, as written.
    pub options: &'a [StructInit],
    pub span: Span,
}

impl<'a> ServeSite<'a> {
    /// `expr` as a serve site: a call of the path `api::serve`.
    pub fn of(expr: &'a Expr) -> Option<ServeSite<'a>> {
        let Expr::Call { callee, args, span, .. } = expr else { return None };
        let Expr::Path(qn) = callee.as_ref() else { return None };
        let segs: Vec<&str> = qn.segments.iter().map(|s| s.name.as_str()).collect();
        if segs != ["api", "serve"] {
            return None;
        }
        let surface = args.first()?;
        let options: &[StructInit] = match args.last() {
            Some(Expr::Struct { path, inits, .. })
                if args.len() > 1 && path.segments.len() == 1 && path.segments[0].name == SERVE_OPTIONS =>
            {
                inits
            }
            _ => &[],
        };
        let transport = args.get(1).filter(|t| {
            !matches!(t, Expr::Struct { path, .. } if path.segments.len() == 1 && path.segments[0].name == SERVE_OPTIONS)
        });
        Some(ServeSite { surface, transport, options, span: *span })
    }

    /// The named argument `name`'s value.
    pub fn option(&self, name: &str) -> Option<&'a Expr> {
        self.options.iter().find(|i| i.name.name == name).map(|i| &i.value)
    }

    /// The `receivers:` bindings, each the type as written and the
    /// instance expression.
    pub fn receivers(&self) -> &'a [StructInit] {
        match self.option("receivers") {
            Some(Expr::Struct { inits, .. }) => inits,
            _ => &[],
        }
    }
}

/// GH #1076: `unit NAME;` | `unit NAME = N TARGET;` | `unit NAME = N/D;`.
/// A unit with no equation is a node with no edge, its own component
/// (`unit tick;`).
#[derive(Debug, Clone, PartialEq)]
pub struct UnitDecl {
    pub name: Ident,
    pub equation: Option<UnitEquation>,
    pub span: Span,
    /// Snapshot identity, minted after desugar; NONE until then.
    pub id: NodeId,
}

/// One NAME is `num/den` of `target`; `target: None` is the pure
/// number (`unit pct = 1/100;`). Both parts are positive: the parser
/// refuses a zero.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitEquation {
    pub num: u64,
    pub den: u64,
    pub target: Option<Ident>,
    pub span: Span,
    /// Snapshot identity, minted after desugar; NONE until then.
    pub id: NodeId,
}

/// GH #382 phase 1: `group NAME = { member, ... } [may_be_empty];`
///
/// Declared vocabulary for claims. Two hard rules, both bought with
/// existing scar tissue: an unknown member name is an ERROR (never an
/// empty set), and a group that resolves to nothing is a vacuity
/// error unless it opts out with `may_be_empty` — a `forbid`
/// trivially satisfied by an empty quantification domain is a
/// fail-open wearing formal clothing.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupDecl {
    pub name: Ident,
    /// The members between the braces (`{ a, b::* }`); empty when the
    /// base is `program` or a named group.
    pub members: Vec<GroupMember>,
    /// F.69 (GH #2223): what the group starts from. `Members` is the
    /// braces list; `Program` and `Group` are a set difference's base,
    /// written `group g = program except { … };`.
    pub base: GroupBase,
    /// F.69 (GH #2223): the exclusions after `except`. Each must name a
    /// member of the base (a declaration, or a declared group whose
    /// members are all in the base); an exclusion that removes nothing
    /// is an error, never a no-op. Empty when no `except` is written.
    pub except: Vec<GroupMember>,
    /// `may_be_empty` suffix — the explicit opt-out from the
    /// vacuity guard, for groups that are legitimately empty in
    /// some configurations.
    pub may_be_empty: bool,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #2231: the `///` doc comment before it.
    pub doc: Doc,
}

/// F.69 (GH #2223): the base of a group declaration — the set its
/// members are taken from before any `except`.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupBase {
    /// `group g = { … }`: the braces list is the set.
    Members,
    /// `group g = program except { … }`: the built-in group.
    Program,
    /// `group g = other except { … }`: a declared group, by name.
    Group(Ident),
}

impl GroupDecl {
    /// Whether the declaration is a set difference (`except` written).
    pub fn is_difference(&self) -> bool {
        !self.except.is_empty()
    }

    /// The right-hand side as written, for diagnostics and the model's
    /// authored spelling: `{ a, b }`, `program except { c }`,
    /// `g except { c, d }`.
    pub fn set_display(&self) -> String {
        let list = |ms: &[GroupMember]| -> String {
            format!(
                "{{ {} }}",
                ms.iter().map(GroupMember::display).collect::<Vec<_>>().join(", ")
            )
        };
        let base = match &self.base {
            GroupBase::Members => list(&self.members),
            GroupBase::Program => PROGRAM_GROUP.to_string(),
            GroupBase::Group(g) => g.name.clone(),
        };
        if self.except.is_empty() {
            base
        } else {
            format!("{base} except {}", list(&self.except))
        }
    }
}

/// GH #409: a named, composable claimset.
#[derive(Debug, Clone, PartialEq)]
pub struct ConstitutionDecl {
    pub name: Ident,
    /// Bases, in `extends A, B` order. Composition is union; a
    /// diamond (two bases sharing one) contributes each clause once,
    /// deduped by (origin constitution, claim name).
    pub extends: Vec<Ident>,
    pub entries: Vec<ClaimDecl>,
    pub span: Span,
    /// GH #2231: the `///` doc comment before it.
    pub doc: Doc,
}

/// The declaring seed fixes the namespace of a qualified member
/// before the build combines rename tables from other seeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupHead {
    /// A parsed path, before name resolution.
    Unbound,
    /// An import alias declared by this seed.
    Alias,
    /// A non-alias, including an unresolved name or a bound receiver.
    Local,
}

/// One group member: a qualified name (`Triage`, `delta::Triage`)
/// or a trailing glob over a closed declared set (`delta::*`).
///
/// The glob is enumeration, not a pattern language: it expands to
/// the declared decls of the named import alias, trailing-only and
/// single-segment — deliberately mirroring the trailing-`**` rule
/// for bus subjects. No infix globs, no partial-name matching.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupMember {
    /// Path segments before any glob; at least one.
    pub segments: Vec<Ident>,
    /// True when the member ends in `::*`.
    pub glob: bool,
    /// True for `role NAME`: `segments` is the one role name, and the
    /// member is the handlers of the surface rows a holder of the role
    /// may call (docs/src/claims.md § `group`).
    pub role: bool,
    /// Namespace of the first segment, for members and exclusions alike.
    pub head: GroupHead,
    pub span: Span,
}

impl GroupMember {
    /// Bind even an invalid path in its own seed. Return the owner of
    /// a local method for the caller to resolve against declarations.
    pub fn bind_head(&mut self, imported: bool) -> Option<&mut Ident> {
        if self.role || (!self.glob && self.segments.len() < 2) {
            return None;
        }
        self.head = if imported { GroupHead::Alias } else { GroupHead::Local };
        if !imported && !self.glob && self.segments.len() == 2 {
            return self.segments.first_mut();
        }
        None
    }

    /// The member as written, for diagnostics.
    pub fn display(&self) -> String {
        if self.role {
            return format!("role {}", self.segments[0].name);
        }
        let mut s = self
            .segments
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if self.glob {
            s.push_str("::*");
        }
        s
    }
}

/// GH #382 phase 1: the `claims { }` main-locus member — named,
/// bundle-level sentences over the program graph. Completes the
/// main block family: `params` (who exists), `placement` (where),
/// `bindings` (the boundary), `bus` (its edges), `claims` (what
/// must be true of the assembled whole). The distinction from the
/// existing members is constructive vs restrictive — the others
/// make the system be some way; claims refuse systems that are
/// not. Static; lowers to zero code (like `placement`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimsBlock {
    pub entries: Vec<ClaimDecl>,
    /// GH #409: `adopt Core;` lines. A constitution is authored once,
    /// outside any main, and every entrypoint adopting it is checked
    /// against every clause — evaluated HERE, in this main's closed
    /// world, because that is the only place a world IS closed.
    /// Authoring is shared; evaluation is not.
    pub adopts: Vec<Ident>,
    /// #392 thread 2: true iff this block arrived through the
    /// import pipeline — set by the mangle stage, which by
    /// definition only touches imported seeds. The seed merge
    /// flattens imported items into the closing program, so
    /// syntactic position alone cannot tell a library's traveling
    /// block from a closing seed's (illegal) top-level one; this
    /// marker can. Parse always produces `false`.
    pub lib_tier: bool,
    pub span: Span,
}

/// One named claim: `iso_dg: forbid reaches(a, b) via { calls };`.
/// The name is the contract-of-record — what a violation, a CI
/// check, and (later) the topology artifact display.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimDecl {
    pub name: Ident,
    pub form: ClaimForm,
    pub span: Span,
    /// GH #2231: the `///` doc comment before it, a constitution's
    /// entry or a main's: the claim's sentence of intent. No part of
    /// the law: a claim's identity is its form's.
    pub doc: Doc,
}

/// The claim verbs (#382 build order, phases 1–5).
#[derive(Debug, Clone, PartialEq)]
pub enum ClaimForm {
    /// A contextual predicate. Keep the identifier spans for module renames
    /// and diagnostics. The model owns the closed, typed proof vocabulary.
    Proof {
        predicate: Ident,
        groups: Vec<Ident>,
        topics: Vec<TopicRef>,
        operand: Option<Ident>,
        number: Option<i64>,
        formula: Option<Box<Expr>>,
        /// A standalone proposition carries no executable expression sites
        /// outside its ordinary atomic terms.
        proposition: Option<Box<ClaimProposition>>,
    },
    /// `forbid reaches(SRC, DST) [via { calls, bus }] [during P]
    /// [avoiding G]` — absence under closure. No path from any
    /// element of SRC to any element of DST through the permitted
    /// edge relations. The default (`via` absent) is the FULL
    /// composition — more edges, the conservative direction.
    /// `during P` restricts sources to the named lifecycle phase /
    /// method of each source locus; `avoiding G` masks the named
    /// group's vertices out of the walk, which makes it the
    /// interposition form ("every path passes through the gate" =
    /// no path exists that avoids it).
    ForbidReaches {
        src: ClaimSet,
        dst: ClaimSet,
        /// Follow call edges. Default true.
        via_calls: bool,
        /// Follow bus edges (publish ∘ subscribe). Default true.
        via_bus: bool,
        /// `during <phase>` — restrict source roots to this phase.
        during: Option<Ident>,
        /// `avoiding <group>` — vertex mask for the walk.
        avoiding: Option<Ident>,
    },
    /// F.69 (GH #2224): `forbid builds(G, Type { field, … });` — no
    /// literal of the named type in a body of `G` (transitively through
    /// calls, as `reaches` walks, and into the loci those bodies build)
    /// sets any of the named fields. A set is an explicit field of the
    /// literal, or a later assignment to the field through a receiver the
    /// walk can type as the named type; the type's own defaults are the
    /// type's, never the literal's. Fail-closed: a callee the walk cannot
    /// resolve, an assignment through a receiver it cannot type, a literal
    /// whose type it cannot resolve, or a standard-library locus literal
    /// setting a named field (an interior whose defaults it cannot see)
    /// leaves the claim `uncertified`, naming the site and why.
    ForbidBuilds {
        group: Ident,
        /// The type as written: `BodyReader`, `std::http::BodyReader`,
        /// `app::Credential`.
        ty: QualifiedName,
        /// The fields the literal must not set; at least one.
        fields: Vec<Ident>,
    },
    /// F.69 (GH #2226): `forbid flows(Source, args(Sinks));` — explicit
    /// information flow of the mediation kind: along every path the call
    /// walk follows, no value data-dependent on the source (a type's
    /// field, `Request.prompt`, or a whole type, `Credential`) is passed
    /// as an argument (or a receiver) to a member of the sink group.
    /// Data dependence is the model's `flow_edges` (an assignment, a field
    /// read, string building and formatting, a call's return of a
    /// dependent argument, a method on a dependent receiver), crossed at a
    /// call by the callee's summary. Fail-closed: a value that reaches a
    /// place the walk does not follow (a field of the locus, a write
    /// through a parameter, a bus hop's payload, a form's cell), a call it
    /// cannot resolve, or a value the checker left untyped leaves the
    /// claim `uncertified`, naming the site and why. Control dependence
    /// and timing are out of scope.
    ForbidFlows {
        /// The source type as written: `Request`, `std::secret::Credential`,
        /// `app::Request`.
        ty: QualifiedName,
        /// The source field (`Request.prompt`); `None` for a whole type.
        field: Option<Ident>,
        /// The sink group: a group operand, or a stdlib module written
        /// inline (`args(std::log::*)`), the group of that one member,
        /// named by its spelling.
        sinks: Ident,
    },
    /// `only edges SRC -> DST { publish T; subscribe T; ... }` —
    /// isolation with an exhaustive grant enumeration: every DIRECT
    /// edge from SRC to DST must match a granted line. A grant is a
    /// bus edge named by its topic; `publish T` and `subscribe T`
    /// admit the same edge (the verb names which end's declaration
    /// is the granted, reviewable line). Call edges are not
    /// grantable — a direct call across the boundary is always an
    /// un-granted edge. Transitive paths through third parties are
    /// `forbid reaches` territory; this form constrains the
    /// boundary itself.
    OnlyEdges {
        src: Ident,
        dst: Ident,
        grants: Vec<EdgeGrant>,
    },
    /// `bound C <= N on paths from G;` — the `@budget` semiring
    /// behind a claims surface: sum of C-carrying sites along a
    /// path, max at joins, must not exceed N on any path from any
    /// fn in G. A cycle, loop-nested carrier, or indirect call on
    /// a path is Unbounded and violates. v1: C is a user-declared
    /// class (built-ins keep their `@budget` spellings).
    Bound {
        class: EffectClass,
        /// The class name as written, for diagnostics.
        class_name: String,
        class_span: Span,
        limit: u64,
        from: Ident,
    },
    /// `require subscribes(some G, topic T);` /
    /// `require publishes(some G, topic T);` — existence: at least
    /// one member of G subscribes (publishes) T.
    Require {
        publishers: bool,
        group: Ident,
        topic: TopicRef,
    },
    /// GH #436: `require sealed(all G);` — every locus in `G` is
    /// declared `@sealed`, so its state is readable only from inside
    /// it.
    ///
    /// Sealing is otherwise per-locus discipline, which is exactly
    /// the thing a security baseline cannot rely on: one unsealed
    /// member of a vault group is the whole hole. This is the form
    /// that lets a constitution demand confinement across a group
    /// rather than hoping every author remembered.
    ///
    /// `all`, not `some` — the other `require` forms ask whether an
    /// endpoint exists anywhere in the group; this one is a universal
    /// over its members, so the quantifier is spelled differently on
    /// purpose.
    RequireSealed { group: Ident },
    /// F.69 (GH #2227): `require listens(all G, loopback);` — every
    /// listener a member of `G` binds (a `std::http::Server`, a
    /// `std::io::tcp::Listener` or `Acceptor`, a `std::io::udp::Reader`,
    /// a `std::io::udp::bind` call, the transport of an `api::serve`
    /// site) has an address that is a compile-time constant in the
    /// named class: `loopback` is `127.0.0.0/8`, `::1`, `localhost` or
    /// a Unix socket path. An address the checker cannot prove constant
    /// (a parameter, an argument, the environment) leaves the claim
    /// `uncertified`, naming the listener and why — a program that wants
    /// a configurable bind address has to say so in its law.
    ///
    /// `all`, as `require sealed`: a universal over the group's
    /// listeners. A member that listens nowhere satisfies it, which is
    /// what "only the api is exposed" over `program except { api }`
    /// needs.
    RequireListens { group: Ident, class: Ident },
    /// GH #436: `require attributed(all syscall);` — every user fn
    /// that DIRECTLY performs an operation of the named built-in class
    /// carries at least one user-declared effect class.
    ///
    /// Attribution, which is orthogonal to interposition. `forbid
    /// reaches(app, effects(syscall)) avoiding gate` constrains WHERE
    /// the boundary is crossed and says nothing about what any given
    /// crossing is FOR; this says every crossing names a purpose and
    /// says nothing about where it happens. Neither implies the
    /// other, and a hybrid architecture wants both.
    ///
    /// DIRECT, not transitive, and that is load-bearing: transitively
    /// every caller downstream of one labelled fn inherits the label
    /// and passes, which would make the check nearly vacuous. The
    /// attribution point is the site where the boundary is crossed.
    ///
    /// Also a universal over the whole closed world rather than over
    /// a group, so a locus written next month is covered without
    /// anyone editing the claim — the coverage hole an `avoiding`
    /// claim scoped to a group necessarily has.
    RequireAttributed { class_name: Ident },
    /// `cover topic in seed(a): subscribed_by(some G);` — bounded
    /// universal: every topic declared in the seed imported as `a`
    /// has a subscriber in G. A seed with no topics is a vacuity
    /// error.
    Cover { alias: Ident, group: Ident },
    /// `cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G);`
    /// — routing coverage and exclusivity: for every permitted key of
    /// the keyed topic, exactly one registration of group G receives
    /// it. `range` states the permitted integer interval (inclusive);
    /// without it the permitted keys are what the topic's publish
    /// sites can produce.
    RouteCoverage {
        topic: TopicRef,
        range: Option<(i64, i64)>,
        group: Ident,
    },
    /// `require no_silent_loss(topic T);` — no boundary on the route
    /// `T` is configured to discard silently: no `on_unmatched:
    /// swallow`, no shedding subscriber queue, no `or discard` send,
    /// no lossy binding. A refusal the sender observes is not a
    /// silent discard; a custom refusal handler is unproven.
    RequireNoSilentLossTopic { topic: TopicRef },
    /// `require no_silent_loss(all G);` — the same policy over every
    /// route a member of G publishes or subscribes.
    RequireNoSilentLossGroup { group: Ident },
    /// `require separate_domains(all A, all B);` — every realized
    /// member of A executes in a different domain from every member
    /// of B. Both groups must have a known, nonempty population.
    RequireSeparateDomains { left: Ident, right: Ident },
    /// `count publishers(topic T) == N;` (`<=`, `>=`) — the
    /// cardinality family: exactly-one-publisher is the invariant
    /// behind every single-writer pattern. Counts distinct loci.
    Count {
        publishers: bool,
        topic: TopicRef,
        cmp: CountCmp,
        n: u64,
    },
    /// F.69 (LN4): a temporal claim over the program's transition system
    /// (spec/verification.md § The transition system): `require
    /// always(P)`, `require before(e₁, e₂)`, `forbid concurrent(e₁, e₂)`,
    /// each with an optional `invariant Q` — the inductive invariant the
    /// claim is proved through, a Hale predicate the compiler checks (it
    /// holds at the start, every step keeps it, and it implies the claim).
    Temporal {
        form: TemporalForm,
        invariant: Option<TPred>,
    },
}

/// F.69 (LN4): the temporal claim forms.
#[derive(Debug, Clone, PartialEq)]
pub enum TemporalForm {
    /// `require always(P)`: `P` holds at every state the program passes
    /// through.
    Always(TPred),
    /// `require before(e₁, e₂)`: wherever `e₂` has happened, `e₁` has.
    Before(TCount, TCount),
    /// `forbid concurrent(e₁, e₂)`: no state has a step of each enabled.
    Concurrent(TCount, TCount),
    /// `require eventually(P) under fair(G) [decreases V]`: from every
    /// reachable state where the static tower is born, every run fair to
    /// `G`'s steps reaches a state where `P` holds — proved through the
    /// ranking `V`.
    Eventually { pred: TPred, fair: Ident, decreases: Option<TLin> },
    /// `require conserves(C) across G`: every step of `G` leaves `C`
    /// where it was.
    Conserves { count: TLin, across: Ident },
}

/// A predicate over the counters: atoms joined by `and`.
#[derive(Debug, Clone, PartialEq)]
pub struct TPred {
    pub atoms: Vec<TAtom>,
    pub span: Span,
}

/// `lhs ⋈ rhs`, each side a linear expression over the counts.
#[derive(Debug, Clone, PartialEq)]
pub struct TAtom {
    pub lhs: TLin,
    pub cmp: TCmp,
    pub rhs: TLin,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TCmp {
    Le,
    Lt,
    Ge,
    Gt,
    Eq,
}

impl TCmp {
    pub fn as_str(self) -> &'static str {
        match self {
            TCmp::Le => "<=",
            TCmp::Lt => "<",
            TCmp::Ge => ">=",
            TCmp::Gt => ">",
            TCmp::Eq => "==",
        }
    }
}

/// `c₁·count₁ + c₂·count₂ + … + k`, as written (a `-` term carries a
/// negative coefficient).
#[derive(Debug, Clone, PartialEq)]
pub struct TLin {
    pub terms: Vec<(i64, TCount)>,
    pub konst: i64,
    pub span: Span,
}

/// What a count counts (F.69, LN4): a counter family of the transition
/// system, summed over what its operand selects. An event (`birth(G)`,
/// `publish(topic T)`, `deliver(topic T at G)`, `run(G)`,
/// `teardown(G)`) is the count of its occurrences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TCountKind {
    /// `published(topic T)` / `publish(topic T)`.
    Published,
    /// `pending(topic T [at G])`.
    Pending,
    /// `delivered(topic T [at G])` / `deliver(topic T [at G])`.
    Delivered,
    /// `sending(topic T [at G])`: sends of `T` a step (of a locus of `G`)
    /// has begun and not yet made — a handler's replies in flight.
    Sending,
    /// `born(G)` / `birth(G)`.
    Born,
    /// `ran(G)` / `run(G)`.
    Ran,
    /// `ended(G)` / `teardown(G)`.
    Ended,
    /// `tokens(topic T [at G])`: the messages of `T` in flight — pending
    /// in a subscription, or begun and not yet sent (`pending` plus
    /// `sending`).
    Tokens,
}

impl TCountKind {
    /// The count's word.
    pub fn word(self) -> &'static str {
        match self {
            TCountKind::Published => "published",
            TCountKind::Pending => "pending",
            TCountKind::Delivered => "delivered",
            TCountKind::Sending => "sending",
            TCountKind::Born => "born",
            TCountKind::Ran => "ran",
            TCountKind::Ended => "ended",
            TCountKind::Tokens => "tokens",
        }
    }

    /// The event's word, for the kinds that count an event.
    pub fn event_word(self) -> Option<&'static str> {
        match self {
            TCountKind::Published => Some("publish"),
            TCountKind::Pending => None,
            TCountKind::Delivered => Some("deliver"),
            TCountKind::Sending => None,
            TCountKind::Born => Some("birth"),
            TCountKind::Ran => Some("run"),
            TCountKind::Ended => Some("teardown"),
            TCountKind::Tokens => None,
        }
    }

    /// Whether the operand is a topic (else a group).
    pub fn takes_topic(self) -> bool {
        matches!(self, TCountKind::Published | TCountKind::Pending | TCountKind::Delivered | TCountKind::Sending | TCountKind::Tokens)
    }
}

/// One count: its kind, the topic it counts on (the message counts), and
/// the group it is summed over (`at G` for a message count, the operand
/// of a locus count).
#[derive(Debug, Clone, PartialEq)]
pub struct TCount {
    pub kind: TCountKind,
    /// Written as an event (`birth(G)`) rather than a count (`born(G)`).
    pub event: bool,
    pub topic: Option<TopicRef>,
    pub group: Option<Ident>,
    pub span: Span,
}

impl TCount {
    /// The count as written.
    pub fn display(&self) -> String {
        let word = if self.event { self.kind.event_word().unwrap_or(self.kind.word()) } else { self.kind.word() };
        let mut inner = String::new();
        if let Some(t) = &self.topic {
            inner.push_str(&format!("topic {}", t.display()));
            if let Some(g) = &self.group {
                inner.push_str(&format!(" at {}", inline_difference_display(&g.name)));
            }
        } else if let Some(g) = &self.group {
            inner.push_str(&inline_difference_display(&g.name));
        }
        format!("{word}({inner})")
    }
}

impl TLin {
    /// The expression as written, normalized: `2 * born(G) + 1`.
    pub fn display(&self) -> String {
        let mut out = String::new();
        for (i, (c, t)) in self.terms.iter().enumerate() {
            // `unsigned_abs`: `i64::MIN`'s magnitude has no `i64`.
            let (sign, mag) = if *c < 0 { ("-", c.unsigned_abs()) } else { ("+", c.unsigned_abs()) };
            if i == 0 {
                if sign == "-" {
                    out.push('-');
                }
            } else {
                out.push_str(&format!(" {sign} "));
            }
            if mag != 1 {
                out.push_str(&format!("{mag} * "));
            }
            out.push_str(&t.display());
        }
        if self.terms.is_empty() {
            out.push_str(&self.konst.to_string());
        } else if self.konst != 0 {
            out.push_str(&format!(" {} {}", if self.konst < 0 { "-" } else { "+" }, self.konst.unsigned_abs()));
        }
        out
    }

    /// Every count it names.
    pub fn counts(&self) -> impl Iterator<Item = &TCount> {
        self.terms.iter().map(|(_, t)| t)
    }

    pub fn counts_mut(&mut self) -> impl Iterator<Item = &mut TCount> {
        self.terms.iter_mut().map(|(_, t)| t)
    }
}

impl TPred {
    pub fn display(&self) -> String {
        self.atoms
            .iter()
            .map(|a| format!("{} {} {}", a.lhs.display(), a.cmp.as_str(), a.rhs.display()))
            .collect::<Vec<_>>()
            .join(" and ")
    }

    pub fn counts(&self) -> Vec<&TCount> {
        self.atoms.iter().flat_map(|a| a.lhs.counts().chain(a.rhs.counts())).collect()
    }

    pub fn counts_mut(&mut self) -> Vec<&mut TCount> {
        self.atoms.iter_mut().flat_map(|a| a.lhs.counts_mut().chain(a.rhs.counts_mut())).collect()
    }
}

impl TemporalForm {
    /// The verb and its parenthesized operands, as written.
    pub fn display(&self) -> String {
        match self {
            TemporalForm::Always(p) => format!("require always({})", p.display()),
            TemporalForm::Before(a, b) => format!("require before({}, {})", a.display(), b.display()),
            TemporalForm::Concurrent(a, b) => format!("forbid concurrent({}, {})", a.display(), b.display()),
            TemporalForm::Eventually { pred, fair, decreases } => {
                let mut out = format!("require eventually({}) under fair({})", pred.display(), inline_difference_display(&fair.name));
                if let Some(v) = decreases {
                    out.push_str(&format!(" decreases {}", v.display()));
                }
                out
            }
            TemporalForm::Conserves { count, across } => {
                format!("require conserves({}) across {}", count.display(), inline_difference_display(&across.name))
            }
        }
    }

    /// The groups the form names beside its counts' (`fair(G)`, `across
    /// G`).
    pub fn groups(&self) -> Vec<&Ident> {
        match self {
            TemporalForm::Eventually { fair, .. } => vec![fair],
            TemporalForm::Conserves { across, .. } => vec![across],
            _ => Vec::new(),
        }
    }

    pub fn groups_mut(&mut self) -> Vec<&mut Ident> {
        self.parts_mut().1
    }

    /// Every count and every group of the form, at once.
    pub fn parts_mut(&mut self) -> (Vec<&mut TCount>, Vec<&mut Ident>) {
        match self {
            TemporalForm::Always(p) => (p.counts_mut(), Vec::new()),
            TemporalForm::Before(a, b) | TemporalForm::Concurrent(a, b) => (vec![a, b], Vec::new()),
            TemporalForm::Eventually { pred, fair, decreases } => {
                let mut v = pred.counts_mut();
                if let Some(d) = decreases {
                    v.extend(d.counts_mut());
                }
                (v, vec![fair])
            }
            TemporalForm::Conserves { count, across } => (count.counts_mut().collect(), vec![across]),
        }
    }

    /// Every count of the form, in source order.
    pub fn counts(&self) -> Vec<&TCount> {
        match self {
            TemporalForm::Always(p) => p.counts(),
            TemporalForm::Before(a, b) | TemporalForm::Concurrent(a, b) => vec![a, b],
            TemporalForm::Eventually { pred, decreases, .. } => {
                let mut v = pred.counts();
                if let Some(d) = decreases {
                    v.extend(d.counts());
                }
                v
            }
            TemporalForm::Conserves { count, .. } => count.counts().collect(),
        }
    }

    pub fn counts_mut(&mut self) -> Vec<&mut TCount> {
        match self {
            TemporalForm::Always(p) => p.counts_mut(),
            TemporalForm::Before(a, b) | TemporalForm::Concurrent(a, b) => vec![a, b],
            TemporalForm::Eventually { pred, decreases, .. } => {
                let mut v = pred.counts_mut();
                if let Some(d) = decreases {
                    v.extend(d.counts_mut());
                }
                v
            }
            TemporalForm::Conserves { count, .. } => count.counts_mut().collect(),
        }
    }
}

impl ClaimForm {
    /// F.69 (LN4): every count of a temporal claim, its invariant's
    /// included; none for another form.
    pub fn temporal_counts(&self) -> Vec<&TCount> {
        match self {
            ClaimForm::Temporal { form, invariant } => {
                let mut v = form.counts();
                if let Some(i) = invariant {
                    v.extend(i.counts());
                }
                v
            }
            _ => Vec::new(),
        }
    }

    pub fn temporal_counts_mut(&mut self) -> Vec<&mut TCount> {
        match self {
            ClaimForm::Temporal { form, invariant } => {
                let mut v = form.counts_mut();
                if let Some(i) = invariant {
                    v.extend(i.counts_mut());
                }
                v
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountCmp {
    Eq,
    Le,
    Ge,
}

impl CountCmp {
    pub fn as_str(self) -> &'static str {
        match self {
            CountCmp::Eq => "==",
            CountCmp::Le => "<=",
            CountCmp::Ge => ">=",
        }
    }
    pub fn holds(self, actual: u64, n: u64) -> bool {
        match self {
            CountCmp::Eq => actual == n,
            CountCmp::Le => actual <= n,
            CountCmp::Ge => actual >= n,
        }
    }
}

/// A topic reference in claim position: `T` or `alias::T`.
/// Qualified refs canonicalize to the mangled single segment at the
/// mangle stage (the #334 path) — claims never match topics by
/// name suffix.
#[derive(Debug, Clone, PartialEq)]
pub struct TopicRef {
    pub segments: Vec<Ident>,
    pub span: Span,
}

impl TopicRef {
    /// The ref as written, for diagnostics.
    pub fn display(&self) -> String {
        self.segments
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>()
            .join("::")
    }
}

/// One granted edge inside `only edges { ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeGrant {
    /// `publish T` when true, `subscribe T` when false. Both admit
    /// the same src→dst bus edge on T's subject; the verb names
    /// which end's declaration is the reviewable line.
    pub publish: bool,
    pub topic: TopicRef,
    pub span: Span,
}

/// A set expression in claim-argument position: a declared group
/// name, or `effects(<class>)` — every element carrying the class.
#[derive(Debug, Clone, PartialEq)]
pub enum ClaimSet {
    Group(Ident),
    /// `effects(money)` — the set of declared carriers of an
    /// effect class (an `@effects(is: {...})` frontier entry or a
    /// classified leaf). Sink form only in phase 1.
    Effects {
        class: EffectClass,
        /// The class name as written, for diagnostics.
        name: String,
        span: Span,
    },
}

impl ClaimForm {
    /// Every operand of the clause that names a group, in source
    /// order: the sets of `forbid reaches` (an `effects(C)` operand is
    /// no group), its `avoiding` gate, and each group the other forms
    /// quantify over. A `cover`'s alias names a seed, not a group.
    /// [`Self::group_operands`], to rewrite in place.
    pub fn group_operands_mut(&mut self) -> Vec<&mut Ident> {
        match self {
            ClaimForm::ForbidReaches { src, dst, avoiding, .. } => {
                let mut out = Vec::new();
                for s in [src, dst] {
                    if let ClaimSet::Group(g) = s {
                        out.push(g);
                    }
                }
                out.extend(avoiding.iter_mut());
                out
            }
            ClaimForm::OnlyEdges { src, dst, .. } => vec![src, dst],
            ClaimForm::Bound { from, .. } => vec![from],
            ClaimForm::Require { group, .. }
            | ClaimForm::RequireSealed { group }
            | ClaimForm::RequireListens { group, .. }
            | ClaimForm::ForbidBuilds { group, .. }
            | ClaimForm::ForbidFlows { sinks: group, .. }
            | ClaimForm::Cover { group, .. }
            | ClaimForm::RouteCoverage { group, .. }
            | ClaimForm::RequireNoSilentLossGroup { group } => vec![group],
            ClaimForm::RequireSeparateDomains { left, right } => vec![left, right],
            ClaimForm::Proof { groups, .. } => groups.iter_mut().collect(),
            ClaimForm::Temporal { form, invariant } => {
                let mut v: Vec<&mut Ident> = Vec::new();
                let (counts, groups) = form.parts_mut();
                for c in counts {
                    if let Some(g) = c.group.as_mut() {
                        v.push(g);
                    }
                }
                if let Some(i) = invariant {
                    for c in i.counts_mut() {
                        if let Some(g) = c.group.as_mut() {
                            v.push(g);
                        }
                    }
                }
                v.extend(groups);
                v
            }
            ClaimForm::RequireAttributed { .. }
            | ClaimForm::RequireNoSilentLossTopic { .. }
            | ClaimForm::Count { .. } => Vec::new(),
        }
    }

    pub fn group_operands(&self) -> Vec<&Ident> {
        match self {
            ClaimForm::ForbidReaches { src, dst, avoiding, .. } => {
                let mut out = Vec::new();
                for s in [src, dst] {
                    if let ClaimSet::Group(g) = s {
                        out.push(g);
                    }
                }
                out.extend(avoiding.iter());
                out
            }
            ClaimForm::OnlyEdges { src, dst, .. } => vec![src, dst],
            ClaimForm::Bound { from, .. } => vec![from],
            ClaimForm::Require { group, .. }
            | ClaimForm::RequireSealed { group }
            | ClaimForm::RequireListens { group, .. }
            | ClaimForm::ForbidBuilds { group, .. }
            | ClaimForm::ForbidFlows { sinks: group, .. }
            | ClaimForm::Cover { group, .. }
            | ClaimForm::RouteCoverage { group, .. }
            | ClaimForm::RequireNoSilentLossGroup { group } => vec![group],
            ClaimForm::RequireSeparateDomains { left, right } => vec![left, right],
            ClaimForm::Proof { groups, .. } => groups.iter().collect(),
            ClaimForm::Temporal { form, .. } => {
                let mut v: Vec<&Ident> = self.temporal_counts().into_iter().filter_map(|c| c.group.as_ref()).collect();
                v.extend(form.groups());
                v
            }
            ClaimForm::RequireAttributed { .. }
            | ClaimForm::RequireNoSilentLossTopic { .. }
            | ClaimForm::Count { .. } => Vec::new(),
        }
    }
}

impl ClaimSet {
    pub fn display(&self) -> String {
        match self {
            // F.69 (GH #2223): an inline difference reads as written.
            ClaimSet::Group(i) => inline_difference_display(&i.name),
            ClaimSet::Effects { name, .. } => {
                format!("effects({})", name)
            }
        }
    }
    pub fn span(&self) -> Span {
        match self {
            ClaimSet::Group(i) => i.span,
            ClaimSet::Effects { span, .. } => *span,
        }
    }
}

/// `topic Foo [: Parent] { payload: T; subject: "..."; }` — names
/// a typed bus channel.
///
/// Phase 1 carried only `payload`. Phase 2 adds:
///   - **`subject:`** — explicit wire-format string. When omitted,
///     defaults to the topic's local name (composed with parent's
///     subject when nested).
///   - **`: Parent`** — declarative parent topic, builds the
///     hierarchical tree the closed-world topology analysis
///     consumes (per The Design / vertical-only-flow). Wire
///     subject derives from the parent chain.
///
/// Phase 3 will add `transport:` classification once stdlib's
/// `interface Transport` is in place; for now external-vs-intra
/// is derived purely from `main.bindings`.
#[derive(Debug, Clone, PartialEq)]
pub struct TopicDecl {
    pub name: Ident,
    /// GH #1107: the author-facing spelling of an imported topic
    /// (`lib::Orders`) once the cross-seed rename has mangled `name`;
    /// `None` for a topic the seed declares itself. The api
    /// description names topics by it.
    pub display: Option<String>,
    /// Optional declarative parent — `topic Login : Events { ... }`.
    /// `None` means this topic is at the root of its tree. Resolution
    /// looks the parent up by name; cycles are rejected.
    pub parent: Option<Ident>,
    /// Required: the payload type carried by this topic. Every
    /// subscriber's handler must take a single param of this type;
    /// every publisher's `Foo <- expr` must produce this type.
    pub payload: TypeExpr,
    /// Optional explicit wire subject. When `None`, defaults to
    /// the topic's local name (joined with parent's subject path
    /// at desugar time).
    pub subject: Option<String>,
    /// Routing-key field (Phase 3 — `spec/semantics.md` §
    /// "Phase 3: routing keys"). When `Some`, the bus shards
    /// dispatch by the named payload field's value at the
    /// `(subject, key)` granularity. Field must exist on
    /// `payload` and resolve to an int-shaped scalar at
    /// typecheck. When `None`, the topic is unkeyed and behaves
    /// as it has since Phase 1.
    pub keyed_by: Option<Ident>,
    /// GH #255 phase 2: `bounded(N);` — the publisher-facing
    /// refusal capacity. Uniform per-subscriber in-flight cap on
    /// this topic's queued deliveries. Requires `on_full:` (v1:
    /// `fail`) — a topic bound without a declared policy is
    /// rejected at typecheck.
    pub bounded: Option<(i64, Span)>,
    /// GH #255 phase 2: `on_full: fail;` — publishes to this
    /// topic become refusal-fallible: every send site must carry
    /// an `or` disposition (raise / discard / handler(err) /
    /// fail <p> / wait). v1 has exactly one topic-level policy
    /// (`fail`); consumer-side shedding lives on the subscribe
    /// declaration instead.
    pub on_full_fail: Option<Span>,
    /// Behavior when a keyed publish finds no subscriber whose
    /// `where key == X` filter matches. `None` is equivalent to
    /// `Some(Swallow)` (the default; matches today's no-subscriber
    /// semantics on unkeyed topics). Has no meaning on unkeyed
    /// topics — typecheck rejects.
    pub on_unmatched: Option<UnmatchedPolicy>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// shm-ring-interop Proposal B: a declared byte layout for an
/// externally-defined SHM broadcast ring. Members are parsed
/// loosely (idents + ints); the layout *contract* — known reprs /
/// orderings / framing kinds, sane offsets — is enforced in
/// `hale-types::check`. See `notes/binary-shm-ring-interop.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct RingLayoutDecl {
    pub name: Ident,
    /// `magic 0x...;` — expected header magic (None = unchecked).
    pub magic: Option<i64>,
    /// `data_at OFF;` — first-record byte offset.
    pub data_at: Option<i64>,
    /// Header scalar fields: `name [expect] at OFF : repr;`.
    pub scalars: Vec<RingScalarField>,
    /// `cursor [name] { attr value; ... }` (one or more).
    pub cursors: Vec<RingCursorBlock>,
    /// `framing KIND { attr value; ... }`.
    pub framing: Option<RingFramingBlock>,
    /// `overflow KIND;`.
    pub overflow: Option<Ident>,
    pub span: Span,
}

/// A header scalar: `version 1 at 8 : u32;` — name `version`, an
/// optional validated `expect` value (1), byte offset (8), and a
/// width/repr token (`u32`). The repr is a layout token, not a Hale
/// `TypeExpr`, so it's an `Ident` checked against a known set.
#[derive(Debug, Clone, PartialEq)]
pub struct RingScalarField {
    pub name: Ident,
    pub expect: Option<i64>,
    pub at: i64,
    pub repr: Ident,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RingCursorBlock {
    /// `cursor published { ... }` → Some("published"); bare
    /// `cursor { ... }` → None.
    pub name: Option<Ident>,
    pub attrs: Vec<RingAttr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RingFramingBlock {
    /// `byte_records` | `slots`.
    pub kind: Ident,
    pub attrs: Vec<RingAttr>,
    pub span: Span,
}

/// A `key value;` pair inside a `cursor`/`framing` block, e.g.
/// `at 64`, `repr atomic_u64`, `len_prefix u32`, `align 8`.
#[derive(Debug, Clone, PartialEq)]
pub struct RingAttr {
    pub key: Ident,
    pub value: RingAttrValue,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RingAttrValue {
    Ident(Ident),
    Int(i64),
}

/// Routing-key `on_unmatched` policy. See `spec/semantics.md`
/// § "Phase 3: routing keys".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmatchedPolicy {
    /// Drop the message silently. Diag visible only with
    /// `LOTUS_BUS_LOG_UNMATCHED=1`. Default when omitted.
    Swallow,
    /// Publish becomes a fallible expression. Caller must use
    /// `or raise` / `or handler(err)` / `or discard`.
    Fail,
    /// At least one `where key == _` subscriber on the subject
    /// catches the unmatched message. Resolve-time check
    /// enforces.
    Fallback,
}

/// FUv0.8.2 #7 (2026-05-25): `target <name> { <cap>, ... }`.
///
/// `name` is a substrate identifier — `browser-js`, `native`,
/// `wasm`, `embedded`, etc. The compiler doesn't enforce a
/// closed set; downstream tooling (codegen, the LSP) maps
/// recognized names to runtime backends.
///
/// `capabilities` is a list of dotted-path capability names:
/// `time.monotonic`, `gfx.canvas2d`, `arenas.epoch_view`. The
/// dot-separated form is structural — the resolver can map
/// each capability to a set of stdlib paths it gates
/// (e.g. `time.monotonic` → `std::time::monotonic`). v0.2
/// ships the AST + parser surface; the actual gate
/// (rejecting programs that reach beyond the target's
/// capability profile) is a v0.3 typecheck pass.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetDecl {
    pub name: Ident,
    pub capabilities: Vec<Capability>,
    pub span: Span,
    /// True when `--wrap-main` injected it (`desugar::wrap_main_as_wasm_export`).
    /// An injected declaration is a consequence of the configured
    /// target and never selects one: the effective target reads only a
    /// written declaration.
    pub synthesized: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Capability {
    /// Dot-separated path segments, e.g. `["time", "monotonic"]`.
    pub segments: Vec<Ident>,
    pub span: Span,
}

/// Structural interface — a named set of method signatures. Any
/// locus that declares the same set of methods (by name + arity
/// + types) implicitly satisfies the interface; no `impl I for L`
/// declaration. Cross-locus polymorphism uses fat-pointer
/// dispatch (data + vtable). Interfaces are the v0 answer to
/// the Sink-as-tagged-locus friction. Per spec/design-rationale.md
/// F.20.
#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceDecl {
    pub name: Ident,
    /// Method signatures the interface requires. Order is
    /// significant — vtable layout follows declaration order
    /// so that `vtable[i]` corresponds to `methods[i]`. Method
    /// bodies are not allowed (no default methods at v0).
    pub methods: Vec<InterfaceMethodSig>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceMethodSig {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// GH #732: `fallible(E)` after the return type. A call through
    /// the interface carries the error channel, as a direct call on
    /// a fallible method does.
    pub fallible: Option<TypeExpr>,
    pub span: Span,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocusDecl {
    pub name: Ident,
    /// GH #1104 piece 5: the locus came in through an `import`. Set by
    /// the cross-seed rename pass (its mangled name is a rename
    /// target). A surface is named by its rows, so an imported seed's
    /// loci are on the application's API only through the surface its
    /// import alias names.
    pub imported: bool,
    /// GH #1137: an imported locus's name as its importer spells it
    /// (`api::Commands`), set with `imported`; the api description names
    /// a served locus by it.
    pub display: Option<String>,
    /// Phase 2: when set, this locus is the binary's entry point —
    /// `main locus App { ... }`. Carries `bindings { }`
    /// configuration for cross-process topics. Exactly one
    /// `main locus` per binary (validated downstream); a
    /// non-main locus carrying a `bindings { }` block is a
    /// parse error.
    pub is_main: bool,
    /// WASM entry-inversion (2026-06-16): `@export locus L { ... }`
    /// marks the persistent singleton "app" of a wasm program. It is
    /// instantiated once by the synthesized `_hale_start` (birth only,
    /// never dissolved), its self-pointer stashed in a global, and its
    /// non-fallible `fn` methods emitted as wasm export wrappers so the
    /// JS host can drive it. State lives in the locus's params and
    /// survives across calls. A no-op on native builds.
    pub export: bool,
    /// m63: optional generic param list on the locus
    /// declaration. `locus Cache<K, V> { ... }` parses to a
    /// non-empty Vec; non-generic loci leave this empty.
    /// Codegen monomorphizes on use sites — generic templates
    /// emit no LLVM IR directly.
    pub generics: Vec<GenericParam>,
    pub annotations: Vec<LocusAnnotation>,
    /// v1.x-FORM-1: optional `@form(<name>, <args>...)` annotation
    /// that sits above the `locus` keyword. Picks an efficient
    /// lowering and synthesizes a standard method set. One form
    /// per locus in v1.
    pub form: Option<FormAnnotation>,
    /// F.32-2 v0.2 (2026-05-25): optional `@locality(L1|L2|L3|any)`
    /// annotation. When present, the F.32-2 working-set
    /// estimator evaluates this locus against the named cache
    /// tier's budget (or, for `any`, explicitly opts out of the
    /// global `--target-cache` gate).
    pub locality: Option<LocalityAnnotation>,
    /// GH #18 item 1 (memory-bound proofs): `@bounded locus L { ... }`
    /// opts this locus into the memory-bound proof. Its bodies are
    /// checked for unbounded allocations regardless of the
    /// `--warn-unbounded-alloc` flag — the in-source opt-in, the
    /// descent-curve dual of the whole-program survey flag. A method
    /// inside a `@bounded` locus may carry `@unbounded` to acknowledge
    /// an intentional accumulation and silence its site. A no-op on
    /// loci that allocate nothing unboundedly.
    pub bounded: bool,
    /// GH #265 step 6: `@phase_effects(...)` on this locus.
    pub phase_effects: Option<PhaseEffects>,
    /// RFC #330: `@effects(depends: {A, B})` on this locus — the
    /// COMPLETE set of subjects that may transitively reach any of
    /// its handlers, walking the bus graph BACKWARD.
    ///
    /// The dual of `causes:`. `causes:` exists because a call graph
    /// stops at a publish and the bus graph continues; nothing walked
    /// it the other way, so an independence claim between two parts
    /// of a bus graph was unenforceable — a dependence routed through
    /// one republishing intermediary is invisible in every
    /// declaration on the depending locus.
    ///
    /// Locus-level, not fn-level: dependence enters through
    /// subscriptions, which are declared per-locus, so the check is
    /// bus-graph reachability INTO the locus. A per-fn form ("the
    /// values reaching this handler originate only in these
    /// subjects") needs field-level dataflow and is out of scope.
    ///
    /// `None` = unconstrained. Opt-in: measured over a real
    /// application, transitivity adds nothing beyond the `bus {}`
    /// block for 87% of loci, so a mandatory form would be redundant
    /// far more often than informative.
    pub depends: Option<DependsSet>,
    /// GH #265: `@supervised` — every locus in this subtree must
    /// have a failure policy in scope. Supervision coverage as a
    /// checked property.
    pub supervised: bool,
    /// GH #436: `@sealed locus L { ... }` — this locus's `params` are
    /// readable only from inside its own methods. Others may still
    /// CALL it; they may not read its state.
    ///
    /// The confinement primitive secrets rest on. Without it a parent
    /// reads a child's params directly (`self.child.key` typechecks),
    /// so "the key never leaves the locus that owns it" is a property
    /// we check rather than one that is true. One word, opt-in, and
    /// it breaks no existing program — the `@supervised` shape.
    ///
    /// Deliberately NOT restricted: param *initialization*. A parent
    /// writing `Signer { key: … }` must hold what it passes, so a real
    /// secret should arrive inside `birth` from a vault / env / file
    /// rather than through a constructor argument. Sealing the
    /// initializer too would make the annotation unusable for
    /// ordinary configuration without buying a guarantee — the value
    /// is already in the parent's hands either way.
    pub sealed: bool,
    /// GH #1530 (fourth pass, section 3): `@repo(T) locus L { … }` —
    /// the locus is where `T`'s important state lives. The checker
    /// (`hale-types::repo_check`) holds it to the method set and the
    /// state classes; the effect family `reads(T)` … is declared by
    /// `repo_expand`.
    pub repo: Option<RepoAnnotation>,
    /// F.69 (LN4), F.41's second phase: `@runs_under(P) locus L { … }` —
    /// the principal the locus runs under, a name a `principal`
    /// declaration states. `None` inherits its owner's; the main locus's
    /// owner is the program, whose implicit principal holds every
    /// declared one (`hale-types::principals`).
    pub runs_under: Option<Ident>,
    pub members: Vec<LocusMember>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// v1.x-FORM-1: `@form(<name>, <args>...)` annotation.
///
/// Decorates a locus declaration above the `locus` keyword. The
/// `name` identifies one of the compiler-recognized forms
/// (`vec`, `hashmap`, `ring_buffer` in v1). The optional `args`
/// are keyword-style configuration the form's runtime consults
/// (e.g. `cap = 64` for `@form(ring_buffer)`); storage-discipline
/// configuration goes on capacity slot clauses instead (e.g.
/// `indexed_by name` for `@form(hashmap)`).
#[derive(Debug, Clone, PartialEq)]
pub struct FormAnnotation {
    pub name: Ident,
    pub args: Vec<FormArg>,
    pub span: Span,
}

/// F.32-2 v0.2 (2026-05-25): `@locality(L1|L2|L3|any)`
/// annotation on a locus declaration. Pins a per-locus cache-
/// tier budget that the working-set estimator evaluates
/// against. `Any` is the explicit opt-out from any global
/// `--target-cache` gate (no budget for this locus).
#[derive(Debug, Clone, PartialEq)]
pub struct LocalityAnnotation {
    pub tier: LocalityTier,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalityTier {
    L1,
    L2,
    L3,
    Any,
}

/// `@ffi("c")` annotation on a free fn declaration. Marks the fn
/// as an external C-ABI binding: parser accepts no body
/// (terminator is `;`), typechecker validates the parameter and
/// return types against the FFI-portable subset (see
/// `spec/ffi.md`), codegen emits an LLVM `declare` rather than a
/// `define`. Call sites lower as direct calls to the symbol named
/// by the fn — no `__std_*` mangling.
///
/// `abi` is currently always `"c"`; future ABIs (e.g. `"system"`
/// for Windows stdcall) would extend the set. Annotation only
/// valid on top-level free fns at Stage 1; locus methods
/// and interface signatures may not carry it.
#[derive(Debug, Clone, PartialEq)]
pub struct FfiAnnotation {
    pub abi: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormArg {
    pub name: Ident,
    pub value: Expr,
    pub span: Span,
}

/// `@repo(T)` on a locus: the type whose state it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoAnnotation {
    pub ty: Ident,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LocusAnnotation {
    Tier(i64),
    Projection(ProjectionClass),
    // F.31 (2026-05-23): schedule annotation removed from the
    // locus declaration site. Placement is a deployment seam;
    // see PlacementBlock + LocusMember::Placement.
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum ProjectionClass {
    Rich,
    Chunked,
    /// Recognition class. As a locus *annotation* the user MUST
    /// commit to a sub-mode at the declaration site
    /// (`: projection recognition(cap=N, fixed_cell)` and
    /// friends), so the variant carries Some(params). As a
    /// *type expression* (`Recognition<T>` in a signature) no
    /// allocator commitment exists at the use site, so the
    /// variant carries None. Locked 2026-05-12 per v1.x-3
    /// handoff: no default sub-mode at locus declarations; bare
    /// `: projection recognition` is a parse error.
    Recognition(Option<RecognitionParams>),
}

/// Parameters attached to a `: projection recognition(...)`
/// locus annotation. `cap` is the child-count cap; `sub_mode`
/// picks the allocator strategy. The cell stride is *not* a
/// user knob — it's derived at codegen time from the union of
/// accept-method param types on this locus. The forcing-function
/// at the surface is still: user names cap and sub-mode at the
/// declaration site (same shape as the two-channel rule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecognitionParams {
    pub cap: u64,
    pub sub_mode: RecognitionSubMode,
}

/// Storage discipline picked by the user inside
/// `recognition(cap=N, <sub_mode>)`. v1 ships `FixedCell` and
/// `SharedSlab`; `Spillover` and `SummaryOnly` parse + typecheck
/// but reject at codegen with a "v1.x pending" diagnostic
/// (mirrors the v1.x-4 / v1.x-4b surface-then-runtime split).
/// Cell stride for FixedCell / SharedSlab / Spillover is derived
/// at codegen time from accept-method param types — not a
/// user-supplied byte budget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecognitionSubMode {
    FixedCell,
    Spillover,
    SummaryOnly,
    SharedSlab,
}

/// Per-locus execution strategy. Same source, two runtime
/// shapes — substrate-invariance applied to time, kept honestly
/// bimodal: either you share a scheduler thread or you own one.
/// Anything between (the temptation called "greedy" — sharing
/// but refusing to yield) is a bimodality violation: cooperative
/// already gives handler-level atomicity (no preemption within a
/// substrate cell), so the only thing "greedy" added was "don't
/// yield BETWEEN cells either" — which means leaving the shared
/// scheduler entirely. The place you go when you leave is your
/// own thread. That's pinned. Two classes; no third position.
///
/// - `Cooperative`: shared scheduler thread; yields between
///   substrate cells (handler exits, lifecycle transitions, bus
///   dispatches, `time::sleep`). Handler bodies are atomic.
///   Default.
/// - `Pinned`: owns its own OS thread, optionally pinned to a
///   CPU core. Bus events to/from cross thread boundaries via
///   formal mailbox post. For latency-critical paths or work
///   that genuinely belongs in a deeper layer of the lotus.
///
/// m25 wires the annotation through parse / resolve. m26 ships
/// cooperative semantics (deferred bus dispatch + scheduler
/// loop). m27 ships pinned threads. m28a lifts pinned to full
/// lifecycle. m28b adds cross-thread bus mailboxes. m28c adds
/// optional `pinned(core=N)` for explicit CPU-core affinity.
/// Topology Phase 1a (2026-07-04) generalizes the single core
/// to a [`CoreSpec`] (range / set → cpuset affinity mask).
#[derive(Debug, Clone, PartialEq)]
pub enum ScheduleClass {
    Cooperative,
    /// Pinned to its own thread. Optional core selector:
    /// `Some(spec)` asks the runtime to `pthread_setaffinity_np`
    /// the spawned thread to the selected logical CPUs; `None`
    /// lets the OS scheduler pick. Spec/runtime.md::Schedule
    /// classes.
    Pinned(Option<CoreSpec>),
}

/// Topology Phase 1a (2026-07-04): the core selector on a
/// `pinned(...)` placement entry. `Single` keeps the original
/// one-core pin; `Range` / `Set` bind the thread's affinity
/// mask to a *set* of logical CPUs (the OS schedules freely
/// within the set) — the cpuset-carving building block the
/// `topology { }` DSL layers on.
///
/// Bounds are integer literals (placement is a closed-world
/// deployment seam, resolved statically), so the concrete core
/// list is known at compile time — see [`CoreSpec::expand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreSpec {
    /// `pinned(core = N)` — exactly one logical CPU.
    Single(i64),
    /// `pinned(cores = A..B)` / `pinned(cores = A..=B)`. Same
    /// inclusivity rules as expression ranges: `..` excludes
    /// `hi`, `..=` includes it.
    Range { lo: i64, hi: i64, inclusive: bool },
    /// `pinned(cores = {a, b, c})` — explicit core set.
    Set(Vec<i64>),
}

impl CoreSpec {
    /// The concrete, sorted, deduplicated list of logical CPU
    /// indices this spec selects. Empty means the spec selects
    /// no cores (e.g. `cores = 4..4`) — rejected at typecheck.
    pub fn expand(&self) -> Vec<i64> {
        match self {
            CoreSpec::Single(n) => vec![*n],
            CoreSpec::Range { lo, hi, inclusive } => {
                let hi = if *inclusive { *hi } else { hi - 1 };
                (*lo..=hi).collect()
            }
            CoreSpec::Set(v) => {
                let mut v = v.clone();
                v.sort_unstable();
                v.dedup();
                v
            }
        }
    }
}

/// Topology Phase 1b (2026-07-05): the affinity target on a
/// `pinned(...)` placement entry. `Any` is a bare `pinned` (own
/// thread, OS picks the core). `Cores` is the Phase 1a explicit
/// CPU set. `Node` / `L3` target a domain declared in the
/// `topology { }` block — the compiler resolves the domain to
/// its core set (see [`TopologyBlock`]) and the thread's affinity
/// mask becomes that set. In this slice `Node`/`L3` are *thread*
/// affinity only; arena-on-node memory co-location is the
/// follow-up slice (the note's "thread + memory" payoff).
#[derive(Debug, Clone, PartialEq)]
pub enum PinAffinity {
    /// Bare `pinned` — own OS thread, no affinity mask (the OS
    /// scheduler picks and may migrate the thread).
    Any,
    /// `pinned(core = N)` / `pinned(cores = A..B | {…})` — an
    /// explicit logical-CPU set (Phase 1a).
    Cores(CoreSpec),
    /// `pinned(node = N)` — affinity to NUMA node `N`'s core set
    /// (the union of its declared L3 domains), resolved against
    /// `topology { }`.
    Node(i64),
    /// `pinned(l3 = <name>)` — affinity to the named L3 / cache
    /// domain's core set, resolved against `topology { }`.
    L3(Ident),
}

/// Topology Phase 1b (2026-07-05): the `topology { }` block on
/// `main locus` — a static, declare-only description of the host
/// machine's core partition. Parallel to `placement { }` /
/// `bindings { }` (all three are main-only deployment seams).
///
/// Declare-only (closed-world): the block maps logical domains to
/// physical cores explicitly; there is no sysfs/hwloc discovery
/// in this slice. `pinned(node = N)` / `pinned(l3 = name)`
/// placement entries resolve against it. Cores absent on the
/// deploy box degrade best-effort at runtime, exactly like
/// `pinned(core = N)` on a smaller machine.
#[derive(Debug, Clone, PartialEq)]
pub struct TopologyBlock {
    /// `reserve cores A..B;` entries — cores held back for the OS
    /// / main thread. Advisory in this slice (validated against
    /// domain overlap); a hint that placement should avoid them.
    pub reserved: Vec<CoreSpec>,
    pub nodes: Vec<TopologyNode>,
    pub span: Span,
}

/// A `node N { ... }` NUMA-node declaration inside `topology { }`.
#[derive(Debug, Clone, PartialEq)]
pub struct TopologyNode {
    /// The logical NUMA node id (`node 0`).
    pub id: i64,
    pub id_span: Span,
    /// The node's L3 / cache domains. A node's core set is the
    /// union of these.
    pub domains: Vec<L3Domain>,
    pub span: Span,
}

/// An `l3 <name> { cores R; }` cache-domain declaration inside a
/// `node { }`. `name` is referenced by `pinned(l3 = <name>)`.
#[derive(Debug, Clone, PartialEq)]
pub struct L3Domain {
    pub name: Ident,
    /// The domain's cores — a `cores R;` statement (range or set).
    pub cores: CoreSpec,
    pub span: Span,
}

impl TopologyBlock {
    /// Resolve `node = id` to its core set (the union of the
    /// node's L3 domains' cores, sorted + deduped). `None` if no
    /// node with that id is declared.
    pub fn node_cores(&self, id: i64) -> Option<Vec<i64>> {
        let node = self.nodes.iter().find(|n| n.id == id)?;
        let mut cores: Vec<i64> = node
            .domains
            .iter()
            .flat_map(|d| d.cores.expand())
            .collect();
        cores.sort_unstable();
        cores.dedup();
        Some(cores)
    }

    /// Resolve `l3 = name` to the named domain's core set. L3
    /// names are globally unique across nodes (enforced at
    /// typecheck), so the lookup ignores the node. `None` if no
    /// domain with that name is declared.
    pub fn l3_cores(&self, name: &str) -> Option<Vec<i64>> {
        for node in &self.nodes {
            for d in &node.domains {
                if d.name.name == name {
                    return Some(d.cores.expand());
                }
            }
        }
        None
    }

    /// The NUMA node id that contains L3 domain `name` — used to
    /// co-locate an `l3`-pinned locus's arena with the node its
    /// cache domain lives on (topology arena-on-node). `None` if
    /// no domain with that name is declared.
    pub fn node_of_l3(&self, name: &str) -> Option<i64> {
        for node in &self.nodes {
            if node.domains.iter().any(|d| d.name.name == name) {
                return Some(node.id);
            }
        }
        None
    }

    /// All reserved cores, expanded/sorted/deduped.
    pub fn reserved_cores(&self) -> Vec<i64> {
        let mut v: Vec<i64> =
            self.reserved.iter().flat_map(|s| s.expand()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LocusMember {
    Params(ParamsBlock),
    Contract(ContractBlock),
    Bus(BusBlock),
    Lifecycle(LifecycleDecl),
    Failure(FailureDecl),
    Closure(ClosureDecl),
    Fn(FnDecl),
    Const(ConstDecl),
    Type(TypeDecl),
    /// F.22 capacity-tuple: zero or more named storage slots
    /// (`pool X of T;` / `heap Y of T;`) declared inside a
    /// `capacity { ... }` block. Slot 0 (the locus's own Arena)
    /// stays implicit — capacity declarations cover slots 1..N.
    Capacity(CapacityBlock),
    /// Phase 2: `bindings { Topic: <transport>; }` block. Valid
    /// only inside `main locus`. Each entry binds one declared
    /// topic to a concrete transport, marking that topic as
    /// external for the closed-world topology classification.
    Bindings(BindingsBlock),
    /// F.31 (2026-05-23): `placement { field: spec; }` block.
    /// Valid only inside `main locus`. Each entry picks the
    /// thread placement for a main-locus `params` field. Same
    /// deployment-seam shape as `bindings { }` — schedule was
    /// moved from a per-locus annotation to a main-only block.
    Placement(PlacementBlock),
    /// Topology Phase 1b (2026-07-05): `topology { }` block —
    /// a declare-only description of the host's core partition
    /// (reserved cores, NUMA nodes, L3 domains). Valid only
    /// inside `main locus`; a sibling deployment seam to
    /// `placement { }` / `bindings { }`. `pinned(node =)` /
    /// `pinned(l3 =)` placement entries resolve against it.
    Topology(TopologyBlock),
    /// GH #382 phase 1: `claims { }` block — named bundle-level
    /// claims over the program graph. Valid only inside `main
    /// locus`: main is the closed-world gate, so bundle-wide
    /// sentences cannot be evaluated anywhere earlier, and
    /// one-main-per-bundle makes the claims root unique. Static;
    /// lowers to zero code.
    Claims(ClaimsBlock),
    /// F.27 v2 (2026-05-20): `birth_check { EXPR } -> violate
    /// NAME;` synthesis hook. After birth() completes (and birth-
    /// epoch closures fire), each declared birth_check expression
    /// is evaluated; if it returns true, the named closure
    /// violates with the locus's fully-constructed state. The
    /// alternative — calling `violate NAME;` inside birth() —
    /// works but leaves the locus partially constructed (some
    /// fields set, others at defaults) when the violation's
    /// payload-capture reads happen. `birth_check` runs at a
    /// well-defined point where every field has its declared
    /// post-birth value, so the parent's `on_failure` handler
    /// sees coherent state. Multiple birth_check clauses on a
    /// locus are evaluated in declaration order; the first to
    /// fire short-circuits the rest.
    BirthCheck(BirthCheckDecl),
    /// GH #1530 step 2: `seam { source -> hop -> … -> sink; or end; }`, or
    /// the callable `seam name(x: T) -> R { x -> hop -> …; }`. The desugar
    /// sequence expands a seam into ordinary methods (`seam_expand`); one
    /// that stays is one the expansion refused, which the checker reports.
    Seam(SeamDecl),
}

/// The spelling of a seam, in one place (GH #1530 step 2; the RFC leaves
/// it open). The words are contextual.
pub mod seam_words {
    /// The member's introducer: `seam { … }`.
    pub const SEAM: &str = "seam";
    /// The failure clause's introducer: `or end;`.
    pub const OR: &str = "or";
    /// Uncovered failures end the flow, as `run` ends.
    pub const END: &str = "end";
    /// Uncovered failures violate the named closure of the locus.
    pub const VIOLATE: &str = "violate";
}

/// GH #1530 step 2: a seam, a chain of hops the compiler stitches into
/// direct calls, with a dispatch wherever a set meets a locus.
#[derive(Debug, Clone, PartialEq)]
pub struct SeamDecl {
    /// The callable form's name (`seam route(b: Bytes) { … }`); `None` for
    /// the closed flow, which is the locus's `run`.
    pub name: Option<Ident>,
    /// The callable form's entry parameter.
    pub param: Option<Param>,
    /// The callable form's declared result, if written.
    pub ret: Option<TypeExpr>,
    /// The chain's head: the closed flow's source (a call making the entry
    /// value), or the callable form's parameter, by name.
    pub head: Expr,
    /// Each `-> hop`, as written: `self`, `self.child`, `self.method`,
    /// `self.child.method`.
    pub hops: Vec<SeamHop>,
    /// Where a failure no later hop takes goes.
    pub on_failure: Option<SeamFailure>,
    pub span: Span,
}

/// One hop of a seam: the path after `self`, empty for `self` itself.
#[derive(Debug, Clone, PartialEq)]
pub struct SeamHop {
    pub path: Vec<Ident>,
    pub span: Span,
}

/// A seam's failure clause.
#[derive(Debug, Clone, PartialEq)]
pub enum SeamFailure {
    /// `or end;`: the flow ends as `run` ends (a callable seam fails).
    End(Span),
    /// `or violate NAME;`: the locus's closure `NAME` is violated.
    Violate(Ident),
}

/// F.27 v2: declarative birth-time invariant check. The locus
/// has a healthy birth iff `cond` evaluates to false; a true
/// result violates `closure_name` with the locus's full post-
/// birth state.
#[derive(Debug, Clone, PartialEq)]
pub struct BirthCheckDecl {
    /// The boolean predicate evaluated after birth(). Reads
    /// `self.X` like any other locus body. `true` means "this
    /// locus is in an inconsistent post-birth state."
    pub cond: Expr,
    /// The closure name to violate. Must be a declared epoch-
    /// inline closure on the same locus (same constraint as
    /// regular `violate`).
    pub closure_name: Ident,
    /// Optional payload expression. Same shape as the
    /// `violate NAME(payload)` syntax in fn bodies.
    pub payload: Option<Expr>,
    pub span: Span,
}

/// F.31 (2026-05-23): per-locus thread placement inside `main
/// locus`. Parallel to `BindingsBlock` for bus topology —
/// both are deployment seams. Each entry picks the placement
/// for one main-locus `params` field.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementBlock {
    pub entries: Vec<PlacementEntry>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacementEntry {
    /// Main-locus `params` field name being placed. Must be a
    /// snake_case Ident matching a declared params field of the
    /// enclosing main locus. Per F.31 the placement keys on
    /// field name (instance-level), not on locus type name,
    /// so two siblings of the same locus type can take distinct
    /// placements.
    pub field: Ident,
    pub spec: PlacementSpec,
    /// F.35 (2026-05-28): optional `where <constraint>, ...`
    /// suffix on a placement entry. Empty when no `where` clause
    /// was written. Each constraint is a bare identifier matched
    /// against `PlacementConstraint::from_ident`. Validity rules
    /// (e.g. `async_io` rejected on pinned, pool consistency
    /// across entries) live at typecheck.
    pub constraints: Vec<SpannedPlacementConstraint>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
}

/// F.31: per-entry thread placement specification.
#[derive(Debug, Clone, PartialEq)]
pub enum PlacementSpec {
    /// `cooperative` or `cooperative(pool = X)`. The locus shares
    /// pool `X`'s OS thread with other cooperative loci placed
    /// on the same pool. `None` means pool `main` (the program's
    /// main OS thread) — equivalent to writing
    /// `cooperative(pool = main)`.
    Cooperative {
        pool: Option<Ident>,
        /// Pool affinity (2026-08-12): `cooperative(pool = X,
        /// cores = …)` binds pool X's worker THREAD to the core
        /// set (same forms as pinned: core / cores / node / l3,
        /// resolved against `topology { }`). Declared per entry;
        /// entries naming one pool must agree (typecheck).
        /// `PinAffinity::Any` = no mask, today's behavior.
        affinity: PinAffinity,
    },
    /// `pinned` and its affinity variants. The locus owns its
    /// own OS thread; the [`PinAffinity`] says which logical CPUs
    /// the runtime asks the OS to keep it on (`pthread_setaffinity_np`).
    /// Linux-only; best-effort no-op elsewhere.
    ///
    /// `replicas` (topology Phase 1c, 2026-07-05) is the
    /// parallelism sugar: `Some(k)` fans the field into `k`
    /// single-threaded instances, replica `i` pinned to one core
    /// of the affinity set (round-robin) so parallelism comes from
    /// more single-threaded units — never a multi-worker pool, which
    /// would break the single-consumer invariant. `None` / `Some(1)`
    /// is one instance (the affinity applies as its full mask).
    Pinned {
        affinity: PinAffinity,
        replicas: Option<i64>,
    },
}

/// F.35 (2026-05-28): operational-constraint keyword on a
/// `placement { }` entry. Same surface pattern as
/// `BindingConstraint` (Form K) — user assertions about how the
/// deployment route should run, validated by the typechecker,
/// consumed by codegen to pick a lowering strategy.
///
/// Surface: `field: cooperative(pool = X) where async_io;`.
/// `where` is the reserved keyword token; constraint names are
/// contextual idents matched against `from_ident`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementConstraint {
    /// `async_io` — the pool's worker drain loop integrates an
    /// epoll instance; blocking I/O syscalls inside locus methods
    /// on this pool park-and-resume instead of blocking the OS
    /// thread. Rejected on pinned entries (pinned owns its
    /// thread — no shared drain to park on) and on pool `main`
    /// (no dedicated worker thread). Requires every entry on the
    /// same pool to declare it (mixed-mode-on-same-pool is a
    /// typecheck error).
    AsyncIo,
}

impl PlacementConstraint {
    pub fn from_ident(name: &str) -> Option<Self> {
        match name {
            "async_io" => Some(Self::AsyncIo),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AsyncIo => "async_io",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpannedPlacementConstraint {
    pub kind: PlacementConstraint,
    pub span: Span,
}

/// Phase 2: per-topic transport binding inside `main locus`.
#[derive(Debug, Clone, PartialEq)]
pub struct BindingsBlock {
    pub entries: Vec<BindingEntry>,
    /// GH #1417: the topic bindings to a hub, `Fills: self.hub requires:
    /// [operator], bound: 64, on_full: drop_old;` (spec/api.md §
    /// Streams). A hub is a transport INSTANCE, a param of the locus,
    /// not a transport constructor, and nothing serves one before R5, so
    /// these are not `BindingEntry`s either: the description reads them
    /// as stream rows, and the topic walks over `entries` never see them.
    pub hubs: Vec<HubBinding>,
    pub span: Span,
}

/// GH #1417: one topic binding to a hub (spec/api.md § Streams): the
/// stream row's topic, the hub param it is bound to, and the exposure's
/// fields on the row.
#[derive(Debug, Clone, PartialEq)]
pub struct HubBinding {
    /// The topic, its path joined by `::` as a binding's topic is.
    pub topic: Ident,
    /// The hub: the param `self.<instance>` names.
    pub instance: Ident,
    /// The roles a subscriber must hold, as written.
    pub requires: Vec<Ident>,
    /// The frames each admitted subscriber's queue holds.
    pub bound: Option<(u64, Span)>,
    /// `drop_old` or `drop_new`, as written.
    pub on_full: Option<Ident>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BindingEntry {
    /// Topic name being bound — must reference a declared topic.
    pub topic: Ident,
    /// Transport constructor — currently `unix(...)` only; future
    /// `Adapter(LocusLiteral)` variant lands in Wave B of the
    /// bus-transport redesign. Absence-of-binding means same-
    /// process via the cooperative queue (no variant needed).
    pub transport: TransportSpec,
    /// Form K (2026-05-20): operational constraints the dev team
    /// asserts on this binding's route. Empty when the binding
    /// declares only a transport. The typechecker validates that
    /// (a) the transport variant satisfies every constraint and
    /// (b) each topic's payload shape is compatible with the
    /// constraints (e.g. `zero_copy` requires
    /// `is_flat_shapeable` on the topic's payload type).
    ///
    /// Surface: `Topic: unix("/sock") where intra_machine,
    /// zero_copy;`. `where` is a contextual keyword (recognized
    /// in binding-entry position only).
    pub constraints: Vec<SpannedBindingConstraint>,
    /// F.36 Slice 2 (2026-05-28): optional `codec(L { ... })`
    /// clause that wires a pluggable codec for this binding. The
    /// named locus must structurally provide `encode(v: T) ->
    /// Bytes fallible(EncodeError)` and `decode(b: Bytes) -> T
    /// fallible(DecodeError)`, where T is the topic's payload
    /// type. Both methods must be pure (Slice 1's purity
    /// inference asserts at this binding site). When `None`, the
    /// binding uses the m70 default serializer.
    pub codec: Option<CodecSpec>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
}

/// F.36 Slice 2: pluggable codec instance attached to a binding
/// entry. The `locus` names the codec type; `inits` are the
/// instantiation overrides (same shape as adapter loci or any
/// other struct literal).
#[derive(Debug, Clone, PartialEq)]
pub struct CodecSpec {
    pub locus: Ident,
    pub inits: Vec<StructInit>,
    pub span: Span,
}

/// Form K (2026-05-20): individual operational-constraint
/// keyword on a `bindings { }` entry.
///
/// Constraints are user assertions about the route the
/// transport must satisfy. They split into two orthogonal
/// axes:
///   - **Scope** (where the bus can reach): `intra_process`,
///     `intra_machine`, `cross_machine`. Hierarchy is
///     `intra_process ⊂ intra_machine ⊂ cross_machine`.
///   - **Behavior** (operational requirements): `zero_copy`.
///     Future: `durable`, `ordered`, ...
///
/// Multiple constraints from one axis on a single binding is
/// the user's choice — the typechecker accepts them as `AND`.
/// Validity (e.g. `zero_copy` + `cross_machine` is a
/// contradiction) is enforced downstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingConstraint {
    IntraProcess,
    IntraMachine,
    CrossMachine,
    ZeroCopy,
}

impl BindingConstraint {
    pub fn from_ident(name: &str) -> Option<Self> {
        match name {
            "intra_process" => Some(Self::IntraProcess),
            "intra_machine" => Some(Self::IntraMachine),
            "cross_machine" => Some(Self::CrossMachine),
            "zero_copy" => Some(Self::ZeroCopy),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::IntraProcess => "intra_process",
            Self::IntraMachine => "intra_machine",
            Self::CrossMachine => "cross_machine",
            Self::ZeroCopy => "zero_copy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpannedBindingConstraint {
    pub kind: BindingConstraint,
    pub span: Span,
}

/// Bus transport constructors. v1.x ships exactly one substrate-
/// provided variant (`Unix`); a future Wave B adds `Adapter(locus)`
/// for user-supplied protocol-layer transports (NATS, MQTT, TCP-
/// with-framing, etc.) once interface-value storage (G20 / F.20
/// Phase B) lands. In-memory delivery is "absence of binding
/// entry," not a variant.
#[derive(Debug, Clone, PartialEq)]
pub enum TransportSpec {
    /// `unix("/path/to/sock")` or `unix("/path", role: listen)`
    /// — AF_UNIX domain socket. Substrate-provided: the runtime's
    /// `lotus_transport_*` owns the delivery contract directly,
    /// no protocol layer involved. Role is optional at the syntax
    /// level; the typechecker fills it in from the bus block when
    /// unambiguous (`publish`-only → connect, `subscribe`-only →
    /// listen). When both publish and subscribe touch the same
    /// topic, role must be explicit.
    Unix {
        path: String,
        role: Option<TransportRole>,
        span: Span,
    },
    /// `MyNatsAdapter { url: "nats://...", ... }` — user-supplied
    /// protocol-layer transport. The named locus must structurally
    /// satisfy `__StdBusAdapter` (i.e. expose
    /// `fn send(subject: String, bytes: Bytes)`). At codegen the
    /// locus is instantiated with program-lifetime allocation, its
    /// `send` method's fn pointer is resolved, and the pair is
    /// handed to the bus runtime via
    /// `lotus_bus_register_remote_adapter`. Wave B of the
    /// bus-transport redesign; shipped 2026-05-18.
    Adapter {
        locus: Ident,
        inits: Vec<StructInit>,
        span: Span,
    },
    /// Form K4b (2026-05-20): POSIX SHM ring transport backing the
    /// zero-copy bus route. `shm_ring("/ring_name",
    /// slot_count: N, on_overflow: <policy>)` — name is the SHM
    /// object name (passed directly to `shm_open`), slot_count
    /// is the ring depth, on_overflow is the back-pressure
    /// policy (Form K7, REQUIRED — no default).
    ///
    /// Implies `zero_copy`. Satisfies `intra_machine`. Rejects
    /// `intra_process` (SHM is cross-process by design) and
    /// `cross_machine` (POSIX SHM is host-local). Payload must
    /// be `is_flat_shapeable`; the typechecker rejects bindings
    /// where the topic's payload contains variadic fields.
    ///
    /// Slot size is derived at codegen from the payload type.
    /// slot_count defaults to 128 when not specified; the
    /// memory cost is `slot_count * slot_size`.
    ShmRing {
        name: String,
        slot_count: u64,
        overflow: ShmRingOverflow,
        /// shm-ring-interop Proposal B: `layout: <Ident>` names a
        /// `ring_layout` declaration describing a foreign ring's byte
        /// layout. `None` = the native `LotusRing` shape (the only
        /// behavior today; back-compat).
        layout: Option<Ident>,
        /// Proposal B M3a: producer ring capacity in bytes (the data
        /// region size). Only meaningful with `layout:` (a foreign
        /// `byte_records` ring has no fixed slots); `None` = the
        /// per-transport default. Ignored for the native ring, which
        /// sizes from `slot_count` × payload size.
        buffer_size: Option<u64>,
        span: Span,
    },
}

/// Form K7 (2026-05-20): publisher-side back-pressure policy
/// for a `shm_ring(...)` binding. Required at the binding site —
/// there is intentionally no default. Forces the user to think
/// about back-pressure semantics for each high-throughput
/// topic.
///
/// Discriminator runtime ABI: matches the C
/// `lotus_shm_overflow_policy_t` enum. Block=0, Drop=1, Fail=2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmRingOverflow {
    /// `block` — when the ring is full, the publisher spins +
    /// sleeps until a consumer catches up. No timeout in v1;
    /// deadlocks if the consumer dies. Right for control-plane
    /// topics where latency doesn't matter and data must not
    /// be lost.
    Block,
    /// `drop` — when the ring is full, the publisher overwrites
    /// unread slots (today's behavior). Right for stale-is-
    /// worthless feeds (market data tickers, telemetry).
    /// Consumers may silently miss messages.
    Drop,
    /// `fail` — when the ring is full, the publisher panics
    /// with a clear diagnostic. v1's hard-failure form of
    /// the long-promised `fallible(ClaimError)` shape.
    /// Graceful caller-side handling via fallible-`<-` is a
    /// post-K7 follow-up; today, fail = process exits.
    Fail,
}

impl ShmRingOverflow {
    pub fn from_ident(name: &str) -> Option<Self> {
        match name {
            "block" => Some(Self::Block),
            "drop" => Some(Self::Drop),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Drop => "drop",
            Self::Fail => "fail",
        }
    }

    /// Runtime ABI discriminator. Must match the C
    /// `lotus_shm_overflow_policy_t` enum.
    pub fn runtime_tag(self) -> i32 {
        match self {
            Self::Block => 0,
            Self::Drop => 1,
            Self::Fail => 2,
        }
    }
}

/// Direction-of-traffic for point-to-point substrate transports.
/// Broker-shaped or user-supplied adapters carry direction in
/// their own params blocks, not at the binding-spec level.
#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum TransportRole {
    Connect,
    Listen,
}

/// F.22 `capacity { ... }` block: a flat list of slot
/// declarations. Order is significant — slot init runs in
/// declaration order at instantiation; slot teardown runs in
/// reverse declaration order at dissolve.
#[derive(Debug, Clone, PartialEq)]
pub struct CapacityBlock {
    pub slots: Vec<CapacitySlot>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapacitySlot {
    pub name: Ident,
    pub kind: CapacitySlotKind,
    pub elem_ty: TypeExpr,
    /// F.22 v1.x-4 slot parent-override: when a slot is declared
    /// with `as_parent_for ChildL`, any `ChildL` accepted by this
    /// locus gets its same-named slot pointer overridden with
    /// this parent's allocator at accept time. Generalizes the
    /// chunked-class slot-0 sub-region handoff to slots 1..N.
    /// `None` for ordinary slots that own their allocator.
    pub as_parent_for: Option<Ident>,
    /// v1.x-FORM-4 slot key-by-field: when a slot is declared
    /// with `indexed_by <fieldname>`, the named field of the
    /// cell type serves as the hashmap key. Only meaningful on
    /// `@form(hashmap)` loci; typecheck flags misuse on other
    /// shapes. `None` for ordinary slots.
    pub indexed_by: Option<Ident>,
    /// `@form(heap)` slot order: `ordered_by min <field>` /
    /// `ordered_by max <field>` names the cell record's field the heap
    /// orders by and which end is its root. Only meaningful on a
    /// `@form(heap)` locus; typecheck flags it anywhere else. `None` for
    /// ordinary slots.
    pub ordered_by: Option<SlotOrder>,
    pub span: Span,
}

/// `ordered_by min <field>` / `ordered_by max <field>` on a capacity
/// slot (`@form(heap)`).
#[derive(Debug, Clone, PartialEq)]
pub struct SlotOrder {
    pub dir: OrderDir,
    pub field: Ident,
    pub span: Span,
}

/// Which end of a `@form(heap)` is its root: the smallest key (`min`)
/// or the largest (`max`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderDir {
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacitySlotKind {
    /// Fixed-size cell recycling (`pool entries of Int;`).
    /// Population is bounded; release-acquire rolls memory
    /// through cells without touching the OS.
    Pool,
    /// Individually-freed cells with locus-bounded lifetime
    /// (`heap registry of Command;`). Wholesale teardown at
    /// slot destroy frees any still-live cells.
    Heap,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamsBlock {
    pub params: Vec<ParamDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamDecl {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    pub init: ParamInit,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1565: the `api::serve(…)` call an exposure param was declared
    /// with (`web: api::Exposure = api::serve(…);`), kept as written once
    /// the serve expansion (`rpc_expand`) has rewritten `init` to the
    /// exposure it builds. The serve-site laws and the description read
    /// the site here; nothing lowers it. `None` for every other param, and
    /// for an exposure param the expansion has not built.
    pub serve: Option<Box<Expr>>,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamInit {
    Value(Expr),
    Inferred,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContractBlock {
    pub kind: ContractKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContractKind {
    Inferred,
    Members(Vec<ContractMember>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContractMember {
    pub direction: ContractDirection,
    pub name: ContractName,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum ContractDirection {
    Expose,
    Consume,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContractName {
    Named(Ident),
    Inferred,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BusBlock {
    pub members: Vec<BusMember>,
    pub span: Span,
}

/// A bus subscribe / publish / send site addresses its channel
/// either through a literal subject string (legacy form,
/// `subscribe "log.error" as h of type LogEvent;`) or through a
/// named `topic Foo { ... }` reference. Both flow through the
/// same downstream typecheck + codegen — the topic form gets its
/// payload from the topic decl rather than the call-site `of
/// type T` clause.
#[derive(Debug, Clone, PartialEq)]
pub enum BusSubject {
    /// Legacy bare-string subject. Carries the literal subject
    /// text plus the source span of the string token.
    Literal { subject: String, span: Span },
    /// `topic Foo` reference. The Ident span is the topic name's
    /// source location for diagnostics.
    Topic(Ident),
    /// A7 (G16): multi-segment cross-seed topic reference,
    /// e.g. `subscribe alias::Foo as h;`. Parsed when the bus
    /// subject is a qualified path. The codegen pre-pass at
    /// `build_executable_with_imports` resolves the alias chain
    /// through the per-build path-rename table and rewrites this
    /// variant into a single-segment `Topic(Ident(mangled_name))`
    /// before the existing desugar runs. Multi-segment subjects
    /// never reach desugar/codegen proper.
    QualifiedTopic(QualifiedName),
}

impl BusSubject {
    pub fn span(&self) -> Span {
        match self {
            BusSubject::Literal { span, .. } => *span,
            BusSubject::Topic(i) => i.span,
            BusSubject::QualifiedTopic(qn) => qn.span,
        }
    }

    /// The wire-format subject string this site addresses. For
    /// literal subjects, the string itself. For topic refs, the
    /// topic name. Used by codegen + runtime, which run after
    /// the topic-desugaring pass and see only `Literal` variants
    /// in practice — but this method works on the unnormalized
    /// AST too, so callers can read subjects without branching.
    pub fn canonical(&self) -> &str {
        match self {
            BusSubject::Literal { subject, .. } => subject.as_str(),
            BusSubject::Topic(i) => i.name.as_str(),
            BusSubject::QualifiedTopic(qn) => qn
                .segments
                .last()
                .map(|s| s.name.as_str())
                .unwrap_or(""),
        }
    }
}

impl std::fmt::Display for BusSubject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BusSubject::QualifiedTopic(qn) => {
                let parts: Vec<&str> =
                    qn.segments.iter().map(|s| s.name.as_str()).collect();
                f.write_str(&parts.join("::"))
            }
            _ => f.write_str(self.canonical()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BusMember {
    Subscribe {
        subject: BusSubject,
        handler: Ident,
        /// `of type T` clause. Required for literal-subject form;
        /// MUST be `None` for topic-ref form (the topic carries
        /// the payload type). Typecheck enforces this constraint.
        ty: Option<TypeExpr>,
        /// Routing-key filter (Phase 3). `None` = receive every
        /// message on the subject (today's behavior). `Some(...)`
        /// = filter at dispatch time. See `spec/semantics.md` §
        /// "Phase 3: routing keys".
        key_filter: Option<KeyFilter>,
        /// GH #255 phase 2: `bounded(N, drop_old|drop_new)` — this
        /// subscriber's private in-flight cap + shed policy on its
        /// queued deliveries. The policy is mandatory with the
        /// bound (no silent default). Affects nobody but the
        /// declaring subscriber; composes with a topic-level
        /// `bounded(N)` as min(topic, consumer).
        bound: Option<SubBound>,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    Publish {
        subject: BusSubject,
        /// `of type T` clause. Same constraint as `Subscribe.ty`.
        ty: Option<TypeExpr>,
        alias: Option<Ident>,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
}

/// GH #255 phase 2: a subscribe declaration's private capacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubBound {
    pub cap: i64,
    pub policy: ShedPolicy,
    pub span: Span,
}

/// GH #255 phase 2: what a bounded subscriber sheds when its
/// in-flight cap is reached. Applies only to queues the core
/// owns (main coop queue / pool queues); pinned subscribers'
/// mailboxes keep their existing bounded-ring block-producer
/// contract (GH #125).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShedPolicy {
    /// Reject the newcomer; the arriving message is dropped
    /// (counted).
    DropNew,
    /// Ring semantics: tombstone this subscriber's oldest queued
    /// delivery to make room (right for telemetry / reload-style
    /// events where stale beats lost-freshest).
    DropOld,
}

/// `where key == EXPR` clause on `subscribe`. See
/// `spec/semantics.md` § "Phase 3: routing keys".
#[derive(Debug, Clone, PartialEq)]
pub enum KeyFilter {
    /// `where key == EXPR`. The expression is evaluated at the
    /// subscribing locus's instantiation; the value is captured
    /// into the bus registry. v0.1 restricts EXPR to literal /
    /// const ident / `self.<field>` (typecheck enforces).
    Specific { expr: Expr, span: Span },
    /// `where key == _`. Catch-unmatched subscriber. Only legal
    /// when the topic declares `on_unmatched: fallback`.
    Unmatched { span: Span },
    /// `where key == replica` (2026-08-12): the subscribing
    /// instance's replica index — 0-based for a
    /// `pinned(..., replicas = K)` fan-out, and 0 for any
    /// non-replicated instance. The bridge between the placement
    /// scale axis and the delivery axis: K replicas shard an
    /// Int-keyed topic with one subscribe line, N spelled once in
    /// the placement entry. `replica` is contextual — only this
    /// exact RHS position; requires an Int-family key.
    Replica { span: Span },
}

impl KeyFilter {
    pub fn span(&self) -> Span {
        match self {
            KeyFilter::Specific { span, .. }
            | KeyFilter::Unmatched { span }
            | KeyFilter::Replica { span } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LifecycleDecl {
    pub kind: LifecycleKind,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// GH #18 item 1: `@unbounded run { ... }` (or any lifecycle hook)
    /// acknowledges an intentionally-unbounded allocation in the hook
    /// body — the carve-out for a `run`-loop accumulation inside a
    /// `@bounded` locus, paralleling `@unbounded fn`.
    pub unbounded: bool,
    /// GH #1490: `@bounded_by(<name>) run { ... }` — the hook's growth is
    /// bounded by the named input (see [`FnDecl::bounded_by`]). Silences
    /// what `unbounded` silences; a hook carries at most one of the two.
    pub bounded_by: Option<String>,
    pub body: Block,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// The empty `run` `desugar::desugar_omitted_run` gives a locus
    /// that declares none (GH #735). The spec makes the two spellings
    /// one program; what must still tell them apart (the application
    /// model, whose function and phase tables are the artifact's
    /// identity, lists the hooks the author wrote) reads this, never
    /// the absence of author text. `false` for every written hook.
    pub synthesized: bool,
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum LifecycleKind {
    Birth,
    Accept,
    /// 2026-05-30 — death-side bookend, symmetric to `accept`.
    /// `release(c: Child) { ... }` fires when an accept'd child of
    /// type `Child` completes (its run() returns), after the child
    /// drains and before it dissolves, so the parent observes the
    /// completion and reads the child's final state. Declaring it
    /// also marks `Child` a "flow": its run() completing reclaims it
    /// (vs. a "resident" child, which lives until the parent
    /// dissolves). Same shape as `accept`: one typed child param.
    Release,
    Run,
    Drain,
    Dissolve,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FailureDecl {
    pub params: Vec<Param>,
    pub body: Block,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosureDecl {
    pub name: Ident,
    /// v1.x-VIOLATE (F.27): assertion is optional. `epoch
    /// inline` closures have no audit band and omit the
    /// assertion entirely. For all other epochs the assertion
    /// is required (enforced at typecheck, not at parse).
    pub assertion: Option<ClosureAssertion>,
    pub clauses: Vec<ClosureClause>,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosureAssertion {
    pub left: Expr,
    pub right: Expr,
    pub tolerance: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClosureClause {
    Epoch(EpochSpec),
    PersistsThrough(RecoveryEvents),
    ResetsOn(RecoveryEvents),
    /// v1.x-WINDOWED (F.34): after the assertion fires at a
    /// `duration(N)` epoch boundary, the runtime zeros the
    /// listed locus fields. Lets a closure express a per-window
    /// rate budget without the user re-implementing the reset
    /// dance. Only meaningful when paired with `epoch duration(...)`.
    ResetsPerEpoch(Vec<Ident>),
    /// v1.x-VIOLATE (F.27): names locus fields whose values are
    /// snapshotted into the synthesized `ClosureViolation`
    /// payload at fire time. Only meaningful when paired with
    /// `epoch inline`.
    Captures(Vec<Ident>),
}

impl ClosureDecl {
    /// The closure's epoch: the last `epoch` clause, or `Dissolve`
    /// when there is none (the pre-m39 default). The one rule the
    /// checker and lowering both read; a rule with two copies is how
    /// a closure with no clause once passed `hale check` and failed
    /// `hale build` on a pinned locus (F.40 phase 0).
    pub fn epoch(&self) -> EpochSpec {
        self.clauses
            .iter()
            .rev()
            .find_map(|c| match c {
                ClosureClause::Epoch(spec) => Some(spec.clone()),
                _ => None,
            })
            .unwrap_or(EpochSpec::Dissolve)
    }

    /// The recovery events the closure's `persists_through(...)` clauses
    /// name in the alphabet, in source order: the events its accumulators
    /// survive. A name outside the alphabet is not one.
    pub fn persists_through(&self) -> impl Iterator<Item = RecoveryEvent> + '_ {
        self.clauses.iter().flat_map(|c| match c {
            ClosureClause::PersistsThrough(events) => events.events().collect(),
            _ => Vec::new(),
        })
    }
}

/// A recovery event a closure's accumulators may persist through or
/// reset on (F.40 phase 4, W3): what a parent's recovery statement does
/// to a failed child. The alphabet is closed; lowering resets a
/// closure's accumulators on each of them, unless the closure persists
/// through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecoveryEvent {
    Restart,
    RestartInPlace,
    Quarantine,
}

impl RecoveryEvent {
    /// The alphabet, in the order the spec lists it.
    pub const ALL: [RecoveryEvent; 3] =
        [RecoveryEvent::Restart, RecoveryEvent::RestartInPlace, RecoveryEvent::Quarantine];

    /// The event a name spells, if the name is in the alphabet.
    pub fn named(name: &str) -> Option<RecoveryEvent> {
        RecoveryEvent::ALL.into_iter().find(|e| e.name() == name)
    }

    /// The name the event is written with, which is its recovery
    /// statement's.
    pub fn name(self) -> &'static str {
        match self {
            RecoveryEvent::Restart => "restart",
            RecoveryEvent::RestartInPlace => "restart_in_place",
            RecoveryEvent::Quarantine => "quarantine",
        }
    }
}

/// One name a `persists_through(...)` or `resets_on(...)` list writes:
/// the name as written, and the event it is when the name is in the
/// alphabet. The parser decides `event` once; a name outside the
/// alphabet is kept as written for the check to refuse at its span.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryEventName {
    pub name: Ident,
    pub event: Option<RecoveryEvent>,
}

/// A `persists_through(...)` or `resets_on(...)` clause's list, with the
/// clause's span (its keyword to its `;`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryEvents {
    pub names: Vec<RecoveryEventName>,
    pub span: Span,
}

impl RecoveryEvents {
    /// The events the list names in the alphabet, in source order.
    pub fn events(&self) -> impl Iterator<Item = RecoveryEvent> + '_ {
        self.names.iter().filter_map(|n| n.event)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EpochSpec {
    Tick,
    Duration(Expr),
    Birth,
    Dissolve,
    Explicit,
    /// v1.x-VIOLATE (F.27): pull-only epoch. The closure never
    /// fires automatically; only `violate NAME;` fires it.
    Inline,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    pub name: Ident,
    /// GH #1107: the author-facing spelling of an imported type
    /// (`lib::Order`) once the cross-seed rename has mangled `name`.
    pub display: Option<String>,
    pub generics: Vec<GenericParam>,
    pub body: TypeDeclBody,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// Synthesized rather than written: the `JsonError` that `json_gen`
    /// declares when the program has none, and codegen's builtin
    /// `Result` / `Option` templates. `JsonError` is a name a program
    /// may declare itself and the generated one's span sits in the
    /// generated text's own coordinates, so nothing else tells the two
    /// apart; the snapshot reads this to record the site's origin.
    pub synthetic: bool,
    /// `@positional type Row { ... }`: a record the JSON codecs carry as an
    /// array of its fields in declaration order, not an object keyed by
    /// them (spec/api.md § Codecs, Positional records). Only a struct takes
    /// it; the parser refuses it on any other form.
    pub positional: bool,
    /// RFC #2035 (F.54): `@display("…")` on a record, the text its values
    /// render as wherever a value renders (`println`, `to_string`,
    /// `String + x`, an f-string). An enum's templates are its variants'
    /// ([`EnumVariant::template`]); the parser refuses one on any other form.
    pub template: Option<DisplayTemplate>,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// RFC #2035 (F.54): a declared display template, `@display("${dollars}
/// {cur}")`: literal text and holes, each naming a field of the record (or
/// a payload position of the variant, `{0}`) with an optional f-string
/// format spec. No expressions, calls or conditionals: rendering through one
/// is total. `{{` and `}}` are a literal brace.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayTemplate {
    /// The template's text as written, between the quotes.
    pub text: String,
    /// The `@display("…")` annotation.
    pub span: Span,
    pub parts: Vec<TemplatePart>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    /// `{key}` or `{key:spec}`: `key` a field name, or a payload position's
    /// digits. `spec` is the f-string spec text, already validated.
    Hole { key: String, spec: Option<String>, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeDeclBody {
    Alias(TypeExpr),
    Struct(Vec<StructField>),
    Enum(Vec<EnumVariant>),
    /// GH #1076: a scalar of the unit dialect.
    Scalar(ScalarDecl),
}

/// `type T = [quantity | point | distinct] BASE [in DENOM] [{ clause; ... }]`.
/// It is a Scalar when it has a kind word, an `in`, or a clause block;
/// with none of the three it is the [`TypeDeclBody::Alias`] it always was.
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarDecl {
    pub kind: Option<ScalarKind>,
    pub base: TypeExpr,
    pub denom: Option<Denomination>,
    pub clauses: Vec<ScalarClause>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarKind {
    Quantity,
    Point,
    Distinct,
}

/// `ns`, `100ms`, `tick`: a unit and a positive integer multiple of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Denomination {
    pub multiple: u64,
    pub unit: Ident,
    pub span: Span,
}

/// One clause of a scalar's `{ ... }` block. Each appears at most once.
#[derive(Debug, Clone, PartialEq)]
pub enum ScalarClause {
    /// `range: 0..16;` — the bounds of today's range expression.
    Range { lo: Expr, hi: Expr, inclusive: bool, span: Span },
    /// `round: floor;`
    Round { policy: Ident, span: Span },
    /// `origin: 273_150 mK;`
    Origin { value: i64, unit: Ident, span: Span },
}

impl ScalarClause {
    /// The clause's name as written.
    pub fn name(&self) -> &'static str {
        match self {
            ScalarClause::Range { .. } => "range",
            ScalarClause::Round { .. } => "round",
            ScalarClause::Origin { .. } => "origin",
        }
    }

    pub fn span(&self) -> Span {
        match self {
            ScalarClause::Range { span, .. }
            | ScalarClause::Round { span, .. }
            | ScalarClause::Origin { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructField {
    pub name: Ident,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    /// Go-style metadata tag: the raw text of a backtick string written
    /// after the field (`price: Int `wire:"u32_le"`;`). Free-form
    /// `key:"value"` metadata that downstream features parse — the
    /// binary-pack layer (Proposal A′) reads a `wire:` key; ignored
    /// otherwise. The backtick lexer is shared with time literals, which
    /// only occur in expression position; in field-declaration position
    /// it's a tag.
    pub tag: Option<String>,
    /// `checks: bounded[Check; 16] indexed_by name;` — a wire map (the
    /// api codecs carry the list as an object keyed by the element's
    /// `name`), the value-level projection of `@form(hashmap)`'s
    /// `indexed_by` (spec/api.md § Codecs, spec/forms.md).
    pub indexed_by: Option<Ident>,
    /// `checks: bounded[Check; 16] indexed_by name -> status;` — a wire map
    /// of scalars: each element crosses as its `status` alone, keyed by its
    /// `name` (`{"db": "ok"}`), the element a record of the key and that
    /// one value (spec/api.md § Codecs).
    pub map_value: Option<Ident>,
    /// GH #1951 item 3 (F.52): the field's part in a declared optional,
    /// `x?: T` (spec/types.md § Optional fields).
    pub optional: FieldOptional,
    pub span: Span,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// How a record field takes part in a declared optional field (GH #1951
/// item 3, F.52). Optionality is a property of a record field, never a
/// type: `x?: T` declares `x` and a real `has_x: Bool` beside it, and
/// `x?: T clearable` a `clear_x: Bool` as well, the presence pair and
/// triple a record could always spell by hand (spec/api.md § Codecs). The
/// parser synthesizes the flags as ordinary fields right after `x`, so
/// every reader of a record's fields (the codecs, the description, the
/// digest, protobuf, the bus wire) sees the hand-written shape; what the
/// mark adds is that a write of `x` sets `has_x` (and clears `clear_x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FieldOptional {
    /// An ordinary field (a hand-written flag included).
    #[default]
    No,
    /// `x?: T`, and `x?: T clearable` with `clearable`.
    Declared { clearable: bool },
    /// The `has_x` synthesized for `x?`.
    Presence,
    /// The `clear_x` synthesized for `x?: T clearable`.
    Clear,
}

impl FieldOptional {
    /// The flag field the parser synthesized for a declared optional.
    pub fn is_synthesized(self) -> bool {
        matches!(self, FieldOptional::Presence | FieldOptional::Clear)
    }
}

/// The flags a write of the declared optional field `name` of `fields`
/// sets and clears: its `has_<name>`, and its `clear_<name>` when it is
/// `clearable`. `None` for any other field, a hand-written pair's
/// included (writing its `x` leaves its `has_x` alone).
pub fn optional_flags(fields: &[StructField], name: &str) -> Option<(String, Option<String>)> {
    let f = fields.iter().find(|f| f.name.name == name)?;
    match f.optional {
        FieldOptional::Declared { clearable } => {
            Some((format!("has_{name}"), clearable.then(|| format!("clear_{name}"))))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: Ident,
    pub fields: Vec<TypeExpr>,
    /// GH #1417 (spec/api.md § Error classes): `@not_found Missing`, the
    /// transport-neutral class a handler error of this variant is, which
    /// each transport maps to its status. The word as written; the checker
    /// refuses one that is not a class.
    pub class: Option<Ident>,
    pub span: Span,
    /// A member of a set type (`type Inbound = Book | Trade;`, GH #1530
    /// step 1): the variant is named for its one field's type, which is
    /// the discriminant. A set is an enum whose every variant is one.
    pub member: bool,
    /// GH #1951 item 5: the variant's metadata tag, the raw text of a
    /// backtick string after its values, as a struct field's
    /// ([`StructField::tag`]). The codecs read its `json:` key: a name
    /// renames the variant on the JSON wire (``Sell `json:"sell"` ``) and
    /// the option `other` makes it the enum's catch-all
    /// (``Other(String) `json:",other"` ``, spec/api.md § Codecs). A set's
    /// member has none.
    pub tag: Option<String>,
    /// RFC #2035 (F.54): `@display("…")` before the variant, how a value of
    /// it renders; `{0}`, `{1}` name its payload. A set's member has none.
    pub template: Option<DisplayTemplate>,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

impl TypeDecl {
    /// A set type (`type S = A | B;`): an enum whose variants are its
    /// member types, each named for its type.
    pub fn is_set(&self) -> bool {
        matches!(&self.body, TypeDeclBody::Enum(vs) if !vs.is_empty() && vs.iter().all(|v| v.member))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDecl {
    pub name: Ident,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

/// GH #265 step 6: a phase-indexed effect contract on a LOCUS —
/// `@phase_effects(birth: {alloc}, run: {})`. The lifecycle model is
/// what makes this expressible: "no dynamic memory after
/// initialization" (the DO-178 discipline) IS "alloc allowed in
/// birth, forbidden in run/handlers", which no function-level effect
/// system can say because it has no notion of phase.
#[derive(Debug, Clone, PartialEq)]
pub struct PhaseEffects {
    /// (phase name, allowed effect classes). A phase absent from the
    /// list is unconstrained; a phase present with an empty set
    /// forbids every class.
    pub phases: Vec<(String, Vec<EffectClass>)>,
    pub span: Span,
}

/// GH #265 step 5: a quantitative budget dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantDim {
    StackBytes,
    BlockPoints,
    Publish,
    Fanout,
    /// #382 phase 3 companion: `@budget(<user class> = N)` — bounds
    /// the number of calls to declared carriers of the class along
    /// any path. Holds the interned class index; the name renders
    /// through the seed's `effect_names` table.
    UserClass(u16),
}

impl QuantDim {
    pub fn from_ident(s: &str) -> Option<QuantDim> {
        Some(match s {
            "stack_bytes" => QuantDim::StackBytes,
            "block_points" => QuantDim::BlockPoints,
            "publish" => QuantDim::Publish,
            "fanout" => QuantDim::Fanout,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            QuantDim::StackBytes => "stack_bytes",
            QuantDim::BlockPoints => "block_points",
            QuantDim::Publish => "publish",
            QuantDim::Fanout => "fanout",
            // Resolved against `Program::effect_names` by the
            // checker (`quantitative::dim_display`).
            QuantDim::UserClass(_) => "<user effect class>",
        }
    }
}

/// GH #265: the effect classes an assertion can name — the leaf
/// lattice the classified stdlib frontier is labelled with, plus
/// the two Hale expresses syntactically (publish / spawn) and the
/// graph property (recursion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectClass {
    /// A class the program declared with `effect NAME;`, held as an
    /// index into `Program::effect_names`.
    ///
    /// Interned rather than carried as a `String` so `EffectClass`
    /// stays `Copy` — a String payload forces `Copy` off the enum and
    /// ripples through every predicate that matches on it.
    ///
    /// Grounded exactly like a built-in: attached to a FRONTIER entry
    /// (`@effects(is: {money})` on an `@ffi` fn or a locus wrapping
    /// one) and propagated by the same engine. The compiler owns
    /// propagation; the program owns classification — the same split
    /// the stdlib registry already has, with a different owner.
    User(u16),
    Syscall,
    Block,
    Time,
    Entropy,
    Env,
    Ffi,
    Publish,
    Spawn,
    Recursion,
    /// Arena allocation. Measured from allocation SITES (like
    /// publish/spawn), not from a frontier call — `@budget(
    /// alloc_per_call = N)` is its counted form; as a class it is
    /// what `@phase_effects(birth: {alloc}, run: {})` names.
    Alloc,
    /// GH #436 follow-up: privileged use of confined secret material.
    ///
    /// COMPILER-OWNED rather than a stdlib-declared user class, and
    /// that is the whole point. User classes intern per-`Program`, so
    /// the stdlib's `effect secret_use;` and an application's were
    /// different bits: `forbid reaches(plugins, effects(secret_use))`
    /// silently failed to see `std::secret::Signer.sign`, and with the
    /// application declaring its own classes first, the stdlib's bit
    /// aliased onto whatever the application declared at that index.
    /// The law over the recommended secrets path was unenforceable and
    /// order-dependent.
    ///
    /// A built-in has one identity by construction. It also matches
    /// the architecture: the stdlib owns the mechanism, the compiler
    /// classifies the privileged operation, the application states law
    /// over the class. Applications do not write `effect secret_use;`
    /// — and may not, since the name now resolves to a built-in.
    SecretUse,
    /// A write to the process's standard output or standard error
    /// (`println`, `print`, `eprintln`, `eprint`, and every stdlib
    /// leaf writing fd 1 or 2). A SUB-CLASS of `syscall`: every
    /// carrier of it carries `syscall` too, so a contract over
    /// `syscall` covers it and one admitting `syscall` admits it. It
    /// exists so a law can single out the unstructured channel
    /// (`forbid reaches(program, effects(stdio)) avoiding
    /// std::log::*`) without forbidding every other syscall.
    Stdio,
}

impl EffectClass {
    /// Bits `EffectSet` reserves for the built-in classes; user
    /// classes start above them.
    pub const BUILTIN_BITS: u32 = 10;

    /// How many user-declared classes fit in the mask. `EffectSet` is
    /// a u64, so 54. Enforced at the `effect NAME;` declaration —
    /// a class with no bit unions as PURE, which would certify
    /// `@effects(none: {it})` on a fn that reaches a declared source.
    /// The overflow must fail closed, so it is rejected up front.
    pub const USER_CAPACITY: u32 = 64 - Self::BUILTIN_BITS;

    pub fn from_ident(s: &str) -> Option<EffectClass> {
        Some(match s {
            "syscall" => EffectClass::Syscall,
            "block" => EffectClass::Block,
            "time" => EffectClass::Time,
            "entropy" => EffectClass::Entropy,
            "env" => EffectClass::Env,
            "ffi" => EffectClass::Ffi,
            "publish" => EffectClass::Publish,
            "spawn" => EffectClass::Spawn,
            "recursion" => EffectClass::Recursion,
            "alloc" => EffectClass::Alloc,
            "secret_use" => EffectClass::SecretUse,
            "stdio" => EffectClass::Stdio,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            EffectClass::Syscall => "syscall",
            EffectClass::Block => "block",
            EffectClass::Time => "time",
            EffectClass::Entropy => "entropy",
            EffectClass::Env => "env",
            EffectClass::Ffi => "ffi",
            EffectClass::Publish => "publish",
            EffectClass::Spawn => "spawn",
            EffectClass::Recursion => "recursion",
            EffectClass::Alloc => "alloc",
            EffectClass::SecretUse => "secret_use",
            EffectClass::Stdio => "stdio",
            // resolved against `Program::effect_names` by the checker
            EffectClass::User(_) => "<user effect>",
        }
    }
}

/// #265 (2026-07-29): one asserted effect-class contract
/// (`@no_recursion` / `@no_ffi` / `@no_block` before a fn). Checked
/// in `hale-types::effects` over the callgraph witness engine; a
/// violation is a hard error carrying the offending call chain.
/// Extensible — the set grows with the frontier classification.
/// RFC #330: `@effects(depends: {A, B})` on a locus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependsSet {
    /// Declared subjects. A subject reaching the locus that is not
    /// named here is the violation — this is a COMPLETE declaration,
    /// like `publish:` and `causes:`, not a list of things to forbid.
    pub subjects: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectAssert {
    /// GH #265: the GENERAL form — `@effects(none: {syscall, block})`
    /// / `@effects(publish: {A, B})` / `@effects(none: {publish})`.
    /// Every `@no_*` flag below is documented sugar over this; the
    /// general form exists so a contract the sugar doesn't name
    /// (e.g. "no clock, but entropy is fine") is still expressible.
    Forbid(Vec<EffectClass>),
    /// `@effects(publish: {A, B})` — the allowed publish set. A
    /// publish to any subject outside the set is a violation; the
    /// closed topic set makes this exact.
    PublishSet(Vec<String>),
    /// `@effects(causes: {…})` — the effect classes this fn may
    /// cause ANYWHERE, following bus edges into subscribers. Reaches
    /// past the call graph because the message graph is declared.
    Causes(Vec<EffectClass>),
    /// #345: `@effects(is: {money})` — this fn/locus CARRIES the
    /// listed classes. The classification half of a user effect: the
    /// engine propagates what leaves carry, and this is how a leaf
    /// says what it carries.
    Carries(Vec<EffectClass>),
    /// #354: `@effects(only: {alloc})` — the CLOSED form of `none:`.
    /// The fn's inferred effect set must be a SUBSET of the listed
    /// classes.
    ///
    /// `none:` is open-ended, so it rots: a contract meaning "only
    /// allocates" has to enumerate every other class, and adding a
    /// class to the language silently widens every such contract. The
    /// complement is computed at check time from the live class
    /// universe (built-ins + declared user classes) rather than
    /// written down, so it cannot go stale.
    Only(Vec<EffectClass>),
    /// `@no_panic` — no reachable path can trap. Deliberately NOT an
    /// `EffectClass`: this is a different analysis (disposition
    /// coverage + trap-op selection over the fn's own body and its
    /// callees), not a query over the classified leaf frontier.
    NoPanic,
}

/// GH #723: one fn-level `@`-decorator as it was WRITTEN, kept with
/// its span.
///
/// The contract decorators — `@unbounded`, `@hot`, `@budget(...)`, the
/// `@no_*` effect-assertion sugar and the general `@effects(...)` —
/// state orthogonal things and so STACK, in any order. Once parsed
/// they merge into the flattened fields below (`unbounded` / `hot` /
/// `budget` / `effects`), which no longer say how many decorators were
/// written or where each one sat. The coherence rules over a stack (a
/// decorator given twice, a pair that contradicts) are therefore
/// check-time rules — see `hale-types::check` § decorator stacks — and
/// this is the record they read: the spelling for the message, the
/// span to point at.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDecorator {
    /// The decorator as spelled, without the `@`: `unbounded`, `hot`,
    /// `budget`, `no_syscall`, `deterministic`, `effects`, …
    pub name: String,
    pub span: Span,
}

/// GH #2134 (F.63): a fn's `@vectorize` assertion.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorizeAttr {
    /// `@vectorize(min_width: N)`: the narrowest vector, in lanes, the
    /// loops may be vectorized at. `None` asks only for a vector loop.
    pub min_width: Option<u32>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// v1.x-FORM-1: optional `fallible(T)` marker. When present,
    /// the fn can fail with a payload of type T; call sites
    /// MUST address the error via an `or` clause (see
    /// [`Expr::Or`]). Inside the body, `fail <expr>`
    /// (see [`Stmt::Fail`]) exits via the error path with the
    /// expression as the typed payload.
    pub fallible: Option<TypeExpr>,
    /// Stage-1 FFI (2026-05-22): optional `@ffi("c")` annotation
    /// marking this fn as an external C-ABI binding. When `Some`,
    /// `body` is a synthesized empty block (parser accepts no
    /// body; terminator is `;`) and downstream passes (typecheck,
    /// codegen) take the FFI-specific code paths. See
    /// `notes/ffi-design.md` and `spec/ffi.md`.
    pub ffi: Option<FfiAnnotation>,
    /// WASM entry-inversion (2026-06-16): `@export fn` marks a free
    /// function as a wasm module export, callable from the JS host.
    /// On a wasm build codegen emits an arena-less wrapper under the
    /// literal name (supplying the persistent program arena that
    /// `_hale_start` sets up) and passes the name to `wasm-ld
    /// --export=`. Native wrappers normally enter through the callback arena.
    pub export: bool,
    /// GH #18 item 1 (memory-bound proofs): `@unbounded fn` acknowledges
    /// that this fn intentionally allocates without a static bound (a
    /// cache, an operator-sized accumulator). It suppresses the
    /// memory-bound warning for every allocation site this fn owns — the
    /// greppable carve-out inside a `@bounded` locus, and an explicit
    /// silence under `--warn-unbounded-alloc`. Applies to free fns and
    /// locus methods alike.
    pub unbounded: bool,
    /// GH #1490: `@bounded_by(<name>) fn` — the fn's growth is real but
    /// bounded by an input, and `<name>` (an identifier or dotted name,
    /// as written; documentation, never resolved) says which: an
    /// in-memory mirror of the record, a queue of open requests. It
    /// silences exactly what `@unbounded` silences (the survey's sites
    /// in the fn and the hot-path lint's warnings), and is shown by
    /// `--dump-alloc-summary` and `--report-unbounded-use`. `@unbounded`
    /// says the growth is not yet understood; this states what bounds
    /// it. A fn carries at most one of the two (a check-time rule).
    pub bounded_by: Option<String>,
    /// Lever 2 (2026-07-16): `@budget(alloc_per_call = N)` — an opt-in
    /// hot-path contract asserting this fn performs at most `N` arena
    /// allocations per call (counting the literals/collection inserts the
    /// compiler sees, transitively through resolved callees, plus the
    /// known-allocating stdlib recv family; a loop-nested allocation is
    /// "unbounded per call"). Enforced as a hard error in
    /// [`crate`](hale-types)`::budget_check`. `@budget(alloc_per_call = 0)`
    /// is the zero-alloc certificate. Stacks with the other contract
    /// decorators in any order (GH #723); `@budget(alloc_per_call = 0)`
    /// with `@unbounded` is the one contradictory pair, diagnosed at
    /// check time.
    pub budget: Option<u32>,
    /// Gap D (2026-07-17): `@hot fn` — the author certifies this fn
    /// (or handler) is a hot path (per-frame / tight-loop / 100s-per-
    /// second class). Promotes the default-advisory hot-path
    /// allocation lint to HARD ERRORS inside this fn and enables the
    /// stricter perf hints (`snapshot()`-in-loop, whole-struct
    /// self-field replace). Stacks with `@budget(...)`:
    /// `@hot @budget(alloc_per_call = 0) fn send(...)`.
    pub hot: bool,
    /// #265: categoric effect assertions declared on this fn.
    pub effects: Vec<EffectAssert>,
    /// #265 step 5: quantitative `@budget(<dim> = N)` clauses beyond
    /// `alloc_per_call` — `stack_bytes`, `block_points`, `publish`,
    /// `fanout`. Checked in `hale-types::quantitative`.
    pub quantities: Vec<(QuantDim, u64)>,
    /// GH #1417: `@rpc` / `@rpc(requires: [R, …])` — the row this fn
    /// contributes to its seed's default surface. A locus fn's alone;
    /// the surface law says so of any other.
    pub rpc: Option<RpcAttr>,
    /// GH #2134 (F.63): `@vectorize` / `@vectorize(min_width: N)` —
    /// every innermost loop written in this fn's body must be
    /// vectorized by the build's optimizer on the build's target, at a
    /// vector width of at least `min_width` lanes when one is given, or
    /// the build fails at the loop with the reason. What the check can
    /// see cannot vectorize, it refuses first (`hale-types::vectorize`).
    pub vectorize: Option<VectorizeAttr>,
    /// GH #723: the contract decorators as written, in source order.
    /// Only the coherence check reads this; every other consumer reads
    /// the flattened fields. See [`FnDecorator`].
    pub decorators: Vec<FnDecorator>,
    pub body: Block,
    pub span: Span,
    /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
    pub id: NodeId,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericParam {
    pub name: Ident,
    pub bound: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    /// GH #265: `@secret name: T` — the value must not reach a bus
    /// publish or a log/file sink. Coarse (parameter-granular)
    /// taint; the choke-pointed sinks make it catch the real
    /// mistake (a key or token in a log line).
    pub secret: bool,
    pub span: Span,
    /// GH #1674: the `///` doc comment before it.
    pub doc: Doc,
}

// === Type expressions =====================================

#[derive(Debug, Clone, PartialEq)]
pub enum TypeExpr {
    Primitive(PrimType, Span),
    Named {
        path: QualifiedName,
        generic_args: Vec<TypeExpr>,
        span: Span,
    },
    Projection {
        class: ProjectionClass,
        inner: Box<TypeExpr>,
        span: Span,
    },
    Array {
        elem: Box<TypeExpr>,
        size: Option<Expr>,
        span: Span,
    },
    /// Bounded collection field type: `bounded[T; N]` — a
    /// fixed-capacity counted buffer laid out inline as
    /// `{ i64 len, [N x T] }`. Capacity is part of the type (K
    /// made value-level per F.22). Operated on via the grammar
    /// intrinsics `push`/`at`/`count`/`clear` and `for x in f`
    /// iteration — types stay method-free.
    Bounded {
        elem: Box<TypeExpr>,
        cap: u64,
        span: Span,
    },
    Tuple(Vec<TypeExpr>, Span),
    Function {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
        span: Span,
    },
}

impl TypeExpr {
    /// The form's name for a diagnostic — "an array", "a tuple" — so a
    /// refusal can name what it saw without Debug-formatting the node
    /// (which prints spans, GH #906 / #911 B3).
    pub fn form_name(&self) -> &'static str {
        match self {
            TypeExpr::Primitive(..) => "a primitive",
            TypeExpr::Named { .. } => "a named type",
            TypeExpr::Projection { .. } => "a projection",
            TypeExpr::Array { .. } => "an array",
            TypeExpr::Bounded { .. } => "a bounded array",
            TypeExpr::Tuple(..) => "a tuple",
            TypeExpr::Function { .. } => "a fn type",
        }
    }
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Primitive(_, s) => *s,
            TypeExpr::Named { span, .. } => *span,
            TypeExpr::Projection { span, .. } => *span,
            TypeExpr::Array { span, .. } => *span,
            TypeExpr::Bounded { span, .. } => *span,
            TypeExpr::Tuple(_, s) => *s,
            TypeExpr::Function { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum PrimType {
    Int,
    /// `U64` (GH #2121): a 64-bit unsigned integer, `0` through
    /// `2^64 - 1`, an LLVM `i64` read as unsigned. An integer literal
    /// whose place is a `U64` is one (range-checked where it is
    /// written). Arithmetic never wraps: overflow and division by zero
    /// are a runtime violation, `U64::wrapping_*` wrap modulo 2^64 and
    /// `U64::checked_*` fail instead.
    U64,
    /// The explicit fixed-width integers (GH #2132, F.64): `I32`,
    /// `U32`, `I16`, `U16`, `I8`, `U8`, each its declared width in every
    /// layout (a record, a `bounded` element, a locus field, a topic
    /// payload, a local), signed two's complement or unsigned. An integer
    /// literal whose place is one is one (range-checked where it is
    /// written). Arithmetic never wraps: overflow and division by zero
    /// are a runtime violation; `T::wrapping_*` wrap and `T::checked_*`
    /// fail instead. One widens implicitly only where nothing is lost
    /// ([`PrimType::widens_to`]); a narrowing is a cast with an `or`.
    I32,
    U32,
    I16,
    U16,
    I8,
    U8,
    Float,
    /// `Decimal<S>`: an i128 mantissa at the scale `S` (`mantissa ×
    /// 10⁻ˢ`), `S` from 0 to `decimal_literal::MAX_SCALE`. The scale is
    /// part of the type: two scales never unify. Plain `Decimal` is
    /// `Decimal<9>` (`decimal_literal::DEFAULT_SCALE`), the same type.
    Decimal(u8),
    /// `U256` (GH #1934): a 256-bit unsigned integer, an LLVM `i256`
    /// (32 bytes, the target's i256 alignment). No literal of its own;
    /// `U256::from_int(n)`, `U256::parse(s)` and `U256::from_be_bytes(b)`
    /// make one. Arithmetic never wraps: overflow and division by zero
    /// are a runtime violation, and `U256::checked_*` fail instead.
    U256,
    /// `I256` (GH #1934): the 256-bit signed (two's complement) twin of
    /// [`PrimType::U256`].
    I256,
    String,
    Bool,
    Time,
    Duration,
    Bytes,
    /// F.30 (2026-05-20): non-owning view over a BytesBuilder's
    /// buffer. Runtime layout identical to `Bytes` (same
    /// `[i64 len][u8 data]` pointer), but typecheck-distinct.
    /// Returned by `BytesBuilder.view()`. Coerces to `Bytes`
    /// implicitly at function-argument READ positions; rejected
    /// at storage positions whose declared type is `Bytes`
    /// (caller must explicitly `.clone_to_bytes()` for owned
    /// storage). Storage AS `BytesView` is allowed and signals
    /// the non-owning intent in the type signature.
    BytesView,
    /// F.30 companion: non-owning view over a BytesBuilder's
    /// NUL-terminated buffer (same lifetime contract as
    /// `BytesView`; same construction site, just the C-string
    /// reading shape). Returned by `BytesBuilder.text_view()`.
    /// Coerces to `String` at fn-arg read positions, rejected
    /// at `String`-typed storage.
    StringView,
    /// #3 (2026-06-13): a raw `{ptr, len}` writable/readable window —
    /// the A1 zero-copy ring-write slot and a `MirrorRing` readable /
    /// writable window. Runtime layout is the view struct `{ptr, i64}`
    /// (here `{base, len}`, NOT the `[i64 len][data]` Bytes shape), so
    /// `std::bytes::{read_*, at, find_byte, write_*}` read/write it
    /// directly via their `_raw` siblings. Length is carried in the
    /// struct, not a prefix.
    BytesMut,
}

impl PrimType {
    /// Plain `Decimal`: `Decimal<9>`.
    pub const DECIMAL: PrimType = PrimType::Decimal(crate::decimal_literal::DEFAULT_SCALE);

    /// The scale of a `Decimal<S>`, `None` for every other primitive.
    pub fn decimal_scale(self) -> Option<u8> {
        match self {
            PrimType::Decimal(s) => Some(s),
            _ => None,
        }
    }

    /// A machine integer's width in bits and whether it is signed: `Int`
    /// (64, signed) and `U64` (64, unsigned). `None` for every other
    /// primitive, the 256-bit integers included. What the unit dialect
    /// admits as a scalar's base (GH #2131): a quantity, an identity or a
    /// range counts one of these, in its width and its signedness.
    pub fn machine_int(self) -> Option<(u32, bool)> {
        match self {
            PrimType::Int => Some((64, true)),
            PrimType::U64 => Some((64, false)),
            PrimType::I32 => Some((32, true)),
            PrimType::U32 => Some((32, false)),
            PrimType::I16 => Some((16, true)),
            PrimType::U16 => Some((16, false)),
            PrimType::I8 => Some((8, true)),
            PrimType::U8 => Some((8, false)),
            _ => None,
        }
    }

    /// GH #2132: the machine integer of `bits` and `signed`, the inverse
    /// of [`PrimType::machine_int`].
    pub fn from_machine_int(bits: u32, signed: bool) -> Option<PrimType> {
        Some(match (bits, signed) {
            (64, true) => PrimType::Int,
            (64, false) => PrimType::U64,
            (32, true) => PrimType::I32,
            (32, false) => PrimType::U32,
            (16, true) => PrimType::I16,
            (16, false) => PrimType::U16,
            (8, true) => PrimType::I8,
            (8, false) => PrimType::U8,
            _ => return None,
        })
    }

    /// GH #2132: the fixed-width integers narrower than 64 bits, widest
    /// first.
    pub const NARROW_INTS: [PrimType; 6] =
        [PrimType::I32, PrimType::U32, PrimType::I16, PrimType::U16, PrimType::I8, PrimType::U8];

    /// GH #2132: a fixed-width integer narrower than 64 bits (`I32` …
    /// `U8`).
    pub fn is_narrow_int(self) -> bool {
        self.machine_int().is_some_and(|(bits, _)| bits < 64)
    }

    /// GH #2121, #2132: a machine integer other than `Int`, whose integer
    /// literals are typed from their place (`U64`, `I32` … `U8`).
    pub fn is_fixed_int(self) -> bool {
        self != PrimType::Int && self.machine_int().is_some()
    }

    /// GH #2132: the smallest and largest value of a machine integer.
    pub fn int_bounds(self) -> Option<(i128, i128)> {
        let (bits, signed) = self.machine_int()?;
        Some(if signed {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        } else {
            (0, (1i128 << bits) - 1)
        })
    }

    /// GH #2132 (F.64): whether a value of `self` flows into a place of
    /// `to` implicitly: only where nothing is lost. Into a wider integer
    /// of the same signedness, an unsigned one into a strictly wider
    /// signed one, and anything into `Int` that fits (a `U64` does not).
    /// Never the type itself (that is no conversion) and never a
    /// narrowing, which is a cast with an `or`.
    pub fn widens_to(self, to: PrimType) -> bool {
        let (Some((fb, fs)), Some((tb, ts))) = (self.machine_int(), to.machine_int()) else { return false };
        if self == to {
            return false;
        }
        // a signed value may be negative, which no unsigned type holds
        !(fs && !ts) && tb > fb
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QualifiedName {
    pub segments: Vec<Ident>,
    pub span: Span,
}

// === Statements and expressions ===========================

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// Trailing expression (no `;`, immediately before the closing
    /// `}`). When the block is used as an expression (Expr::Block
    /// body, Expr::If arm body), this is the block's value. When
    /// the block is used in stmt-context (function body, loop
    /// body, etc.), the tail is lowered for side effects and its
    /// value is discarded — symmetric with how Rust treats a
    /// trailing expression at the end of a statement-context block.
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        is_mut: bool,
        name: Ident,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    /// Tuple-destructuring let: `let (a, b) = pair;` (or with
    /// `mut`). Flat only — nested patterns wait until a real
    /// need surfaces. The value's type must be a tuple of
    /// matching arity; each `names[i]` binds the i-th component
    /// in the surrounding scope.
    LetTuple {
        is_mut: bool,
        names: Vec<Ident>,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    Assign {
        target: LValue,
        op: AssignOp,
        value: Expr,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    If(IfStmt),
    Match(MatchStmt),
    For {
        name: Ident,
        iter: Expr,
        body: Block,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    While {
        cond: Expr,
        body: Block,
        span: Span,
    },
    Return(Option<Expr>, Span),
    Break(Span),
    Continue(Span),
    /// v1.x-FORM-1: `fail <expr>;` — symmetric to `return` but
    /// exits via the error path of a fallible fn. The expression
    /// is the typed payload; the fn must be declared
    /// `fallible(T)` and the payload type must match T at
    /// typecheck.
    Fail {
        value: Expr,
        span: Span,
    },
    /// Explicit cooperative yield point (m26b). `yield;` drains the
    /// program-wide bus queue at this point, processing any
    /// pending substrate cells. Per spec/runtime.md cooperative
    /// yield points include "explicit `yield` (rare, for
    /// long-running computations)" — the implicit yield points
    /// (handler exit, lifecycle transition, bus dispatch) cover
    /// most cases; `yield` is for the exceptional long-internal-
    /// loop case where you want pending events to fire mid-body.
    Yield(Span),
    /// Ends the current locus's lifecycle from inside one of its own
    /// methods — the locus analogue of `return` (which ends a fn).
    /// `terminate;` sets the locus's `__drain_requested` latch and
    /// exits the current method; when the method/run coro completes
    /// with the latch set, the runtime runs the locus's normal
    /// drain → dissolve → reclaim. Only valid inside a locus method
    /// body. The in-grain "I'm done, reclaim me" signal for an
    /// accept'd child (e.g. a connection that hit EOF) — it INVOKES
    /// the declarative teardown early, never a manual free.
    Terminate(Span),
    Block(Block),
    Recovery {
        op: RecoveryOp,
        args: Vec<Expr>,
        modifier: Option<RecoveryModifier>,
        span: Span,
    },
    /// v1.x-VIOLATE (F.27): `violate NAME;` or
    /// `violate NAME with <expr>;`. Statement-level, divergent
    /// (typechecked as Never). `name` resolves to a closure
    /// declared on the enclosing locus; the typechecker enforces
    /// that the target closure is `epoch inline`. The optional
    /// payload becomes a `payload` field on the synthesized
    /// ClosureViolation; named field snapshots come from the
    /// closure's `captures:` clause.
    Violate {
        name: Ident,
        payload: Option<Expr>,
        span: Span,
    },
    /// Bus send: `subject <- value;`. The `subject` expression must
    /// resolve to a string-typed value naming a publish-declared
    /// channel; the value's type must match the channel's declared
    /// payload type. The compiler verifies both at type-check time.
    ///
    /// Phase 3 routing keys (2026-05-25): when the targeted topic
    /// declares `on_unmatched: fail`, the publish becomes a
    /// fallible expression — `K <- value or raise` /
    /// `or handler(err)` / `or discard` / `or fail <payload>` —
    /// and the optional `or_disposition` carries the handler. The
    /// typechecker requires it on fail-topic publishes and
    /// rejects it on swallow/fallback/unkeyed publishes.
    Send {
        subject: Expr,
        value: Expr,
        or_disposition: Option<OrDisposition>,
        span: Span,
        /// Snapshot identity, minted after desugar (F.40 1.1b); NONE until then.
        id: NodeId,
    },
    /// A1 zero-copy ring write: `Topic.write(max) { w => body ; len }`.
    /// Reserves up to `max` bytes in the (layout-bound) `topic`'s ring,
    /// binds the writable view `binding` (a `BytesMut` over the slot) over
    /// the `body`, then commits the byte count the body's tail expression
    /// yields. The reserve/commit are scoped to the body so the view can't
    /// escape and the commit can't be forgotten.
    ShmWrite {
        topic: Ident,
        max: Box<Expr>,
        binding: Ident,
        body: Block,
        span: Span,
    },
    Expr(Expr),
}

impl Stmt {
    /// The statement's source span. Used by DWARF line-table
    /// emission (debug story stage 2) and available to any
    /// diagnostic that has a Stmt in hand. Block statements
    /// report their first inner statement's span (a bare `{ }`
    /// carries no span of its own); an empty block falls back
    /// to its tail expression or a zero span.
    pub fn span(&self) -> Span {
        match self {
            Stmt::Let { span, .. }
            | Stmt::LetTuple { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::For { span, .. }
            | Stmt::While { span, .. }
            | Stmt::Return(_, span)
            | Stmt::Break(span)
            | Stmt::Continue(span)
            | Stmt::Fail { span, .. }
            | Stmt::Yield(span)
            | Stmt::Terminate(span)
            | Stmt::Recovery { span, .. }
            | Stmt::Violate { span, .. }
            | Stmt::Send { span, .. }
            | Stmt::ShmWrite { span, .. } => *span,
            Stmt::If(i) => i.span,
            Stmt::Match(m) => m.span,
            Stmt::Expr(e) => e.span(),
            Stmt::Block(b) => b
                .stmts
                .first()
                .map(|s| s.span())
                .or_else(|| b.tail.as_ref().map(|t| t.span()))
                .unwrap_or(Span::new(0, 0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum AssignOp {
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LValue {
    pub head: Ident,
    pub tail: Vec<LValueSeg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LValueSeg {
    Field(Ident),
    Index(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct IfStmt {
    pub cond: Expr,
    pub then_block: Block,
    pub else_block: Option<Box<ElseBranch>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElseBranch {
    Else(Block),
    ElseIf(IfStmt),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchStmt {
    pub scrutinee: Expr,
    pub arms: Vec<MatchArm>,
    pub span: Span,
    /// The spelling the match was parsed from (GH #1995 E3): a written
    /// `match`, or one of the forms the parser desugars to a match
    /// (`if let`, `let … else`, a pattern `let`). Everything downstream
    /// sees an ordinary match; this says only which rules and words the
    /// checker uses for it.
    pub form: MatchForm,
}

/// What a [`MatchStmt`] was written as (GH #1995 E3). Every form but
/// `Match` is a match of two arms or one, built by the parser:
///
/// * `IfLet` / `IfLetElse`: `if let P = e { A } [else { B }]` is
///   `match e { P -> { A }, _ -> { B } }` (`{ }` with no `else`).
/// * `LetElse`: `let P = e else { B };` binds `P`'s names after the
///   statement: `let x = match e { P -> x, _ -> { B } };` (a tuple of
///   the names for several, a statement match for none). The `else`
///   block must leave (F.48's judgment), which the check holds it to.
/// * `Let`: `let P = e;` with a pattern that is not a name or a tuple
///   of names: the same, with no `_` arm, so a pattern that can fail to
///   match is refused by exhaustiveness, worded "add `else { … }`".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MatchForm {
    #[default]
    Match,
    IfLet,
    IfLetElse,
    LetElse,
    Let,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: MatchArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MatchArmBody {
    Expr(Expr),
    Block(Block),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Literal(Literal, Span),
    Wildcard(Span),
    Binding(Ident),
    Constructor {
        path: QualifiedName,
        args: Vec<Pattern>,
        span: Span,
    },
    Tuple(Vec<Pattern>, Span),
    /// GH #2069 (F.58): a variant named with a leading dot, `.Variant`
    /// or `.Variant(p, …)`, against a value whose type is an enum. It
    /// means exactly `E::Variant` with `E` the scrutinee's enum: the
    /// checker resolves it against the scrutinee's type and records the
    /// variant for lowering (`typed_bodies`' `variant_patterns`), so no
    /// later pass names the enum from the spelling. `args` is empty for
    /// `.Variant`, as a constructor's is for `E::Variant`.
    DotVariant {
        variant: Ident,
        args: Vec<Pattern>,
        span: Span,
    },
    /// GH #1995 E2: an or-pattern, `A | B | C`: two or more
    /// alternatives, the arm matching when one of them does (tried left
    /// to right). Only ever a match arm's whole pattern: the parser
    /// refuses a `|` inside a tuple or a variant's values, so no
    /// alternative is itself an `Or` and no consumer meets one nested.
    /// Every alternative binds the same names at the same types (the
    /// checker's rule).
    Or(Vec<Pattern>, Span),
}

/// A string literal's text as written between its quotes: the escapes
/// a reader needs (`\"`, `\\`, `\n`, `\t`, `\r`), everything else as is.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

impl Pattern {
    /// The alternatives an arm's pattern tries: an or-pattern's, or the
    /// pattern alone.
    pub fn alternatives(&self) -> &[Pattern] {
        match self {
            Pattern::Or(alts, _) => alts,
            other => std::slice::from_ref(other),
        }
    }

    /// The pattern as a diagnostic quotes it: its source spelling, near
    /// enough (a string literal is re-escaped, a decimal keeps its
    /// digits).
    pub fn text(&self) -> String {
        let list = |ps: &[Pattern], sep: &str| ps.iter().map(Pattern::text).collect::<Vec<_>>().join(sep);
        match self {
            Pattern::Literal(lit, _) => match lit {
                Literal::Int(n) => n.to_string(),
                Literal::U64(n) => n.to_string(),
                Literal::Float(f) if f.fract() == 0.0 && f.is_finite() => format!("{f}.0"),
                Literal::Float(f) => f.to_string(),
                Literal::Decimal(d) => format!("{d}d"),
                Literal::String(s) => format!("\"{}\"", quoted(s)),
                Literal::Bool(b) => b.to_string(),
                Literal::Nil => "nil".to_string(),
                Literal::Time(t) => t.clone(),
                Literal::Bytes(b) => format!("b\"{}\"", quoted(&String::from_utf8_lossy(b))),
                Literal::Quantity { value, unit } => format!("{value}{unit}"),
            },
            Pattern::Wildcard(_) => "_".to_string(),
            Pattern::Binding(id) => id.name.clone(),
            Pattern::Constructor { path, args, .. } => {
                let p = path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
                if args.is_empty() {
                    p
                } else {
                    format!("{p}({})", list(args, ", "))
                }
            }
            Pattern::DotVariant { variant, args, .. } => {
                if args.is_empty() {
                    format!(".{}", variant.name)
                } else {
                    format!(".{}({})", variant.name, list(args, ", "))
                }
            }
            Pattern::Tuple(ps, _) => format!("({})", list(ps, ", ")),
            Pattern::Or(ps, _) => list(ps, " | "),
        }
    }

    /// Where the pattern is written.
    pub fn span(&self) -> Span {
        match self {
            Pattern::Literal(_, s) | Pattern::Wildcard(s) | Pattern::Tuple(_, s) | Pattern::Or(_, s) => *s,
            Pattern::Binding(id) => id.span,
            Pattern::Constructor { span, .. } | Pattern::DotVariant { span, .. } => *span,
        }
    }
}

/// Recovery primitives invokable from `on_failure` bodies.
///
/// m55 (per The Design's vertical-only-flow): the vocabulary is
/// **restart / restart_in_place / quarantine / bubble +
/// reorganize**. `drain` and `dissolve` are lifecycle methods,
/// not recovery operations — invoking them in `on_failure`
/// would overlap with `bubble(err)` (failure propagates up,
/// runs the lifecycle teardown). Two spellings for one concept
/// violates substrate-invariance, so v0.1 removes them from
/// the recovery vocabulary entirely. To end a locus's role on
/// failure, use `bubble(err)`.
#[derive(Debug, Clone, PartialEq, Copy)]
pub enum RecoveryOp {
    Restart,
    RestartInPlace,
    Quarantine,
    Reorganize,
    Bubble,
}

impl RecoveryOp {
    /// The op a statement-head word spells (`restart`, `bubble`, ...).
    /// The words are contextual keywords: a recovery statement is the
    /// word followed by `(` at statement head, and the same spelling is
    /// an ordinary name everywhere else.
    pub fn from_word(word: &str) -> Option<RecoveryOp> {
        Some(match word {
            "restart" => RecoveryOp::Restart,
            "restart_in_place" => RecoveryOp::RestartInPlace,
            "quarantine" => RecoveryOp::Quarantine,
            "reorganize" => RecoveryOp::Reorganize,
            "bubble" => RecoveryOp::Bubble,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecoveryModifier {
    For(Expr),
    Until(Expr),
}

/// GH #921: a stable identity for the two expression shapes that can
/// PRODUCE a locus — a struct literal and a call.
///
/// Codegen lowers CLONES of every declaration (`locus_decls`,
/// `user_fn_decls`, the per-instantiation `LocusInfo` clone), so a
/// node's address is not its identity and a span is not either: the
/// stdlib is parsed in its own coordinate space and overlaps user file
/// ranges. An id carried by the node survives every clone, which is
/// what the ownership pre-pass (`hale_types::ownership`, F.39) keys
/// its side table on.
///
/// Ids are handed out by that pre-pass over the merged, desugared
/// program; every other consumer of the AST sees [`NodeId::NONE`] and
/// is unaffected. Two clones of one generic template share an id, and
/// so do the before / after of an in-place rewrite that preserves it —
/// both are the same source expression, which is exactly what the id
/// means.
///
/// `PartialEq` deliberately ignores the id: `Expr: PartialEq` is used
/// across the frontend to compare SHAPES, and an identity that made
/// two structurally equal expressions unequal would silently change
/// those answers.
#[derive(Debug, Clone, Copy, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    /// No identity: a node the snapshot never minted, or one
    /// synthesized after it ran.
    pub const NONE: NodeId = NodeId(u32::MAX);

    pub fn is_none(self) -> bool {
        self.0 == u32::MAX
    }
}

impl PartialEq for NodeId {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimBinder {
    pub name: Ident,
    pub sort: Ident,
    pub parameter: Option<Ident>,
}

/// Quantification is confined to theorem arguments. It never adds a
/// function parameter, an executable call or a runtime type.
#[derive(Debug, Clone, PartialEq)]
pub enum ClaimProposition {
    Forall(Vec<ClaimBinder>, Box<Self>),
    Exists(Vec<ClaimBinder>, Box<Self>),
    Implies(Box<Self>, Box<Self>),
    Not(Box<Self>),
    Atom(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Literal(Literal, Span),
    Ident(Ident),
    Path(QualifiedName),
    KwSelf(Span),

    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
        span: Span,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        span: Span,
        /// GH #921: see [`NodeId`]. `NodeId::NONE` until the snapshot
        /// mints the program.
        id: NodeId,
    },
    Field {
        receiver: Box<Expr>,
        name: Ident,
        span: Span,
    },
    Index {
        receiver: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    Path2 {
        receiver: Box<Expr>,
        name: Ident,
        span: Span,
    },
    Tuple(Vec<Expr>, Span),
    Array(Vec<Expr>, Span),
    Struct {
        path: QualifiedName,
        inits: Vec<StructInit>,
        span: Span,
        /// GH #921: see [`NodeId`]. `NodeId::NONE` until the snapshot
        /// mints the program.
        id: NodeId,
    },
    Block(Block),
    If(Box<IfStmt>),
    Match(Box<MatchStmt>),
    Sum(Box<Expr>, Span),
    Prod(Box<Expr>, Span),
    /// Approximate-equality assertion. Only valid inside a closure
    /// block; the parser produces this only in that context.
    Approx {
        left: Box<Expr>,
        right: Box<Expr>,
        tolerance: Box<Expr>,
        span: Span,
    },
    /// Integer range `lo..hi` (exclusive) or `lo..=hi`
    /// (inclusive). v0 surface only allows ranges in for-loop
    /// iterator position; using one elsewhere lowers to nothing
    /// useful in codegen and is rejected at typecheck.
    Range {
        lo: Box<Expr>,
        hi: Box<Expr>,
        inclusive: bool,
        span: Span,
    },
    /// Array-literal repetition `[val; N]`. Evaluates `val` once
    /// and fills an N-element fixed array with the result. `count`
    /// must be a const Int literal at v0 (no const evaluation
    /// engine); the parser enforces that by accepting only
    /// integer-literal counts at parse time. Resolves
    /// `notes/hale-friction.md` 2026-05-10 float-surface-gaps
    /// sub-bullet 3 (`[0.0; 8]` enumeration noise).
    ArrayRepeat {
        val: Box<Expr>,
        count: u64,
        span: Span,
    },
    /// v1.x-FORM-1: `<inner> or <disposition>` — addresses the
    /// error of a fallible call. `inner` must be of fallible
    /// type at typecheck; `disposition` is either `raise`
    /// (convert to closure violation) or a substitute
    /// expression (use as fallback value). Right-associative:
    /// `a() or b() or raise` parses as
    /// `a() or (b() or raise)`.
    ///
    /// On the substitute RHS, the identifier `err` is in scope
    /// (implicit binding) and resolves to the typed payload —
    /// this is a typecheck rule, not a syntactic one. From the
    /// AST's view, the substitute body is just an ordinary
    /// expression.
    Or {
        inner: Box<Expr>,
        disposition: OrDisposition,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum OrDisposition {
    /// `or raise` — diverge by raising a closure violation
    /// carrying the fallible's payload. The expression's value
    /// type collapses to the underlying success type since this
    /// branch doesn't return.
    Raise(Span),
    /// `or <expr>` — substitute the fallback value. The
    /// expression must be of the success type at typecheck.
    Substitute(Box<Expr>),
    /// `or discard` — swallow the error and substitute Unit.
    /// Sugar for `or noop(err)` with a no-op handler — the agent
    /// pattern the wordfreq-corpus library-shape handoff
    /// surfaced. The underlying call's success type MUST be
    /// Unit; otherwise the typechecker rejects with a hint to
    /// use an explicit substitute value.
    Discard(Span),
    /// B3 / G6 — `or fail <payload>`: symmetric to `or raise` but
    /// the err branch builds a fresh payload value of the
    /// enclosing fallible fn's declared error type, then exits
    /// via the error path. Lets a caller translate one error
    /// payload into another without bouncing through a helper.
    Fail(Box<Expr>, Span),
    /// GH #255 phase 1 — `or wait`: a delivery-mode MODIFIER on a
    /// publish to a transport-bound topic, not a member of the
    /// fallible family (the send stays non-fallible). During a
    /// transient refusal — v1: the connect-binding loss window —
    /// the publisher parks until the binding re-arms instead of
    /// taking the counted `dropped_lost` drop. A structurally
    /// permanent refusal (binding declared dead, process
    /// teardown) wakes the publisher into the raise path rather
    /// than hanging. Legal only on `Stmt::Send` to a
    /// transport-bound topic; the typechecker rejects it
    /// anywhere else ("nothing to wait for").
    Wait(Span),
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Literal(_, s) => *s,
            Expr::Ident(i) => i.span,
            Expr::Path(p) => p.span,
            Expr::KwSelf(s) => *s,
            Expr::Binary { span, .. } => *span,
            Expr::Unary { span, .. } => *span,
            Expr::Call { span, .. } => *span,
            Expr::Field { span, .. } => *span,
            Expr::Index { span, .. } => *span,
            Expr::Path2 { span, .. } => *span,
            Expr::Tuple(_, s) => *s,
            Expr::Array(_, s) => *s,
            Expr::Struct { span, .. } => *span,
            Expr::Block(b) => b.span,
            Expr::If(i) => i.span,
            Expr::Match(m) => m.span,
            Expr::Sum(_, s) => *s,
            Expr::Prod(_, s) => *s,
            Expr::Approx { span, .. } => *span,
            Expr::Range { span, .. } => *span,
            Expr::ArrayRepeat { span, .. } => *span,
            Expr::Or { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructInit {
    pub name: Ident,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    NotEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Int(i64),
    /// GH #2121: a decimal integer literal past `Int`'s max, 2^63
    /// through 2^64 - 1. Only a `U64` holds it, so it is a `U64` by
    /// itself; an `Int` literal is one only where its place is.
    U64(u64),
    Float(f64),
    Decimal(String),
    String(String),
    Bool(bool),
    Nil,
    Time(String),
    Bytes(Vec<u8>),
    /// GH #1076: `500ms`, `3bp`, `1_250_000USD` — an integer
    /// immediately followed by a unit's name, as written; the catalogue
    /// says which unit (the time units are the stdlib's, U4). Its
    /// magnitude is any value of a `U64` (GH #2131): a count of a
    /// quantity counting one may be past `Int`'s max.
    Quantity { value: u64, unit: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
    /// F.40 phase 2: the snapshot identity of an identifier EXPRESSION
    /// (`Expr::Ident`), a `Use` site. `NodeId::NONE` until the mint, and
    /// on every other identifier (a declaration's name, a field, a path
    /// segment), which is not a site. A clone keeps it, as an `Expr`
    /// clone keeps its call's.
    pub id: NodeId,
}

impl Ident {
    /// An identifier with no identity: the parser's, and every one a
    /// pass synthesizes. The mint numbers the ones that are sites.
    pub fn new(name: impl Into<String>, span: Span) -> Self {
        Ident { name: name.into(), span, id: NodeId::NONE }
    }
}

/// GH #746: the author's spelling of an import-alias path head.
///
/// An alias is scoped to the seed that declares it, but the
/// path-rename table the whole build resolves `alias::Name` through is
/// keyed by the alias as written. When two seeds bind the same alias
/// name to DIFFERENT libraries, the CLI gives each binder its own head
/// (`u` -> `u$0`) and re-heads that seed's own references, so the
/// table can tell them apart. `$` cannot occur in an identifier, so a
/// head carrying one is always a scoped alias, and the part before it
/// is what the author wrote — the spelling a diagnostic shows.
pub fn unscoped_alias(head: &str) -> &str {
    match head.split_once('$') {
        Some((author, _)) => author,
        None => head,
    }
}

/// GH #774: the spelling an imported seed's claim group reference is
/// bound to when NO declaration in that seed answers it.
///
/// A claim's vocabulary is its own seed's (spec `verification.md`).
/// The import rename table only holds the names a seed DECLARES, so
/// a reference nothing in the seed declares used to travel through
/// the merge exactly as written — and an importer that happened to
/// declare a group of that name captured it, so the defining seed's
/// "unknown group" error disappeared and the law was evaluated
/// against a stranger's group. Binding the reference to its seed at
/// the merge keeps it unresolved in EVERY build: an undeclared group
/// is an error wherever the seed is compiled from.
///
/// The marker is a name, not a side table, for the same reason the
/// scoped alias above is: it survives the merge without anyone
/// remembering to carry it. `$` cannot occur in an identifier, so the
/// sentinel is unspeakable in user source AND the author's spelling
/// is recoverable from the spelling itself — which is what keeps a
/// synthesized `__lib_…` out of the diagnostic (the demangle map is
/// keyed off real renames and would have nothing to say about one).
pub fn unbound_group_sentinel(seed_id: &str, name: &str) -> String {
    format!("__unbound${}${}", name, seed_id)
}

/// The built-in group: every fn-bearing declaration of the closing
/// entrypoint's own seed, resolved in the world that evaluates the
/// clause (an adopting entrypoint's, for a constitution's). It needs
/// no declaration, and a program may not declare a group of its own
/// under the name.
pub const PROGRAM_GROUP: &str = "program";

/// The one address class `require listens(all G, <class>)` takes (F.69,
/// GH #2227): `loopback` — `127.0.0.0/8`, `::1`, `localhost`, or a Unix
/// socket path.
pub const LISTEN_CLASS_LOOPBACK: &str = "loopback";

/// Whether a group operand names a group nobody declares: the built-in
/// [`PROGRAM_GROUP`], or a stdlib module written inline
/// (`avoiding std::log::*`), which stands for the group of that one
/// member. Neither is a name the rename table or the unbound sentinel
/// may touch.
pub fn is_implicit_group_name(name: &str) -> bool {
    name == PROGRAM_GROUP || name.starts_with("std::") || imported_program_alias(name).is_some()
}

/// F.69 (GH #2223): the name the parser gives a difference written
/// inline in a claim operand, `forbid reaches(program except { cli },
/// …)`. The parser declares the group (a `GroupDecl` it appends to the
/// program's items, told from an authored one by this name) and the
/// operand names it; the name is the set's spelling under a prefix no
/// identifier can carry (`@`), so two operands spelling one set name
/// one group and no source can declare or write it. It is a group of
/// its seed in every other way: an import mangles it as it mangles a
/// declared group, so two seeds' same-spelled sets are two groups, and
/// an imported one's `program` is its own seed's. The spelling comes
/// back for a diagnostic through [`inline_difference_display`], from
/// the name or from the import's demangled `alias::name`.
pub fn inline_difference_name(base: &str, except: &[GroupMember]) -> String {
    let ex: Vec<String> = except.iter().map(GroupMember::display).collect();
    format!("{INLINE_DIFFERENCE_PREFIX}{base} except {{ {} }}", ex.join(", "))
}

/// The prefix an [`inline_difference_name`] carries.
const INLINE_DIFFERENCE_PREFIX: &str = "except@";

/// Whether `name` is one [`inline_difference_name`] made, as the parser
/// left it (an import mangles it like any declaration's name).
pub fn is_inline_difference_name(name: &str) -> bool {
    name.starts_with(INLINE_DIFFERENCE_PREFIX)
}

/// The author's spelling of an inline difference, from its name or from
/// the demangled `alias::name` of an imported one (`alias::program
/// except { cli }`); any other name as it is.
pub fn inline_difference_display(name: &str) -> String {
    match name.find(INLINE_DIFFERENCE_PREFIX) {
        Some(at) => format!("{}{}", &name[..at], &name[at + INLINE_DIFFERENCE_PREFIX.len()..]),
        None => name.to_string(),
    }
}

/// [`PROGRAM_GROUP`] as an imported application's law means it (GH
/// #2217): every fn-bearing declaration of the seed imported as
/// `alias`, the group of the one member `alias::*`. A clause of an
/// imported `main locus`, inline or adopted, is judged against that
/// main's own declarations, never the importer's. `@` cannot occur in
/// an identifier, so no program can declare or write the name.
pub fn imported_program_group(alias: &str) -> String {
    format!("{PROGRAM_GROUP}@{alias}")
}

/// The alias an [`imported_program_group`] name names, or `None` for any
/// other name.
pub fn imported_program_alias(name: &str) -> Option<&str> {
    name.strip_prefix(PROGRAM_GROUP).and_then(|r| r.strip_prefix('@'))
}

/// The author's spelling inside an [`unbound_group_sentinel`], or
/// `None` for any other name.
pub fn unbound_group_name(raw: &str) -> Option<&str> {
    raw.strip_prefix("__unbound$")
        .and_then(|rest| rest.split_once('$'))
        .map(|(name, _)| name)
}
