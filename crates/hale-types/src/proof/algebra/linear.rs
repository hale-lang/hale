//! Proof-producing integer linear inequality solver (Fourier-Motzkin with
//! Chvátal-Gomory GCD rounding) emitting minimal backward-pruned `LinRefuteCert` DAGs.
use crate::proof::diagnostic::limit;
use hale_model::proof::algebra::{LinIneq, LinRefuteCert, LinStep};
use hale_syntax::error::ProofBudget;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[derive(Clone, Debug)]
struct TrackedRow {
    coeffs: BTreeMap<usize, i128>,
    constant: i128,
    step_id: usize,
}

impl TrackedRow {
    fn at(&self, var: usize) -> i128 {
        self.coeffs.get(&var).copied().unwrap_or(0)
    }
}

fn normalize_row(mut row: TrackedRow, steps: &mut Vec<LinStep>) -> Option<TrackedRow> {
    row.coeffs.retain(|_, &mut c| c != 0);
    let g = row
        .coeffs
        .values()
        .fold(0u128, |acc, c| gcd_u128(acc, c.unsigned_abs()));
    if g > 1 {
        let d = i128::try_from(g).ok()?;
        for c in row.coeffs.values_mut() {
            *c /= d;
        }
        row.constant = row.constant.div_euclid(d);
        let id = steps.len();
        steps.push(LinStep::Divide {
            step: row.step_id,
            divisor: g,
        });
        row.step_id = id;
    }
    Some(row)
}

/// Prune `raw_steps` backward from `root_step` and compact `Hyp(1 + orig_fact_idx)`
/// to `used_facts` in increasing order so certificates stay minimal and self-contained.
fn compact_certificate(
    raw_steps: &[LinStep],
    root_step: usize,
    contradiction_const: i128,
    include_negated_target: bool,
) -> LinRefuteCert {
    let mut reachable = vec![false; root_step + 1];
    reachable[root_step] = true;
    for idx in (0..=root_step).rev() {
        if !reachable[idx] {
            continue;
        }
        match &raw_steps[idx] {
            LinStep::Hyp(_) => {}
            LinStep::Combine { left, right, .. } => {
                reachable[*left] = true;
                reachable[*right] = true;
            }
            LinStep::Divide { step, .. } | LinStep::Weaken { step, .. } => {
                reachable[*step] = true;
            }
        }
    }

    let mut used_fact_set = BTreeSet::new();
    for (idx, step) in raw_steps.iter().enumerate().take(root_step + 1) {
        if !reachable[idx] {
            continue;
        }
        if let LinStep::Hyp(h) = step {
            if include_negated_target {
                if *h > 0 {
                    used_fact_set.insert(*h - 1);
                }
            } else {
                used_fact_set.insert(*h);
            }
        }
    }
    let used_facts: Vec<usize> = used_fact_set.into_iter().collect();
    let remap_hyp = |h: usize| -> usize {
        if include_negated_target {
            if h == 0 {
                0
            } else {
                1 + used_facts.binary_search(&(h - 1)).expect("collected used fact")
            }
        } else {
            used_facts.binary_search(&h).expect("collected used fact")
        }
    };

    let mut step_remap = vec![0usize; root_step + 1];
    let mut steps = Vec::new();
    for idx in 0..=root_step {
        if !reachable[idx] {
            continue;
        }
        let new_step = match &raw_steps[idx] {
            LinStep::Hyp(h) => LinStep::Hyp(remap_hyp(*h)),
            LinStep::Combine {
                left,
                scale_left,
                right,
                scale_right,
            } => LinStep::Combine {
                left: step_remap[*left],
                scale_left: *scale_left,
                right: step_remap[*right],
                scale_right: *scale_right,
            },
            LinStep::Divide { step, divisor } => LinStep::Divide {
                step: step_remap[*step],
                divisor: *divisor,
            },
            LinStep::Weaken { step, slack } => LinStep::Weaken {
                step: step_remap[*step],
                slack: *slack,
            },
        };
        step_remap[idx] = steps.len();
        steps.push(new_step);
    }

    LinRefuteCert {
        used_facts,
        steps,
        contradiction_step: step_remap[root_step],
        contradiction_const,
    }
}

