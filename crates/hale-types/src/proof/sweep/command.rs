//! Keep the ordered lexical terms as well as the substitution that
//! produced the reduction. The replay checks equality by interpretation.
use super::Evaluator;
use hale_model::proof::{Print, SampledBinding, SampledCommand, SampledLine, Term};
use hale_syntax::ast::Expr;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Reader<'a> {
    pub header: Vec<SampledLine>,
    pub axes: Vec<&'a str>,
    pub accumulator: &'a str,
    pub initial: i64,
    pub counter: &'a str,
    pub locals: Vec<(&'a str, &'a Expr, Option<u64>)>,
}

type Scope = BTreeMap<String, Term>;

struct Slots<'a> {
    names: Scope,
    values: Vec<Option<&'a Term>>,
    remaining: usize,
}

impl<'a> Slots<'a> {
    fn add(&mut self, name: &str, closed: Option<&'a Term>) {
        self.names.insert(name.into(), Term::Arg(self.values.len()));
        self.values.push(closed);
    }

    // If inlining a helper changes more than substitution, leave this
    // proof open. A failed candidate must not break independent replay.
    fn word(
        &mut self,
        eval: &mut Evaluator<'_>,
        x: &Expr,
        expected: &Term,
    ) -> Result<Term, &'static str> {
        let raw = eval.expression(x, &self.names)?;
        let limit = "sampled_command_nodes";
        self.remaining = self.remaining.checked_sub(raw.nodes()).ok_or(limit)?;
        let closed = raw.bind(&mut |i| {
            let v = self
                .values
                .get(*i)
                .copied()
                .flatten()
                .ok_or("sampled_command_local")?;
            self.remaining = self.remaining.checked_sub(v.nodes()).ok_or(limit)?;
            Ok(v.clone())
        })?;
        if closed != *expected {
            return Err("sampled_command_substitution");
        }
        Ok(raw)
    }
}

impl Reader<'_> {
    pub(super) fn read(
        self,
        eval: &mut Evaluator<'_>,
        closed: &Scope,
        args: &[Expr],
        expected: &[Term],
        slot: usize,
    ) -> Result<SampledCommand, &'static str> {
        // Bound nesting of the emitted typed block and finite signature.
        if self.axes.len() + self.locals.len() + args.len() > 128 {
            return Err("sampled_command_depth");
        }
        let mut slots = Slots {
            names: Scope::new(),
            values: vec![],
            remaining: 32768,
        };
        for name in self.axes {
            slots.add(name, closed.get(name));
        }
        let accumulator = slots.values.len();
        slots.add(self.accumulator, None);
        slots.add(self.counter, None);
        let mut locals = Vec::new();
        for (name, x, limit) in self.locals {
            let value = closed.get(name).ok_or("sampled_command_local")?;
            locals.push(match limit {
                Some(bound) => SampledBinding::Draw(bound),
                None => SampledBinding::Word(slots.word(eval, x, value)?),
            });
            slots.add(name, Some(value));
        }
        let mut arguments = Vec::new();
        for (i, x) in args.iter().enumerate() {
            arguments.push(if i == slot {
                // The projection requires a direct use of the mutable
                // variable here. Keep its original lexical slot.
                let raw = eval.expression(x, &slots.names)?;
                if raw != Term::Arg(accumulator) {
                    return Err("sampled_command_accumulator");
                }
                raw
            } else {
                slots.word(eval, x, &expected[i])?
            });
        }
        Ok(SampledCommand {
            header: self.header,
            initial: self.initial,
            locals,
            arguments,
            output: Print::Signed(accumulator),
        })
    }
}
