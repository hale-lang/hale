//! Checked type identity at operators, conversions, calls and publications.
use hale_frontend::snapshot::{Config, Snapshot};
use hale_model::{
    proof::{meaning::*, SendWord},
    ApplicationModel, TopicId,
};

fn model(src: &str) -> ApplicationModel {
    let program = hale_syntax::parse_source(src).expect("ordinary Hale");
    let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
        panic!("snapshot")
    };
    snap.demand_model().expect("well typed").clone()
}

fn fraction(n: &str, d: &str) -> Option<Ratio> {
    Some(Ratio {
        numerator: n.into(),
        denominator: d.into(),
    })
}

#[test]
fn quantity_operators_use_the_checked_result_and_same_nominal_domain() {
    let src = r#"
        unit cent;
        unit USD = 100 cent;
        type Money = quantity Int in cent;
        type Cash = Money;
        type Dollars = Money in USD { round: half_even; }
        fn total(x: Cash, y: Money) -> Money { return x + y; }
        fn report(v: Money) -> Dollars { return Dollars(v); }
        fn main() {}
    "#;
    let model = model(src);
    let m = &model.analyses.proof_bodies.meanings;
    let (&id, total) = m.functions.iter().find(|(_, s)| s.name == "total").unwrap();
    assert_eq!(total.result.ty, Meaning::Scalar("Money".into()));
    assert_eq!(total.params[0].ty, total.result.ty);
    assert_eq!(total.params[1].ty, total.result.ty);
    assert_ne!(total.params[0].provenance, total.params[1].provenance);
    let domain = m.arithmetic(&total.result).unwrap();
    assert_eq!(domain.carrier, Carrier::INT);
    let money = domain.scalar.unwrap();
    assert_eq!(money.kind, Kind::Quantity);
    assert_eq!(money.dimension.as_deref(), Some("cent"));
    assert_eq!(money.scale, fraction("1", "1"));
    let start = src.find("x + y").unwrap() as u32;
    assert_eq!(m.expression(id, start, start + 5), Some(&total.result.ty));
    assert_eq!(
        m.expression(id, start, start + 1),
        Some(&total.params[0].ty)
    );
    let (&fid, report) = m
        .functions
        .iter()
        .find(|(_, s)| s.name == "report")
        .unwrap();
    assert_eq!(m.expression(fid, start, start + 5), None);
    let target = m.scalar(&report.result.ty).unwrap();
    assert_eq!(target.scale, fraction("100", "1"));
    assert_eq!(target.rounding, Some(Rounding::HalfEven));
    let cast = m.conversions[&fid]
        .iter()
        .find(|c| matches!(c.site, Site::Cast(_)))
        .unwrap();
    assert_eq!(cast.to, report.result.ty);
    assert_eq!(cast.kind, ConversionKind::Narrowing);
    assert_eq!(cast.scale, fraction("1", "100"));
    assert_eq!(
        cast.policy,
        Some(Policy::Round {
            policy: Rounding::HalfEven,
            from_type: true
        })
    );
}

#[test]
fn keys_and_calls_keep_distinct_domains_through_composite_fields() {
    let model = model(
        r#"
        type RequestId = distinct Int;
        type Other = distinct Int;
        type Alias = RequestId;
        type Envelope { id: Alias; }
        type Outer { payload: Envelope; }
        topic Requests { payload: Envelope; keyed_by id; }
        fn read_key(m: Outer) -> RequestId { return m.payload.id; }
        fn keep(k: RequestId) -> RequestId { return k; }
        fn project(m: Outer) -> RequestId { return keep(read_key(m)); }
        fn other(k: Other) -> Other { return k; }
        fn main() {}
    "#,
    );
    let m = &model.analyses.proof_bodies.meanings;
    let key = m.topic_key(TopicId(0)).unwrap();
    assert_eq!(key.ty, Meaning::Scalar("RequestId".into()));
    let project = m.signature("project").unwrap();
    assert_eq!(&project.result.ty, &key.ty);
    assert_eq!(
        m.field(&project.params[0].ty, &["payload", "id"]),
        Some(key)
    );
    assert_eq!(m.field(&project.params[0].ty, &["id"]), None);
    let other = m.signature("other").unwrap();
    assert_ne!(other.result.ty, key.ty);
    assert_eq!(m.carrier(&other.result.ty), m.carrier(&key.ty));
    assert_eq!(m.carrier(&key.ty), Some(Carrier::INT));
    assert!(m.arithmetic(key).is_none());
    assert!(m.carrier(&Meaning::Unknown).is_none());
    assert!(m.carrier(&Meaning::Scalar("missing".into())).is_none());
    assert!(m.topic_key(TopicId(100)).is_none());
}

