//! Recover a regular camera from a finite table of ordered margins.
//! No matching on syntax. First differences at the origin propose a
//! center. Every remaining point, hidden layer and miss is checked again.
use super::visibility::{Layer, Slice};
use hale_model::proof::SampledOutput;
use serde_json::{json, Value};

const BUDGET: &str = "camera_search_budget";

#[derive(Debug)]
struct Ball {
    center: Vec<i64>,
    squared_radius: u64,
    closed: bool,
    value: i64,
}

impl Ball {
    fn interpolate(layer: usize, samples: &[Slice], units: &[usize]) -> Option<Self> {
        let first = &samples[0].layers[layer];
        let mut radius = first.gap;
        let mut center = Vec::with_capacity(units.len());
        for &unit in units {
            // g(x) = R² - |x-C|² gives g(e_i) - g(0) = 2 C_i - 1.
            let twice = samples[unit].layers[layer]
                .gap
                .checked_sub(first.gap)?
                .checked_add(1)?;
            if twice % 2 != 0 {
                return None;
            }
            let x = twice / 2;
            center.push(i64::try_from(x).ok()?);
            radius = radius.checked_add(x.checked_mul(x)?)?;
        }
        Some(Self {
            center,
            squared_radius: u64::try_from(radius).ok()?,
            closed: first.closed,
            value: first.value,
        })
    }

    fn agrees(&self, point: &[u64], layer: &Layer) -> bool {
        let score = self.center.iter().zip(point).try_fold(
            i128::from(self.squared_radius),
            |s, (&c, &p)| {
                let dx = i128::from(p) - i128::from(c);
                s.checked_sub(dx.checked_mul(dx)?)
            },
        );
        score == Some(layer.gap) && self.closed == layer.closed && self.value == layer.value
    }
}

#[derive(Debug)]
pub(super) struct Camera {
    steps: Vec<u64>,
    objects: Vec<Ball>,
    background: i64,
    width: u64,
}

// Reads are in outer-to-inner order, with the draw varying fastest.
// Within a proposed grid, varying coordinate i by one uses either a
// different draw inside this pixel or the next pixel on that axis.
fn fit(d: &SampledOutput, samples: &[Slice], steps: &[u64]) -> Option<Camera> {
    let mut units = Vec::new();
    for (i, &n) in steps.iter().enumerate() {
        let offset = if n > 1 {
            steps[i + 1..].iter().product::<u64>()
        } else if d.axes[i] > 1 {
            d.domain * d.axes[i + 1..].iter().product::<u64>()
        } else {
            return None;
        };
        units.push(usize::try_from(offset).ok()?);
    }
    let background = samples[0].background;
    let objects = (0..samples[0].layers.len())
        .map(|i| Ball::interpolate(i, samples, &units))
        .collect::<Option<Vec<_>>>()?;
    let mut point = vec![0; steps.len()];
    for (i, slice) in samples.iter().enumerate() {
        let (mut cell, mut draw) = (i as u64 / d.domain, i as u64 % d.domain);
        for j in (0..steps.len()).rev() {
            point[j] = (cell % d.axes[j]) * steps[j] + (draw % steps[j]);
            cell /= d.axes[j];
            draw /= steps[j];
        }
        if !objects
            .iter()
            .zip(&slice.layers)
            .all(|(b, l)| b.agrees(&point, l))
        {
            return None;
        }
    }
    let squared = objects.iter().map(|o| o.squared_radius).max()?;
    let floor = squared.isqrt();
    let width = floor + u64::from(floor * floor < squared);
    Some(Camera {
        steps: steps.to_vec(),
        objects,
        background,
        width,
    })
}

// Try ordered factorizations. Rank and support already have the finite
// evaluation limits. Bound the extra work across all grid hypotheses.
fn search(
    d: &SampledOutput,
    samples: &[Slice],
    steps: &mut [u64],
    axis: usize,
    left: u64,
    budget: &mut usize,
) -> Result<Option<Camera>, &'static str> {
    if axis + 1 == steps.len() {
        let cost = samples.len() * steps.len() * (1 + samples[0].layers.len());
        *budget = budget.checked_sub(cost).ok_or(BUDGET)?;
        steps[axis] = left;
        return Ok(fit(d, samples, steps));
    }
    for n in 1..=left {
        *budget = budget.checked_sub(1).ok_or(BUDGET)?;
        if left % n == 0 {
            steps[axis] = n;
            if let Some(c) = search(d, samples, steps, axis + 1, left / n, budget)? {
                return Ok(Some(c));
            }
        }
    }
    Ok(None)
}

