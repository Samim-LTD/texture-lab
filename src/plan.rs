//! One resolution per source image. Costs include every level down to 1x1.
pub fn bytes(mut w: u32, mut h: u32) -> u64 {
    let mut sum = 0;
    loop {
        sum += u64::from(w) * u64::from(h) * 4;
        if (w, h) == (1, 1) {
            return sum;
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
}

#[derive(Clone)]
struct State {
    cost: u64,
    loss: f64,
    levels: Vec<usize>,
}

// Prune dominated partial plans. Bound work even for 32 unrelated, odd-sized images.
// Thinning preserves both endpoints, including the cheapest feasible plan.
pub fn solve(curves: &[Vec<(u64, f64)>], budget: u64) -> Option<Vec<usize>> {
    let mut frontier = vec![State {
        cost: 0,
        loss: 0.,
        levels: vec![],
    }];
    for curve in curves {
        let mut next = Vec::new();
        for prev in frontier {
            for (level, &(cost, loss)) in curve.iter().enumerate() {
                if prev.cost + cost > budget {
                    continue;
                }
                let mut levels = prev.levels.clone();
                levels.push(level);
                next.push(State {
                    cost: prev.cost + cost,
                    loss: prev.loss + loss,
                    levels,
                });
            }
        }
        next.sort_unstable_by(|a, b| a.cost.cmp(&b.cost).then_with(|| a.loss.total_cmp(&b.loss)));
        let mut best = f64::INFINITY;
        next.retain(|s| {
            if s.loss < best {
                best = s.loss;
                true
            } else {
                false
            }
        });
        if next.len() > 4096 {
            next = (0..4096)
                .map(|i| next[i * (next.len() - 1) / 4095].clone())
                .collect();
        }
        frontier = next;
    }
    frontier.pop().map(|s| s.levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rectangular_mips() {
        assert_eq!(bytes(1, 1), 4);
        assert_eq!(bytes(7, 3), 4 * (21 + 3 + 1));
        assert_eq!(bytes(1, 8), 4 * 15);
    }
    #[test]
    fn allocates_detail_to_the_more_visible_map() {
        let curves = [vec![(100, 0.), (25, 4.)], vec![(100, 0.), (25, 25.)]];
        assert_eq!(solve(&curves, 125), Some(vec![1, 0]));
        assert_eq!(solve(&curves, 49), None);
        assert_eq!(solve(&curves, 50), Some(vec![1, 1]));
        assert_eq!(solve(&curves, 200), Some(vec![0, 0]));
    }
    #[test]
    fn matches_exhaustive_search_for_small_inputs() {
        let curves = vec![
            vec![(42, 0.), (11, 1.), (2, 8.)],
            vec![(39, 0.), (9, 4.), (3, 7.)],
            vec![(32, 0.), (8, 3.), (1, 17.)],
        ];
        for cap in 0..=115 {
            let mut best = f64::INFINITY;
            for a in &curves[0] {
                for b in &curves[1] {
                    for c in &curves[2] {
                        if a.0 + b.0 + c.0 <= cap {
                            best = best.min(a.1 + b.1 + c.1)
                        }
                    }
                }
            }
            let Some(p) = solve(&curves, cap) else {
                assert!(best.is_infinite());
                continue;
            };
            assert_eq!(
                best,
                p.iter()
                    .enumerate()
                    .map(|(i, &l)| curves[i][l].1)
                    .sum::<f64>()
            );
            assert!(
                p.iter()
                    .enumerate()
                    .map(|(i, &l)| curves[i][l].0)
                    .sum::<u64>()
                    <= cap
            );
        }
    }
}