#[test]
fn identity_refinements_and_checked_carriers_are_separate() {
    let model = model(
        r#"
        type Port = distinct U16;
        type Endpoint = Port { range: 0..255; }
        type Index = U8 { range: 0..32; }
        fn restrict(n: U8) -> Index { return Index(n) or clamp; }
        fn select_key(n: Endpoint) -> Endpoint { return n; }
        fn main() {}
    "#,
    );
    let m = &model.analyses.proof_bodies.meanings;
    let slot = &m.signature("select_key").unwrap().result;
    assert!(m.arithmetic(slot).is_none());
    let ty = m.scalar(&slot.ty).unwrap();
    assert_eq!(ty.identity.as_deref(), Some("Port"));
    assert_eq!(ty.range, Some((0, 255)));
    assert_eq!(ty.carrier.bits, 16);
    let index = m
        .arithmetic(&m.signature("restrict").unwrap().result)
        .unwrap();
    assert_eq!(
        index.carrier,
        Carrier {
            bits: 8,
            signed: false,
            overflow: Overflow::Violate
        }
    );
    assert!(m
        .conversions
        .values()
        .flatten()
        .any(|c| c.policy == Some(Policy::Clamp) && c.range == Some((0, 32))));
}

#[test]
fn origins_ratios_and_scale_shifts_are_exact() {
    let model = model(
        r#"
        unit mK;
        unit K = 1000 mK;
        unit bp = 1/10000;
        type Rate = quantity Int in bp;
        type Delta = quantity Int in mK;
        type Kelvin = point Delta;
        type Celsius = point Delta { origin: 273_150 mK; }
        fn translate(c: Celsius) -> Kelvin { return Kelvin(c); }
        fn main() {}
    "#,
    );
    let m = &model.analyses.proof_bodies.meanings;
    assert_eq!(m.scalars["Rate"].scale, fraction("1", "10000"));
    assert_eq!(m.scalars["Celsius"].origin, fraction("273150", "1"));
    assert_eq!(m.scalars["Kelvin"].origin, fraction("0", "1"));
    assert!(m.conversions.values().flatten().any(|c| c.offset == 273150));
}

#[test]
fn unsupported_inputs_and_defaults_never_acquire_an_integer_domain() {
    let model = model(
        r#"
        interface Source { fn value() -> Int; }
        type BatchId = distinct Int;
        type Row { key: BatchId = BatchId(7); }
        type Pair { first: Row = Row {}; second: Row = Row {}; }
        fn ask(s: Source) -> Int { return s.value(); }
        fn main() { let p = Pair {}; println(Int(p.first.key)); }
    "#,
    );
    let m = &model.analyses.proof_bodies.meanings;
    let ask = m.signature("ask").unwrap();
    assert_eq!(ask.params[0].ty, Meaning::Unknown);
    assert!(m.carrier(&ask.params[0].ty).is_none());
    assert_eq!(m.carrier(&ask.result.ty), Some(Carrier::INT));
    let (&id, _) = m.functions.iter().find(|(_, s)| s.name == "main").unwrap();
    let defaults = m.conversions[&id]
        .iter()
        .filter(|c| !c.path.is_empty())
        .collect::<Vec<_>>();
    assert_eq!(defaults.len(), 2);
    assert_ne!(defaults[0].path, defaults[1].path);
    assert_eq!(defaults[0].site, defaults[1].site);
    assert_eq!(defaults[0].to, Meaning::Scalar("BatchId".into()));
    assert_eq!(m.expression(id, defaults[0].start, defaults[0].end), None);
}

#[test]
fn the_selected_method_supplies_the_receiver_fields_and_failure_channel() {
    let model = model(
        r#"
        type Sensor = distinct Int;
        type RangeCode = Int { range: 1..12; }
        locus Device {
            params { serial: Sensor = 1; }
            fn classify(n: Int) -> RangeCode fallible(RangeError) {
                let code = RangeCode(n) or raise;
                return code;
            }
        }
        locus Backup {
            fn classify(n: Sensor) -> Sensor { return n; }
        }
        fn main() {}
    "#,
    );
    let m = &model.analyses.proof_bodies.meanings;
    let a = m.signature("Device::classify").unwrap();
    let b = m.signature("Backup::classify").unwrap();
    assert_ne!(a.params[0].ty, b.params[0].ty);
    assert!(m.signature("classify").is_none());
    assert!(a.error.is_some());
    assert!(b.error.is_none());
    let serial = m
        .field(&Meaning::Locus("Device".into()), &["serial"])
        .unwrap();
    assert_eq!(serial.ty, b.result.ty);
    assert_ne!(serial.provenance, b.result.provenance);
}

