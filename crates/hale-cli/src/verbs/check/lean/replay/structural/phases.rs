//! Recheck every member of a simultaneous induction against the
//! original definitions. Only an actual child supplies the conjunction.
use super::*;

// Retain just the last group of universally quantified bit equations
// within this package. Reuse requires identical typed terms, arities,
// directions and disequality witnesses. No case hypotheses or program
// definitions enter these lemmas. Each state induction is still local.
#[derive(Default)]
pub(in crate::verbs::check::lean) struct PhaseRoutes {
    last: RefCell<Option<Routes>>,
    // Closed tables are independent of the current phase and its binders.
    pub(super) tables: guarded::Tables,
}

struct Routes {
    laws: Vec<BitLaw>,
    rules: Vec<(usize, String)>,
}

impl PhaseRoutes {
    pub(in crate::verbs::check::lean::replay) fn next_module(&mut self) {
        *self.last.get_mut() = None;
    }

    pub(in crate::verbs::check::lean::replay) fn table_modifiers(
        &self,
    ) -> Vec<std::ops::Range<usize>> {
        self.tables.modifiers.borrow().clone()
    }

    fn steps(
        &self,
        out: &mut String,
        scope: &str,
        name: &str,
        laws: Vec<BitLaw>,
        guards: &str,
    ) -> String {
        if laws.is_empty() {
            return String::new();
        }
        let mut last = self.last.borrow_mut();
        if let Some(previous) = last.as_ref() {
            if previous.laws == laws {
                return route_steps(previous.rules.clone(), guards);
            }
        }
        let rules = scoped_routes(
            out,
            name,
            &laws,
            "first | exact result | simpa [HaleIR.eval] using result",
            &format!("{scope}."),
        );
        *last = Some(Routes {
            laws,
            rules: rules.clone(),
        });
        route_steps(rules, guards)
    }
}

pub(super) fn emit(
    out: &mut String,
    replay: &Replay,
    scope: &str,
    i: usize,
    family: usize,
    lemmas: &[Lemma],
    defs: &str,
) -> String {
    let name = format!("states_{i}");
    let mut laws = vec![];
    let mut statements = vec![];
    for l in lemmas {
        let mut vars = String::new();
        for (j, (ty, _)) in l.params.iter().enumerate() {
            write!(vars, " (x{} : {})", j + 1, sort(*ty)).unwrap();
        }
        if !vars.is_empty() {
            vars = format!("∀{vars}, ");
        }
        statements.push(format!("({vars}{} = {})", term(&l.left), term(&l.right)));
        for b in &l.bits {
            if !laws.contains(b) {
                laws.push(b.clone());
            }
        }
    }
    let bits = replay
        .phase_routes
        .steps(out, scope, &name, laws, replay.guards);
    let goals = vec!["?_"; lemmas.len()].join(", ");
    let ty = statements.join(" ∧\n    ");
    writeln!(
        out,
        "theorem {name} (x0 : D{family}) :\n    {ty} := by\n  induction x0 with"
    )
    .unwrap();
    for (k, (_, fields)) in replay.program.families[family].variants.iter().enumerate() {
        let mut pattern = String::new();
        let mut ih = String::new();
        for j in 0..fields.len() {
            write!(pattern, " y{j}").unwrap();
        }
        for (j, t) in fields.iter().enumerate() {
            if *t != Sort::Data(family) {
                continue;
            }
            write!(pattern, " ih{j}").unwrap();
            let names = (0..lemmas.len())
                .map(|m| format!("h{j}_{m}"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(ih, "    obtain ⟨{names}⟩ := ih{j}").unwrap();
        }
        let bits = bits.replace("\n  ", "\n    ");
        writeln!(out, "  | c{k}{pattern} =>").unwrap();
        out.push_str(&ih);
        writeln!(out, "    refine ⟨{goals}⟩
    all_goals intros
    all_goals simp (config := {{ decide := true, failIfUnchanged := false }}) only [{defs}, *]{bits}").unwrap();
    }
    let args = lemmas[0]
        .params
        .iter()
        .map(|(_, x)| format!(" {}", term(x)))
        .collect::<String>();
    format!("simpa (config := {{ decide := true }}) only [{defs}] using ({name} x0).1{args}")
}
