//! Discover the finite set of reachable control words. The other
//! registers, the head word and the remaining tape stay symbolic.
use super::*;

#[derive(Default)]
pub(super) struct Calls {
    pub phases: BTreeSet<i64>,
    pub words: BTreeSet<usize>,
    pub appender: Option<usize>,
}

pub(super) enum Edge {
    Choose(String, Box<Edge>, Box<Edge>),
    Return(String, String),
}

impl Edge {
    pub fn action(&self) -> String {
        match self {
            Self::Choose(c, y, n) => format!("(if {c} then {} else {})", y.action(), n.action()),
            Self::Return(a, _) => a.clone(),
        }
    }
    pub fn prove(&self, out: &mut String, pad: &str, exec: &str) {
        match self {
            Self::Choose(c, y, n) => {
                writeln!(out, "{pad}by_cases sel : {c}").unwrap();
                for (next, rw) in [(y, "ite_eq_left"), (n, "ite_eq_right")] {
                    writeln!(out, "{pad}· rw [{rw} sel] at projected route").unwrap();
                    next.prove(out, &format!("{pad}  "), exec);
                }
            }
            Self::Return(_, proof) => writeln!(
                out,
                "{pad}subst answer\n{pad}exact {exec} {proof} (.mixed (copyReader _))"
            )
            .unwrap(),
        }
    }
}

impl Calls {
    fn scalar(&mut self, p: &Program, v: &Value, env: &[Value]) -> Option<Value> {
        Some(match v {
            Apply(f, args) if p.functions[*f].result == Sort::Word => {
                self.words.insert(*f);
                Apply(
                    *f,
                    args.iter()
                        .map(|v| self.scalar(p, v, env))
                        .collect::<Option<_>>()?,
                )
            }
            Binary(op, x, y) => Binary(
                *op,
                Box::new(self.scalar(p, x, env)?),
                Box::new(self.scalar(p, y, env)?),
            ),
            _ => word(v, env)?,
        })
    }

    pub fn project(&mut self, p: &Program, m: &Loop<'_>, v: &Value, env: &[Value]) -> Option<Edge> {
        let h = m.reader;
        let r = m.worker;
        let tail = Slot(env.len() + 1);
        let (next,row,append)=match v {
            Branch(op,ab,y,n)=>{
                let a=self.scalar(p,&ab[0],env)?;
                let b=self.scalar(p,&ab[1],env)?;
                if let (Lit(x),Lit(z))=(&a,&b) {
                    let yes=match op{
                        Compare::Eq=>x==z, Compare::Ne=>x!=z, Compare::Lt=>x<z, Compare::Le=>x<=z, Compare::Gt=>x>z, Compare::Ge=>x>=z
                    };
                    return self.project(p,m,if yes{y}else{n},env);
                }
                return Some(Edge::Choose(replay::structural_comparison(*op,&term(&a),&term(&b)),
                    Box::new(self.project(p,m,y,env)?),Box::new(self.project(p,m,n,env)?)));
            }
            Construct(k,tag,args) if *k==m.output => match args.as_slice(){
                []=>return Some(Edge::Return(format!("(some ([],.make {tag} [] none))"),"(.done rfl)".into())),
                [t] if *t==tail=>return Some(Edge::Return(format!("(some ([],.make {tag} [none] (some 1)))"),
                    format!("(.done (by change some (Heap.Image.node {tag} [.ref (Input.image t)]) = some (.node {tag} [.ref (nestedImage t)]); rw [sameTape]))"))),
                [x,call] => (call,Some((*tag,self.scalar(p,x,env)?)),None),
                _=>return None,
            },
            Apply(f,args) if *f==h.suffix=>{
                let [t,n]=args.as_slice() else {return None};
                if *t!=tail{return None}
                let n=term(&self.scalar(p,n,env)?);
                return Some(Edge::Return(format!("(some ([⟨{},[1],[{n}]⟩],.pass 3))",r+1),
                    format!("(.call (args := [Input.image t]) rfl (suffixRun t {n}).1 (.done rfl))")));
            }
            Apply(f,_) if *f==h.reader=>(v,None,None),
            Apply(f,args)=>{
                let [a,b,call]=args.as_slice() else{return None};
                if self.appender.replace(*f).is_some_and(|g|g!=*f){return None}
                (call,None,Some((self.scalar(p,a,env)?,self.scalar(p,b,env)?)))
            }
            _=>return None
        };
        let Apply(f, args) = next else { return None };
        let (t, args) = args.split_first()?;
        if *t != tail || *f != h.reader || args.len() != m.state.len() {
            return None;
        }
        let xs = args
            .iter()
            .map(|v| self.scalar(p, v, env))
            .collect::<Option<Vec<_>>>()?;
        let flag = h.flag?;
        if xs[flag] != env[flag] || h.erased.is_some_and(|i| xs[i] != env[i]) {
            return None;
        }
        self.phases.insert(literal_word(xs.first()?)?);
        let mut calls = format!("⟨{r},[1],{}⟩", lean_list(&m.regs(&xs)));
        let mut end = "(.done rfl)".to_string();
        let result = if let Some((n, d)) = append {
            let (n, d) = (term(&n), term(&d));
            write!(calls, ",⟨group.targets.length + appender,[3],[{n},{d}]⟩").ok()?;
            let ys = xs.iter().map(term).collect::<Vec<_>>().join(" ");
            end = format!("(.call rfl (appendRun {n} {d} (f{f} t {ys})) (.done rfl))");
            ".pass 4".into()
        } else if let Some((tag, x)) = row {
            format!(".make {tag} [some {},none] (some 3)", term(&x))
        } else {
            ".pass 3".into()
        };
        let ih = xs
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != h.erased && *i != flag)
            .map(|(_, x)| term(x))
            .collect::<Vec<_>>()
            .join(" ");
        Some(Edge::Return(
            format!("(some ([{calls}],{result}))"),
            format!("(.call (args := [Input.image t]) rfl (ih {ih} (by decide)) {end})"),
        ))
    }
}
