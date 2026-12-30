//! A strict caller computes the same unit twice. The second result feeds
//! the suffix selector. The first is joined to the recursive result.
//! Recognize that data flow in the projection and check every operand
//! again against the linked paths, including both distinct result slots.
use super::*;

struct Chain {
    unit: usize,
    suffix: usize,
    join: usize,
    selected: i64,
    mode: i64,
}

impl Chain {
    fn discover(p: &Proofs<'_>, unit: usize) -> Option<Self> {
        let mut args = vec![
            cell(p.input, p.push, 0, Slot(2)),
            cell(p.input, p.push, 1, Slot(3)),
        ];
        let outer = p.ids[0];
        let v = reduce(p.p, arm(p.p, outer, &mut args)?, &args, &p.ids, &mut 128)?;
        let Branch(Compare::Eq, test, one, other) = v else {
            return None;
        };
        let [Slot(1), Lit(selected)] = *test else {
            return None;
        };
        if *one != Apply(*p.ids.get(unit)?, vec![args[1].clone()]) {
            return None;
        }
        let Apply(join, parts) = *other else {
            return None;
        };
        let [first, Apply(call, inputs), Lit(mode)] = parts.as_slice() else {
            return None;
        };
        let [Slot(2), Apply(suffix, second)] = inputs.as_slice() else {
            return None;
        };
        if *call != outer
            || first != one.as_ref()
            || second.as_slice() != std::slice::from_ref(first)
        {
            return None;
        }
        Some(Self {
            unit,
            suffix: p.ids.iter().position(|i| i == suffix)?,
            join: p.ids.iter().position(|i| *i == join)?,
            selected,
            mode: *mode,
        })
    }

    // Cover the entire returned family. Terminals discard the next plan,
    // the boundary carries precisely its own child, and recursive rows
    // retain their scalar and continue on the actual child.
    fn traversals(&self, p: &mut Proofs<'_>, j: usize, root: &str) -> Option<String> {
        let (k, s, g) = (p.input, self.suffix, self.join);
        let (suffix, join) = (p.ids[s], p.ids[g]);
        let mode = term(&Lit(self.mode));
        let mut left = String::new();
        let mut right = String::new();
        let mut boundary = false;
        for (tag, (_, fields)) in p.p.families[j].variants.iter().enumerate() {
            let (args, bind, focus, head, child, select, combine, unread, append) =
                match fields.as_slice() {
                    [] => (
                        vec![],
                        "",
                        format!("(.stop {tag})"),
                        "0",
                        "(.word 0)",
                        Construct(k, p.end, vec![]),
                        Construct(j, tag, vec![]),
                        format!(".make {} [] none", p.end),
                        format!(".make {tag} [] none"),
                    ),
                    [Sort::Data(t)] if *t == k => {
                        boundary = true;
                        (
                            vec![Slot(3)],
                            " t",
                            format!("(.link {tag} (nestedImage t))"),
                            "0",
                            "(nestedImage t)",
                            Slot(3),
                            Slot(1),
                            ".pass 1".into(),
                            ".pass 1".into(),
                        )
                    }
                    [Sort::Word, Sort::Data(t)] if *t == j => (
                        vec![Slot(3), Slot(4)],
                        " x0 t ih",
                        format!("(.more {tag} x0 (Output.image t))"),
                        "x0",
                        "(Output.image t)",
                        Apply(suffix, vec![Slot(4)]),
                        Construct(
                            j,
                            tag,
                            vec![Slot(3), Apply(join, vec![Slot(4), Slot(1), Lit(self.mode)])],
                        ),
                        ".pass 3".into(),
                        format!(".make {tag} [some x0,none] (some 3)"),
                    ),
                    _ => return None,
                };
            let row = Construct(j, tag, args.clone());
            let mut xs = vec![row.clone()];
            let mut ys = vec![row, Slot(1), Lit(self.mode)];
            // reduce indexes arm arguments after the original parameters.
            // The field slots above are symbolic values, not arm positions.
            if reduce(p.p, arm(p.p, suffix, &mut xs)?, &xs, &p.ids, &mut 128)? != select
                || reduce(p.p, arm(p.p, join, &mut ys)?, &ys, &p.ids, &mut 128)? != combine
            {
                return None;
            }
            let rec = args.len() == 2;
            let plan = |id| {
                if args.len() == 1 {
                    format!("ParserResult.readLink artifactBytes group {id} {tag}")
                } else {
                    format!("ParserResult.read artifactBytes group {id} (some ({tag},{rec})) none")
                }
            };
            let mut regs = vec![head.to_owned(), "0".into()];
            let requests = if rec {
                format!("[⟨{s},[1],[]⟩]")
            } else {
                "[]".into()
            };
            let path = p.path(&plan(s), &regs, &format!("some ({requests}, {unread})"));
            let children = match fields.len() {
                0 => "(.done rfl)",
                1 => {
                    "(.done (by change some (nestedImage t) = some (Input.image t); rw [sameTape]))"
                }
                _ => "(.call (args := [Output.image t]) rfl ih (.done rfl))",
            };
            let edge = if fields.is_empty() { "inl" } else { "inr" };
            writeln!(
                left,
                "  | c{tag}{bind} =>
    exact ParserResult.execute (t := t{s}) {focus} (.opaqueRef {child}) rfl
      ⟨rfl, Or.{edge} rfl⟩ rfl ({path}) {children} ({root}_suffix_copy _)"
            )
            .unwrap();
            regs.push(mode.clone());
            let requests = if rec {
                format!("[⟨{g},[2, 1],[{mode}]⟩]")
            } else {
                "[]".into()
            };
            let path = p.path(&plan(g), &regs, &format!("some ({requests}, {append})"));
            let children = if rec {
                "(.call (args := [Output.image t,Output.image next]) rfl ih (.done rfl))"
            } else {
                "(.done rfl)"
            };
            writeln!(
                right,
                "  | c{tag}{bind} =>
    exact ParserResult.executeOutput (t := t{g}) {focus} (.opaqueRef (Output.image next)) [] rfl
      rfl trivial rfl ({path}) {children} (copyReader _)"
            )
            .unwrap();
        }
        if !boundary {
            return None;
        }
        let mut text=format!("\nnamespace Unread\nabbrev entry := t{s}.entry\nnamespace Output\nabbrev image := Input.image\nend Output\n");
        copy(&format!("{root}_suffix"), &mut text, p.p, k);
        writeln!(
            text,
            "end Unread

theorem suffixExec (plan : D{j}) :
    ParserResult.Executes artifactBytes group {s} [Output.image plan] []
      (Input.image (f{suffix} plan)) := by
  induction plan with
{left}
theorem joinExec (plan next : D{j}) :
    ParserResult.Executes artifactBytes group {g} [Output.image plan,Output.image next] [{mode}]
      (Output.image (f{join} plan next {mode})) := by
  induction plan with
{right}"
        )
        .unwrap();
        Some(text)
    }
}

