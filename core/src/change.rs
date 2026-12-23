//! Splitting an amount into denominations, and checking that the result fits an inventory.

use std::collections::BTreeMap;

use crate::nbt::Stack;

/// Largest dynamic programming table, in cells. Bounds the work one command can cause.
const MAX_CELLS: i64 = 300_000;

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The counts per denomination, in the order given.
///
/// # Errors
/// With the closest payable amount below `total` when it cannot be paid exactly.
pub fn make_change(total: i64, denominations: &[i64]) -> Result<Vec<u32>, i64> {
    let mut order: Vec<usize> = (0..denominations.len())
        .filter(|i| denominations[*i] > 0)
        .collect();
    order.sort_by_key(|i| std::cmp::Reverse(denominations[*i]));
    if total <= 0 || order.is_empty() {
        return Err(0);
    }
    let unit = order.iter().fold(0, |acc, i| gcd(acc, denominations[*i]));
    let target = total / unit;
    let mut counts = vec![0i64; denominations.len()];
    let mut rest = target;

    // When every denomination divides the next larger one, greedy is optimal. Otherwise only
    // the part above the table is taken greedily and the table finds the fewest items.
    let chain = order
        .windows(2)
        .all(|pair| denominations[pair[0]] % denominations[pair[1]] == 0);
    for i in &order {
        if !chain && rest <= MAX_CELLS {
            break;
        }
        let value = denominations[*i] / unit;
        let keep = if chain {
            0
        } else if value < MAX_CELLS / 2 {
            value.saturating_mul(value).min(MAX_CELLS - value)
        } else {
            0
        };
        let take = (rest - keep).max(0) / value;
        counts[*i] += take;
        rest -= take * value;
    }

    let mut unpaid = 0;
    if !chain && rest > 0 {
        let small: Vec<(usize, usize)> = order
            .iter()
            .filter_map(|i| {
                let value = usize::try_from(denominations[*i] / unit).ok()?;
                (i64::try_from(value).ok()? <= MAX_CELLS).then_some((*i, value))
            })
            .collect();
        // Without a denomination that fits the table, the rest simply cannot be paid.
        let size = if small.is_empty() {
            0
        } else {
            usize::try_from(rest).unwrap_or(0)
        };
        let mut best = vec![(u32::MAX, usize::MAX); size + 1];
        best[0].0 = 0;
        for amount in 1..=size {
            for (slot, (_, value)) in small.iter().enumerate() {
                if *value <= amount
                    && best[amount - value].0 != u32::MAX
                    && best[amount - value].0 + 1 < best[amount].0
                {
                    best[amount] = (best[amount - value].0 + 1, slot);
                }
            }
        }
        let mut at = (0..=size)
            .rev()
            .find(|a| best[*a].0 != u32::MAX)
            .unwrap_or(0);
        unpaid = rest - i64::try_from(at).unwrap_or(0);
        while at > 0 {
            let (i, value) = small[best[at].1];
            counts[i] += 1;
            at -= value;
        }
    } else if rest > 0 {
        unpaid = rest;
    }

    let paid = (target - unpaid) * unit;
    if paid != total {
        return Err(paid);
    }
    counts
        .into_iter()
        .map(|count| u32::try_from(count).map_err(|_| 0))
        .collect()
}

/// Inventory slots and items that `counts` of `kinds` (value, stack size) take up.
#[must_use]
pub fn space(kinds: &[(i64, u32)], counts: &[u32]) -> (u64, u64) {
    kinds
        .iter()
        .zip(counts)
        .fold((0, 0), |(slots, items), ((_, size), count)| {
            (
                slots + u64::from(count.div_ceil((*size).max(1))),
                items + u64::from(*count),
            )
        })
}