fn solve_refutation(
    negated_target: Option<LinIneq>,
    base_facts: &[LinIneq],
    max_linear_steps: usize,
    limits: Option<&mut Vec<ProofBudget>>,
) -> Option<LinRefuteCert> {
    let has_target = negated_target.is_some();
    let mut raw_steps = Vec::new();
    let mut rows: Vec<TrackedRow> = Vec::new();
    let mut vars_set = BTreeSet::new();

    if let Some(neg) = negated_target {
        for &v in neg.coeffs.keys() {
            vars_set.insert(v);
        }
        let id = raw_steps.len();
        raw_steps.push(LinStep::Hyp(0));
        let norm = normalize_row(
            TrackedRow {
                coeffs: neg.coeffs,
                constant: neg.constant,
                step_id: id,
            },
            &mut raw_steps,
        )?;
        if norm.coeffs.is_empty() && norm.constant < 0 {
            return Some(compact_certificate(
                &raw_steps,
                norm.step_id,
                norm.constant,
                true,
            ));
        }
        if !norm.coeffs.is_empty() {
            rows.push(norm);
        }
    }

    for (idx, fact) in base_facts.iter().enumerate() {
        for &v in fact.coeffs.keys() {
            vars_set.insert(v);
        }
        let hyp_idx = if has_target { 1 + idx } else { idx };
        let id = raw_steps.len();
        raw_steps.push(LinStep::Hyp(hyp_idx));
        let norm = normalize_row(
            TrackedRow {
                coeffs: fact.coeffs.clone(),
                constant: fact.constant,
                step_id: id,
            },
            &mut raw_steps,
        )?;
        if norm.coeffs.is_empty() && norm.constant < 0 {
            return Some(compact_certificate(
                &raw_steps,
                norm.step_id,
                norm.constant,
                has_target,
            ));
        }
        if !norm.coeffs.is_empty() {
            rows.push(norm);
        }
    }

    let mut vars: Vec<usize> = vars_set.into_iter().collect();
    let mut ops = 0usize;

    while !rows.is_empty() && !vars.is_empty() {
        // Deduplicate rows keeping the tightest (minimum) constant for identical coefficient vectors!
        let mut best_by_coeffs: BTreeMap<BTreeMap<usize, i128>, (i128, usize)> = BTreeMap::new();
        for r in rows {
            match best_by_coeffs.get_mut(&r.coeffs) {
                Some((best_c, best_id)) => {
                    if r.constant < *best_c {
                        *best_c = r.constant;
                        *best_id = r.step_id;
                    }
                }
                None => {
                    best_by_coeffs.insert(r.coeffs, (r.constant, r.step_id));
                }
            }
        }
        rows = best_by_coeffs
            .into_iter()
            .map(|(coeffs, (constant, step_id))| TrackedRow {
                coeffs,
                constant,
                step_id,
            })
            .collect();

        // Pick variable minimizing `(has_nonunit_coeff, pos_count * neg_count)`.
        let cost = |v: usize| {
            let mut pos = 0usize;
            let mut neg = 0usize;
            let mut nonunit = false;
            for r in &rows {
                let c = r.at(v);
                if c > 0 {
                    pos += 1;
                    if c > 1 {
                        nonunit = true;
                    }
                } else if c < 0 {
                    neg += 1;
                    if c < -1 {
                        nonunit = true;
                    }
                }
            }
            (nonunit, pos.saturating_mul(neg))
        };
        let pick = (0..vars.len()).min_by_key(|&k| cost(vars[k]))?;
        let var = vars.swap_remove(pick);

        let mut keep = Vec::new();
        let mut positive = Vec::new();
        let mut negative = Vec::new();
        for r in rows {
            match r.at(var).cmp(&0) {
                std::cmp::Ordering::Equal => keep.push(r),
                std::cmp::Ordering::Greater => positive.push(r),
                std::cmp::Ordering::Less => negative.push(r),
            }
        }

        for a in &positive {
            let ca = a.at(var).unsigned_abs();
            for b in &negative {
                if ops >= max_linear_steps {
                    if let Some(lim) = limits {
                        if !lim.iter().any(|x| x.name == "linear_steps") {
                            lim.push(limit("linear_steps", max_linear_steps, ops + 1));
                        }
                    }
                    return None;
                }
                ops += 1;
                let cb = b.at(var).unsigned_abs();
                let g = gcd_u128(ca, cb);
                let sa = cb / g;
                let sb = ca / g;
                let sa_i = i128::try_from(sa).ok()?;
                let sb_i = i128::try_from(sb).ok()?;

                let mut coeffs = BTreeMap::new();
                for (&k, &va) in &a.coeffs {
                    let sc = va.checked_mul(sa_i)?;
                    if sc != 0 {
                        coeffs.insert(k, sc);
                    }
                }
                for (&k, &vb) in &b.coeffs {
                    let sc = vb.checked_mul(sb_i)?;
                    let next = coeffs.get(&k).copied().unwrap_or(0).checked_add(sc)?;
                    if next == 0 {
                        coeffs.remove(&k);
                    } else {
                        coeffs.insert(k, next);
                    }
                }
                let constant = a
                    .constant
                    .checked_mul(sa_i)?
                    .checked_add(b.constant.checked_mul(sb_i)?)?;

                let comb_id = raw_steps.len();
                raw_steps.push(LinStep::Combine {
                    left: a.step_id,
                    scale_left: sa,
                    right: b.step_id,
                    scale_right: sb,
                });
                let norm = normalize_row(
                    TrackedRow {
                        coeffs,
                        constant,
                        step_id: comb_id,
                    },
                    &mut raw_steps,
                )?;
                if norm.coeffs.is_empty() && norm.constant < 0 {
                    return Some(compact_certificate(
                        &raw_steps,
                        norm.step_id,
                        norm.constant,
                        has_target,
                    ));
                }
                if !norm.coeffs.is_empty() {
                    keep.push(norm);
                }
            }
        }
        rows = keep;
    }
    None
}