struct Header {
    params: String,
    args: String,
    tape: String,
    tail: String,
}

fn header(p: &Proofs<'_>, width: u64, closed: bool, guards: &[Json]) -> Option<Header> {
    let (k, m) = (p.input, p.push);
    // Share the original two-register path lemma with the unit proof.
    let words = (1..=width).map(|n| format!("x{n}")).collect::<Vec<_>>();

    let mut params = format!("({} : BitVec 64)", words.join(" "));
    let mut args = words.join(" ");
    let rest = if closed {
        format!("(D{k}.c{})", p.end)
    } else {
        write!(params, " (t : D{k})").unwrap();
        args.push_str(" t");
        "t".to_owned()
    };
    let tail = words
        .get(1..)?
        .iter()
        .rev()
        .fold(rest, |t, w| format!("(D{k}.c{m} {w} {t})"));
    let tape = format!("(D{k}.c{m} x1 {tail})");
    for (i, h) in guards.iter().enumerate() {
        let word = words.get(h["word"].as_u64()? as usize)?;
        let op = if h["equal"].as_bool()? { "=" } else { "≠" };
        write!(
            params,
            " (h{i} : {word} {op} {})",
            term(&Lit(h["value"].as_i64()?))
        )
        .unwrap();
        write!(args, " h{i}").unwrap();
    }
    Some(Header {
        params,
        args,
        tape,
        tail,
    })
}