/// Exchanges `have` items of `kinds` (value, stack size) for the same worth in the fewest slots,
/// and among those in the fewest items. Never needs more slots than `have` stacked up.
///
/// The result is optimal when every value divides the next larger one, like gold nuggets, ingots
/// and blocks. The fewest items are not always the fewest slots: 65 blocks, an ingot and a nugget
/// need 4 slots, but 64 blocks, 10 ingots and a nugget only 3.
#[must_use]
pub fn compact(kinds: &[(i64, u32)], have: &[u32]) -> Vec<u32> {
    /// Bounds the work for unusual sets of values.
    const MAX_STATES: usize = 512;
    let total = kinds
        .iter()
        .zip(have)
        .try_fold(0i64, |sum, ((value, _), count)| {
            sum.checked_add(value.checked_mul(i64::from(*count))?)
        });
    let Some(total) = total.filter(|total| *total > 0) else {
        return have.to_vec();
    };
    let mut order: Vec<usize> = (0..kinds.len()).filter(|i| kinds[*i].0 > 0).collect();
    order.sort_by_key(|i| std::cmp::Reverse(kinds[*i].0));

    // Per kind, dearest first: as many as possible, or only full stacks of it. Giving up a full
    // stack never pays, because the same worth in cheaper items needs at least one slot too.
    let mut states = BTreeMap::from([(total, vec![0u32; kinds.len()])]);
    for i in order {
        let (value, size) = (kinds[i].0, i64::from(kinds[i].1.max(1)));
        let mut next: BTreeMap<i64, Vec<u32>> = BTreeMap::new();
        for (rest, counts) in states {
            let most = rest / value;
            for take in [most, most - most % size] {
                let Ok(count) = u32::try_from(take) else {
                    continue;
                };
                let mut counts = counts.clone();
                counts[i] = count;
                let left = rest - take * value;
                match next.get(&left) {
                    Some(known) if space(kinds, known) <= space(kinds, &counts) => {}
                    _ => {
                        next.insert(left, counts);
                    }
                }
            }
        }
        while next.len() > MAX_STATES {
            next.pop_last();
        }
        states = next;
    }
    match states.remove(&0) {
        Some(best) if space(kinds, &best) < space(kinds, have) => best,
        _ => have.to_vec(),
    }
}