/// Prove `target` from `base_facts` via a refutation DAG.
pub(crate) fn prove_linear(
    base_facts: &[LinIneq],
    target: &LinIneq,
    max_linear_steps: usize,
    limits: Option<&mut Vec<ProofBudget>>,
) -> Option<LinRefuteCert> {
    let neg = target.negate()?;
    solve_refutation(Some(neg), base_facts, max_linear_steps, limits)
}

/// Prove that `base_facts` alone are contradictory (equivalent to proving `0 + (-1) >= 0`,
/// whose negation is `0 + 0 >= 0`, trivially unused or directly `target = { [], -1 }`).
pub(crate) fn prove_contradiction(
    base_facts: &[LinIneq],
    max_linear_steps: usize,
    limits: Option<&mut Vec<ProofBudget>>,
) -> Option<LinRefuteCert> {
    solve_refutation(None, base_facts, max_linear_steps, limits)
}

/// Compute tightest provable constant lower bound `lo <= z_node` (if finite within `i64` or carrier)
/// by fast 1-variable interval propagation + binary-refined linear queries when needed.
pub(crate) fn find_tight_bounds(
    base_facts: &[LinIneq],
    node: usize,
    fallback_lo: i128,
    fallback_hi: i128,
    max_linear_steps: usize,
) -> Option<(i64, i64, LinRefuteCert, LinRefuteCert)> {
    // Collect candidate bounds directly implied by 1-var and 2-var rows, plus fallbacks.
    let mut lo_candidates = BTreeSet::from([fallback_lo]);
    let mut hi_candidates = BTreeSet::from([fallback_hi]);

    // Quick direct 1-var scan: `c * z_node + k >= 0` -> if `c > 0`, `z_node >= ceil(-k / c) = -floor(k / c)`.
    let mut var_lo: BTreeMap<usize, i128> = BTreeMap::new();
    let mut var_hi: BTreeMap<usize, i128> = BTreeMap::new();
    for _ in 0..3 {
        for f in base_facts {
            if f.coeffs.len() == 1 {
                let (&v, &c) = f.coeffs.iter().next().unwrap();
                if c > 0 {
                    let bound = -f.constant.div_euclid(c);
                    let entry = var_lo.entry(v).or_insert(bound);
                    *entry = (*entry).max(bound);
                } else if c < 0 {
                    let bound = f.constant.div_euclid(-c);
                    let entry = var_hi.entry(v).or_insert(bound);
                    *entry = (*entry).min(bound);
                }
            } else {
                // Propagate known bounds of all variables except one target variable `v`!
                for (&v, &cv) in &f.coeffs {
                    let mut sum_max = Some(f.constant);
                    for (&other, &co) in &f.coeffs {
                        if other == v {
                            continue;
                        }
                        let extreme = if co > 0 {
                            var_hi.get(&other).copied()
                        } else {
                            var_lo.get(&other).copied()
                        };
                        let Some(ext) = extreme else {
                            sum_max = None;
                            break;
                        };
                        sum_max = sum_max.and_then(|acc| acc.checked_add(co.checked_mul(ext)?));
                    }
                    if let Some(rem) = sum_max {
                        if cv > 0 {
                            let bound = -rem.div_euclid(cv);
                            let entry = var_lo.entry(v).or_insert(bound);
                            *entry = (*entry).max(bound);
                        } else if cv < 0 {
                            let bound = rem.div_euclid(-cv);
                            let entry = var_hi.entry(v).or_insert(bound);
                            *entry = (*entry).min(bound);
                        }
                    }
                }
            }
        }
    }
    if let Some(&b) = var_lo.get(&node) {
        lo_candidates.insert(b);
    }
    if let Some(&b) = var_hi.get(&node) {
        hi_candidates.insert(b);
    }

    let mut best_lo: Option<(i64, LinRefuteCert)> = None;
    for &cand in lo_candidates.iter().rev() {
        let Ok(lo_i64) = i64::try_from(cand) else {
            continue;
        };
        let target = LinIneq::from_terms(&[(node, 1)], -i128::from(lo_i64))?;
        if let Some(cert) = prove_linear(base_facts, &target, max_linear_steps, None) {
            best_lo = Some((lo_i64, cert));
            break;
        }
    }

    let mut best_hi: Option<(i64, LinRefuteCert)> = None;
    for &cand in &hi_candidates {
        let Ok(hi_i64) = i64::try_from(cand) else {
            continue;
        };
        let target = LinIneq::from_terms(&[(node, -1)], i128::from(hi_i64))?;
        if let Some(cert) = prove_linear(base_facts, &target, max_linear_steps, None) {
            best_hi = Some((hi_i64, cert));
            break;
        }
    }

    let (lo, lo_cert) = best_lo?;
    let (hi, hi_cert) = best_hi?;
    (lo <= hi).then_some((lo, hi, lo_cert, hi_cert))
}