pub(super) fn infer(d: &SampledOutput, samples: &[Slice]) -> Result<Camera, &'static str> {
    let Some(first) = samples.first() else {
        return Err("empty_support");
    };
    if d.axes.is_empty() {
        return Err("no_spatial_axis");
    }
    let size = d.axes.iter().try_fold(d.domain, |n, m| n.checked_mul(*m));
    if size != Some(samples.len() as u64) {
        return Err("incomplete_support");
    }
    if samples
        .iter()
        .any(|s| s.layers.len() != first.layers.len() || s.background != first.background)
    {
        return Err("varying_layers_or_background");
    }
    let mut steps = vec![1; d.axes.len()];
    let mut budget = 1 << 18;
    search(d, samples, &mut steps, 0, d.domain, &mut budget)?.ok_or("no_regular_grid_fit")
}

impl Camera {
    pub(super) fn lean(&self, d: &SampledOutput) -> String {
        let objects = self
            .objects
            .iter()
            .map(|b| {
                format!(
                    "⟨{},{},{},({})⟩",
                    json!(b.center),
                    b.squared_radius,
                    b.closed,
                    b.value
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "⟨{}, {}, [{objects}], ({}), {}⟩",
            json!(d.axes),
            json!(self.steps),
            self.background,
            self.width
        )
    }
    pub(super) fn report(&self, name: &str) -> Value {
        let objects: Vec<_> = self
            .objects
            .iter()
            .enumerate()
            .map(|(i, b)| {
                json!({
                    "center": b.center, "squared_radius": b.squared_radius,
                    "closed": b.closed, "value": b.value,
                    "depth": self.width + 1 + (i as u64) * (2*self.width + 1)
                })
            })
            .collect();
        json!({"status":"checked","theorem":format!("{name}_scene"),"steps":self.steps,
            "objects":objects,"background":self.background,"slab_half_width":self.width,
            "scope":"finite_orthographic_grid",
            "host":{"status":"conditional","theorem":format!("{name}_marginal"),
                "requires":["uniform_product_multiset_per_coordinate",
                    "all_observations_present","bounded_error_per_seed"],
                "witness":"shared_product_tape"}
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_axes_from_mixed_subpixel_rates() {
        let d = SampledOutput {
            source: Err("no source command"),
            prefix: vec![],
            axes: vec![2, 3, 2],
            draws: 5,
            domain: 6,
            callee: "sum".into(),
            slot: 0,
            arguments: vec![],
        };
        let mut samples = Vec::new();
        for a in 0..2i128 {
            for b in 0..3i128 {
                for c in 0..2i128 {
                    for draw in 0..6i128 {
                        let x = 2 * a + draw / 3;
                        let z = 3 * c + draw % 3;
                        samples.push(Slice {
                            layers: vec![
                                Layer {
                                    gap: 9 - (x + 2).pow(2) - (b - 1).pow(2) - (z - 4).pow(2),
                                    closed: true,
                                    value: 60,
                                },
                                Layer {
                                    gap: 6 - (x - 1).pow(2) - (b - 3).pow(2) - z * z,
                                    closed: false,
                                    value: 12,
                                },
                            ],
                            background: -7,
                        });
                    }
                }
            }
        }
        let c = infer(&d, &samples).unwrap();
        assert_eq!(c.steps, [2, 1, 3]);
        assert_eq!(c.objects[0].center, [-2, 1, 4]);
        assert_eq!(c.objects[1].squared_radius, 6);
        assert_eq!(c.width, 3);
        let last = samples.len() - 1;
        samples[last].layers[1].gap -= 1;
        assert_eq!(infer(&d, &samples).unwrap_err(), "no_regular_grid_fit");
        samples[last].background += 1;
        assert_eq!(
            infer(&d, &samples).unwrap_err(),
            "varying_layers_or_background"
        );
        assert_eq!(
            search(&d, &samples, &mut [1; 3], 0, d.domain, &mut 0).unwrap_err(),
            BUDGET
        );
    }
}