/// Whether all `gives` (template, count, stack size) fit into the slots.
#[must_use]
pub fn fits(slots: &[Option<Stack>], gives: &[(&Stack, u32, u32)]) -> bool {
    let mut free = u64::try_from(slots.iter().filter(|slot| slot.is_none()).count()).unwrap_or(0);
    for (template, count, max) in gives {
        let max = (*max).max(1);
        let partial: u64 = slots
            .iter()
            .flatten()
            .filter(|stack| stack.similar(template))
            .map(|stack| u64::from(max.saturating_sub(stack.count)))
            .sum();
        let needed = u64::from(*count)
            .saturating_sub(partial)
            .div_ceil(u64::from(max));
        if needed > free {
            return false;
        }
        free -= needed;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(counts: &[u32], values: &[i64]) -> i64 {
        counts
            .iter()
            .zip(values)
            .map(|(c, v)| i64::from(*c) * v)
            .sum()
    }

    #[test]
    fn canonical_systems_use_the_fewest_items() {
        assert_eq!(make_change(28_600, &[10_000, 1000, 100]), Ok(vec![2, 8, 6]));
    }

    #[test]
    fn non_canonical_systems_are_solved() {
        assert_eq!(make_change(6, &[4, 3, 1]), Ok(vec![0, 2, 0]));
        // Greedy would take a 10 and get stuck.
        assert_eq!(make_change(12, &[10, 3]), Ok(vec![0, 4]));
    }

    #[test]
    fn reports_the_closest_lower_amount() {
        assert_eq!(make_change(1050, &[1000, 100]), Err(1000));
        assert_eq!(make_change(11, &[10, 3]), Err(10));
        assert_eq!(make_change(5, &[10]), Err(0));
        assert_eq!(make_change(5, &[]), Err(0));
        assert_eq!(make_change(0, &[1]), Err(0));
    }

    #[test]
    fn every_result_adds_up() {
        for values in [
            vec![7, 5, 3],
            vec![250, 90, 35],
            vec![1_000_000, 999, 7],
            vec![6, 10, 15],
        ] {
            for amount in (1..4000).chain([123_456_789, 98_765]) {
                match make_change(amount, &values) {
                    Ok(counts) => assert_eq!(total(&counts, &values), amount),
                    Err(lower) => assert!(lower < amount, "{lower} for {amount}"),
                }
            }
        }
    }

    #[test]
    fn huge_amounts_stay_cheap() {
        let values = [999_999_937, 7, 3];
        let counts = make_change(i64::from(u32::MAX) * 1000, &values).expect("payable");
        assert_eq!(total(&counts, &values), i64::from(u32::MAX) * 1000);
        assert_eq!(make_change(i64::MAX, &[1]), Err(0));
    }

    const GOLD: [(i64, u32); 3] = [(81, 64), (9, 64), (1, 64)];

    #[test]
    fn compacting_gold() {
        assert_eq!(compact(&GOLD, &[0, 0, 9]), [0, 1, 0]);
        // One slot of 37 nuggets instead of two for 4 ingots and a nugget.
        assert_eq!(compact(&GOLD, &[2, 20, 100]), [5, 0, 37]);
        assert_eq!(compact(&GOLD, &[0, 6, 28]), [1, 0, 1]);
        assert_eq!(compact(&GOLD, &[0, 0, 8]), [0, 0, 8]);
        assert_eq!(compact(&GOLD, &[0, 0, 0]), [0, 0, 0]);
        // Fewer slots win over fewer items.
        assert_eq!(compact(&GOLD, &[65, 1, 1]), [64, 10, 1]);
        assert_eq!(compact(&GOLD, &[64, 10, 1]), [64, 10, 1]);
    }

    #[test]
    fn compacting_a_chain_is_optimal() {
        for size in [1, 4, 16, 64] {
            let kinds = GOLD.map(|(value, _)| (value, size));
            for total in 1..=3000u32 {
                let mut best = (u64::MAX, u64::MAX);
                for blocks in 0..=total / 81 {
                    let rest = total - blocks * 81;
                    for ingots in 0..=rest / 9 {
                        best = best.min(space(&kinds, &[blocks, ingots, rest - ingots * 9]));
                    }
                }
                let counts = compact(&kinds, &[0, 0, total]);
                assert_eq!(space(&kinds, &counts), best, "{total} in stacks of {size}");
            }
        }
    }

    #[test]
    fn compacting_keeps_the_worth_and_never_grows() {
        for kinds in [
            GOLD.to_vec(),
            vec![
                (1000, 64),
                (500, 64),
                (100, 64),
                (90, 64),
                (10, 64),
                (1, 16),
            ],
            vec![(7, 64), (5, 1), (3, 16)],
        ] {
            let values: Vec<i64> = kinds.iter().map(|kind| kind.0).collect();
            for seed in 0..5000u32 {
                let have: Vec<u32> = (0..u32::try_from(kinds.len()).expect("small"))
                    .map(|i| seed.wrapping_mul(2_654_435_761).rotate_left(i * 7) % 200)
                    .collect();
                let counts = compact(&kinds, &have);
                assert_eq!(total(&counts, &values), total(&have, &values));
                assert!(space(&kinds, &counts) <= space(&kinds, &have));
                assert_eq!(compact(&kinds, &counts), counts, "stable");
            }
        }
    }

    #[test]
    fn space_counts_partial_stacks_once() {
        let ingot = Stack::plain("gold_ingot", 1);
        let paper = Stack::plain("paper", 1);
        let slots = [Some(ingot.with_count(60)), None];
        assert!(fits(&slots, &[(&ingot, 68, 64)]));
        assert!(!fits(&slots, &[(&ingot, 69, 64)]));
        assert!(fits(&slots, &[(&ingot, 4, 64), (&paper, 64, 64)]));
        assert!(!fits(&slots, &[(&ingot, 5, 64), (&paper, 1, 64)]));
        assert!(!fits(&[Some(paper.with_count(64))], &[(&ingot, 1, 64)]));
    }
}