/// Evaluate a `LinRefuteCert` independently against `available_facts` and `target`
/// (`None` when certifying pure contradiction of `available_facts`).
pub(crate) fn verify_lin_refute(
    available_facts: &[LinIneq],
    target: Option<&LinIneq>,
    cert: &LinRefuteCert,
) -> Result<(), String> {
    if cert.contradiction_const >= 0 {
        return Err("linear refutation constant must be negative".into());
    }
    for (pos, &f_idx) in cert.used_facts.iter().enumerate() {
        if f_idx >= available_facts.len() {
            return Err(format!(
                "out-of-scope base fact #{f_idx} (only {} admitted)",
                available_facts.len()
            ));
        }
        if pos > 0 && cert.used_facts[pos - 1] >= f_idx {
            return Err("used_facts must be strictly increasing".into());
        }
    }
    let hyp0 = match target {
        Some(t) => t
            .negate()
            .ok_or_else(|| "overflow negating linear target".to_string())?,
        None => LinIneq {
            coeffs: BTreeMap::new(),
            constant: 0,
        },
    };
    let mut derived: Vec<LinIneq> = Vec::with_capacity(cert.steps.len());
    for (si, step) in cert.steps.iter().enumerate() {
        let out = match step {
            LinStep::Hyp(k) => {
                if target.is_some() {
                    if *k == 0 {
                        hyp0.clone()
                    } else {
                        let f_idx = *cert
                            .used_facts
                            .get(k - 1)
                            .ok_or_else(|| format!("invalid hypothesis slot {k} at step {si}"))?;
                        available_facts[f_idx].clone()
                    }
                } else {
                    let f_idx = *cert
                        .used_facts
                        .get(*k)
                        .ok_or_else(|| format!("invalid contradiction slot {k} at step {si}"))?;
                    available_facts[f_idx].clone()
                }
            }
            LinStep::Combine {
                left,
                scale_left,
                right,
                scale_right,
            } => {
                if *left >= si || *right >= si {
                    return Err(format!("non-DAG combine reference at step {si}"));
                }
                let a = &derived[*left];
                let b = &derived[*right];
                let sa = i128::try_from(*scale_left).map_err(|_| "scale overflow")?;
                let sb = i128::try_from(*scale_right).map_err(|_| "scale overflow")?;
                let mut coeffs = BTreeMap::new();
                for (&v, &c) in &a.coeffs {
                    let sc = c.checked_mul(sa).ok_or("combine mul overflow")?;
                    if sc != 0 {
                        coeffs.insert(v, sc);
                    }
                }
                for (&v, &c) in &b.coeffs {
                    let sc = c.checked_mul(sb).ok_or("combine mul overflow")?;
                    let next = coeffs
                        .get(&v)
                        .copied()
                        .unwrap_or(0)
                        .checked_add(sc)
                        .ok_or("combine add overflow")?;
                    if next == 0 {
                        coeffs.remove(&v);
                    } else {
                        coeffs.insert(v, next);
                    }
                }
                let constant = a
                    .constant
                    .checked_mul(sa)
                    .and_then(|x| b.constant.checked_mul(sb).and_then(|y| x.checked_add(y)))
                    .ok_or("combine constant overflow")?;
                LinIneq { coeffs, constant }
            }
            LinStep::Divide { step: s, divisor } => {
                if *s >= si || *divisor == 0 {
                    return Err(format!("invalid divide at step {si}"));
                }
                let d = i128::try_from(*divisor).map_err(|_| "divisor overflow")?;
                let src = &derived[*s];
                let mut coeffs = BTreeMap::new();
                for (&v, &c) in &src.coeffs {
                    if c.rem_euclid(d) != 0 {
                        return Err(format!("coefficient {c} not divisible by {d} at step {si}"));
                    }
                    let q = c.div_euclid(d);
                    if q != 0 {
                        coeffs.insert(v, q);
                    }
                }
                LinIneq {
                    coeffs,
                    constant: src.constant.div_euclid(d),
                }
            }
            LinStep::Weaken { step: s, slack } => {
                if *s >= si {
                    return Err(format!("invalid weaken at step {si}"));
                }
                let sk = i128::try_from(*slack).map_err(|_| "slack overflow")?;
                let src = &derived[*s];
                LinIneq {
                    coeffs: src.coeffs.clone(),
                    constant: src
                        .constant
                        .checked_add(sk)
                        .ok_or("weaken constant overflow")?,
                }
            }
        };
        derived.push(out);
    }
    let final_row = derived
        .get(cert.contradiction_step)
        .ok_or_else(|| "missing contradiction_step".to_string())?;
    if !final_row.coeffs.is_empty() || final_row.constant != cert.contradiction_const {
        return Err(format!(
            "contradiction step produced {:?}, expected const {}",
            final_row, cert.contradiction_const
        ));
    }
    Ok(())
}