#[test]
fn recursive_variant_payloads_are_scoped_and_keep_their_domains() {
    let src = include_str!("../../../tests/lean/verification/variant_domains.hl");
    let checked = model(src);
    let m = &checked.analyses.proof_bodies.meanings;
    let bus = &m.signature("deliver").unwrap().params[0].ty;
    let event = &m.field(bus, &["head"]).unwrap().ty;
    let payment = m.variant(event, "Accepted").unwrap();
    assert_eq!(&payment.fields[2], bus);
    let serial = &payment.fields[0];
    let amount = &payment.fields[1];
    assert_eq!(
        m.scalar(serial).unwrap().identity.as_deref(),
        Some("OrderId")
    );
    assert_eq!(m.scalar(amount).unwrap().unit.as_deref(), Some("cent"));
    assert_eq!(m.carrier(serial), m.carrier(amount));
    assert_ne!(serial, amount);
    assert!(m.variant(event, "Empty").unwrap().fields.is_empty());
    assert!(m.variant(bus, "Accepted").is_none());
    assert!(m.variant(event, "Other").is_none());
    let reply = &m.signature("deliver").unwrap().result.ty;
    let result = m.variant(reply, "Accepted").unwrap();
    assert_ne!(payment.provenance, result.provenance);
    assert_eq!(result.fields.len(), 1);
    assert_ne!(result.fields[0], *serial);
    assert_eq!(m.carrier(&result.fields[0]), m.carrier(serial));
    let changed = model(
        &src.replace("Accepted(OrderId,", "Accepted(RouteId,")
            .replace("OrderId(7)", "RouteId(7)"),
    );
    let other = &changed.analyses.proof_bodies.meanings;
    let alternate = other.variant(event, "Accepted").unwrap();
    assert_ne!(alternate.fields[0], *serial);
    assert_eq!(alternate.fields[1], *amount);
}

#[test]
fn exported_words_without_claims_keep_the_checked_operation_site() {
    let src = "@export fn plus(a: Int, b: Int) -> Int { return a + b; } fn main() {}";
    let exported = model(src);
    let m = &exported.analyses.proof_bodies.meanings;
    let (&id, plus) = m.functions.iter().find(|(_, s)| s.name == "plus").unwrap();
    let word = Meaning::Integer(Carrier::INT);
    assert_eq!(plus.result.ty, word);
    assert!(plus.params.iter().all(|p| p.ty == word));
    let start = src.find("a + b").unwrap() as u32;
    assert_eq!(m.expression(id, start, start + 5), Some(&word));
    let ordinary = model(src.trim_start_matches("@export "));
    let inactive = &ordinary.analyses.proof_bodies.meanings;
    assert!(inactive.functions.is_empty());
    assert!(inactive.expressions.is_empty());
}

#[test]
fn operands_follow_declarations_and_parameter_positions() {
    let src = include_str!("../../../tests/lean/verification/identity_send.hl");
    for (source, first, second) in [
        (src.to_owned(), 0, 1),
        (
            src.replace("serial: key", "serial: other")
                .replace("alternate: other", "alternate: key"),
            1,
            0,
        ),
    ] {
        let app = model(&source);
        let [p] = app.relations.publishes.as_slice() else {
            panic!("site")
        };
        let facts = &app.analyses.proof_bodies;
        let m = &facts.meanings;
        assert_eq!(m.functions[&p.function].name, "Sender::send");
        assert_eq!(facts.sends.len(), 1, "{:?}", m.functions[&p.function]);
        assert_eq!(
            facts.sends[&(p.function, p.provenance)],
            [
                ("alternate".into(), SendWord::Param(second)),
                ("lane".into(), SendWord::Param(2)),
                ("serial".into(), SendWord::Param(first)),
                ("region".into(), SendWord::Literal(7))
            ]
        );
    }
    for bad in [
        src.replace("Records <-", "if key == other { return; } Records <-"),
        src.replace("region: 7", "region: 7 + 1"),
        src.replace("region: Int;", "region: Int = 7;")
            .replace("region: 7, ", ""),
    ] {
        assert_ne!(bad, src);
        let app = model(&bad);
        assert_eq!(app.relations.publishes.len(), 1);
        assert!(app.analyses.proof_bodies.sends.is_empty());
    }
}

#[test]
fn a_guarded_reply_and_a_hook_are_not_straight_line_methods() {
    let app = model(include_str!(
        "../../../tests/lean/verification/identity_wasm.hl"
    ));
    let facts = &app.analyses.proof_bodies;
    assert_eq!(facts.sends.len(), 1);
    let (&(id, site), payload) = facts.sends.iter().next().unwrap();
    assert_eq!(facts.meanings.functions[&id].name, "Gateway::send");
    assert_eq!(payload, &[("id".into(), SendWord::Param(0))]);
    assert!(app
        .relations
        .publishes
        .iter()
        .any(|p| p.function == id && p.provenance == site));
    assert_eq!(facts.keyed_ledgers.len(), 1);
    let other = model(include_str!(
        "../../../tests/lean/verification/identity_session.hl"
    ));
    assert!(other.analyses.proof_bodies.sends.is_empty());
    assert_eq!(other.analyses.proof_bodies.keyed_ledgers.len(), 1);
}