pub(super) fn prove(
    p: &mut Proofs<'_>,
    root: &str,
    reader: &Json,
    prefixes: &[Json],
    j: usize,
) -> Option<(String, Json)> {
    let unit = &reader["unit"];
    let chain = Chain::discover(p, unit["target"].as_u64()? as usize)?;
    let (u, s, g) = (chain.unit, chain.suffix, chain.join);
    let (outer, one, suffix, join) = (p.ids[0], p.ids[u], p.ids[s], p.ids[g]);
    let (k, m, e) = (p.input, p.push, p.end);
    let selected = term(&Lit(chain.selected));
    let mode = term(&Lit(chain.mode));
    let prefix = prefixes.iter().find(|p| p.get("fold").is_some())?;
    let fold = &prefix["fold"];
    let count = term(&Lit(unit["initial"].as_i64()?));
    let seed = term(&Lit(fold["seed"].as_i64()?));
    let (last, guards) = prefix["guards"].as_array()?.split_last()?;
    if last["word"] != 0 || last["equal"] != true || last["value"] != chain.selected {
        return None;
    }
    let Header {
        params,
        args,
        tape,
        tail,
    } = header(p, fold["start"].as_u64()?, false, guards)?;
    let mut stops = String::new();
    let mut cases = String::new();
    // A short or rejected next header still executes. Reuse only the
    // already checked terminal prefixes, including all their guards.
    for (i, path) in prefixes
        .iter()
        .enumerate()
        .filter(|(_, x)| x.get("fold").is_none())
    {
        let h = header(
            p,
            path["cells"].as_u64()?,
            path["closed"].as_bool()?,
            path["guards"].as_array()?,
        )?;
        let worker = path["parser_execution"].as_str()?;
        writeln!(stops, "  | stop{i} {} : Blocks {}", h.params, h.tape).unwrap();
        writeln!(
            cases,
            "    | stop{i} {} => exact {worker} _ {}",
            h.args, h.args
        )
        .unwrap();
    }
    let mut text = chain.traversals(p, j, root)?;
    let expected=format!("(if (x1 = {selected}) then some ([⟨{u},[1],[]⟩], .pass 3) else some ([⟨{u},[1],[]⟩, ⟨{u},[1],[]⟩, ⟨{s},[4],[]⟩, ⟨0,[2, 5],[]⟩, ⟨{g},[3, 6],[{mode}]⟩], .pass 7))");
    let path = p.path(
        &format!("ParserResult.read artifactBytes group 0 (some ({m},true)) (some ({m},true))"),
        &["x0".into(), "x1".into()],
        &expected,
    );
    let name = format!("{root}_blocks");
    let plan = format!("(f{one} {tape})");
    let next = format!("(f{outer} fuel (f{suffix} {plan}))");
    let joined = format!("(f{join} {plan} {next} {mode})");
    let ns = if reader.get("tokens").is_some() {
        "Tokens."
    } else {
        ""
    };
    let reader = reader.get("tokens").unwrap_or(reader);
    let unit = reader["unit"]["parser_execution"].as_str()?;
    let final_worker = reader["unit"]["final"]["parser_execution"].as_str()?;
    let pred = format!("{ns}Accepts t {count} {seed} x1");
    write!(
        cases,
        "    | last {args} selected ok => exact {final_worker} _ {args} selected ok"
    )
    .unwrap();
    writeln!(
        text,
        "
inductive Blocks : D{k} → Prop where
  | base (xs : D{k}) (h : ∀ fuel, Domain fuel xs) : Blocks xs
{stops}  | last {params} (selected : x1 = {selected})
      (ok : {pred}) : Blocks {tape}
  | step {params} (more : x1 ≠ {selected})
      (ok : {pred}) (rest : Blocks (f{suffix} {plan})) : Blocks {tape}

theorem _root_.{name} (fuel xs : D{k}) (ok : Blocks xs) :
    ParserResult.Runs artifactBytes group (Input.image fuel) (Input.image xs)
      (Output.image (f{outer} fuel xs)) := by
  induction fuel generalizing xs with
  | c{e} => exact {root} _ _ (by cases xs <;> simp [Domain] <;> split <;> trivial)
  | c{m} x0 fuel ih =>
    cases ok with
    | base xs h => exact {root} _ _ (h _)
{cases}
    | step {args} more ok rest =>
      have path := {path}
      rw [ite_eq_right more] at path
      have unit := {unit} {args} ok
      have remaining := suffixExec {plan}
      have next := ih _ rest
      have joined := joinExec {plan} {next}
      change ParserResult.Runs artifactBytes group _ (Input.image {tape})
        (Output.image (if x1 = {selected} then {plan} else {joined}))
      rw [ite_eq_right more]
      exact ParserResult.executeOutput (t := t0)
        (.more {m} x0 (Input.image fuel)) (.more {m} x1 (Input.image {tail})) []
        rfl rfl trivial rfl path
        (.call (args := [Input.image {tape}]) rfl unit
        (.call (args := [Input.image {tape}]) rfl unit
        (.call (args := [Output.image {plan}]) rfl remaining
        (.call (args := [Input.image fuel,Input.image (f{suffix} {plan})]) rfl next
        (.call (args := [Output.image {plan},Output.image {next}]) rfl joined
          (.done rfl)))))) (copyReader _)"
    )
    .unwrap();
    Some((
        text,
        json!({"parser_execution":name,"scope":"worker","unit":one,"suffix":suffix,"join":join,"mode":chain.mode}),
    ))
}
