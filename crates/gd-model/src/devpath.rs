//! Devotion construction and respec sequences (M19).
//!
//! Given a legal final layout (a set of completed constellations, as
//! [`crate::devotions::DevotionRules`] defines legality), produce an ordered
//! sequence of allocations that reaches it from zero points — or, from the
//! user's current layout, a minimum-edit respec sequence — where every
//! intermediate state is legal.
//!
//! # Legality of a prefix
//!
//! A state is the set of *completed* constellations. A completed constellation
//! contributes its full star cost and its full granted affinity. Adding a
//! constellation `c` to a legal state `P` is legal iff the completed set
//! `P ∪ {c}` is legal as a final layout ([`addable`]): the point budget holds,
//! `c`'s affinity requirement is met by the pool of `P` *plus `c`'s own given
//! affinity* (the M10 completed-constellation self-support rule), and no
//! Crossroads color conflict appears. Removing `c` is legal iff `P \ {c}`
//! stays legal ([`removable`]): the removed constellation's granted affinity
//! may no longer support the remaining stars.
//!
//! # Why construction needs no search
//!
//! "Addable" is monotone: adding constellations only grows the affinity pool
//! and the point total, so a constellation that is addable in some state stays
//! addable in every superset state. The maximal reachable set by additions is
//! therefore the unique fixpoint [`closure`]; a target is pure-add reachable
//! iff it is contained in the closure. No BFS/A* is needed for construction —
//! a BFS over prefixes would explore the same monotone structure and add
//! nothing (every activation order is optimal at |target| allocations). This
//! is why the brief's "A* if BFS is slow" never triggers.
//!
//! The interesting failure is the *mutual-dependence stall*: a legal final
//! layout whose constellations each need more affinity than the pool plus
//! their own given can supply in any addition order (example: X gives 1
//! needs 2 Eldritch, Y gives 1 needs 2 — {X, Y} is legal as a final layout
//! but neither can be completed first). Those layouts are reported with the
//! blocking affinities, and the same stall makes the reverse (full removal
//! back to the empty layout) impossible.
//!
//! # Respec search
//!
//! A respec is a shortest path in the add/remove graph over legal subsets of
//! `from ∪ to` (no temporary third-party constellations: the brief's
//! minimum-edit removals/additions move only between the current layout and
//! the target). The edit count is forced — every `from \ to` constellation
//! must be removed and every `to \ from` must be added — so any successful
//! sequence is minimum-edit and the search only orders the moves. A
//! deterministic greedy walk (add the first addable target constellation,
//! else remove the first removable start-only one) handles the flat cases;
//! when it dead-ends, A* over legal subsets with the Hamming heuristic (each
//! move changes exactly one constellation's membership, so the mismatch
//! count is admissible) finds the interleaving, with two exact prunes: the
//! immediate point budget inside [`addable`], and the subset prune (when no
//! removals are left, [`closure`] decides reachability). Real respecs are
//! tiny — the removal-only and addition-only structures dominate.
//!
//! # In-game mapping
//!
//! Constellations are allocated as star blocks: the constellation's stars in
//! the data's `devotionButton1..8` order, one devotion point each; removals
//! refund the block's stars in reverse order. The in-game respec cost
//! (Aether Crystals per refunded point) and cooldown are informational
//! output, not constraints of this search.

use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::devotions::{DevotionRules, DevotionViolation};

/// One edit of a respec sequence: complete a constellation (add all its
/// stars) or remove it (refund all its stars).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevPathEdit {
    Add(String),
    Remove(String),
}

/// An ordered sequence of edits: each prefix's completed-constellation set is
/// legal under [`DevotionRules`], and applying all edits lands exactly on the
/// target layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevPathPlan {
    pub edits: Vec<DevPathEdit>,
}

/// Why no legal sequence exists.
#[derive(Debug, Clone, PartialEq)]
pub enum DevPathFailure {
    /// The target is not a legal final layout (M10 `DevotionRules`).
    IllegalTarget(Vec<DevotionViolation>),
    /// The starting layout is not a legal final layout (no legal prefix to
    /// begin from).
    IllegalStart(Vec<DevotionViolation>),
    /// The start layout carries constellations outside the target: a pure-add
    /// walk cannot end on the target; use [`respec`].
    NotPureAdd,
    /// No pure-add construction from the start reaches the target: the
    /// layouts are legal but stuck in a mutual-dependence stall. The blockers
    /// list which constellation needs which affinity that the layout cannot
    /// supply (see [`BlockingAffinity`]).
    Unreachable(Vec<BlockingAffinity>),
    /// The respec search exceeded its state budget. The blockers are the
    /// union of affinity deficits seen on the explored frontier (an honest
    /// report, never a silent "impossible").
    SearchExhausted(Vec<BlockingAffinity>),
}

/// One affinity a constellation needs at allocation time that the reachable
/// pool cannot supply.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockingAffinity {
    /// The constellation whose requirement is unmet.
    pub constellation: String,
    /// Affinity color index (see `AFFINITY_NAMES`).
    pub color: usize,
    /// Affinity the constellation requires.
    pub required: f32,
    /// The most affinity available when it could be allocated: the pool of
    /// the maximal reachable state plus the constellation's own given
    /// affinity (the self-support rule).
    pub available: f32,
}

/// Total star point cost of a layout.
fn cost_of(rules: &DevotionRules<'_>, layout: &[String]) -> u32 {
    layout
        .iter()
        .map(|p| rules.constellations.get(p).map_or(0, |s| s.len() as u32))
        .sum()
}

/// Affinity pool granted by a layout: sum of each completed constellation's
/// given affinity.
fn pool_of(rules: &DevotionRules<'_>, layout: &[String]) -> [f32; 5] {
    let mut pool = [0.0f32; 5];
    for p in layout {
        if let Some(aff) = rules.affinity.get(p) {
            for k in 0..5 {
                pool[k] += aff[k].0;
            }
        }
    }
    pool
}

/// True iff adding `path` to the legal layout `layout` keeps it legal.
///
/// Only `path`'s own requirement needs checking: `layout` was legal and its
/// pool only grows, so the existing constellations stay satisfied. The
/// self-support rule means `path`'s requirement is met by the pool *including
/// its own given affinity*.
pub fn addable(rules: &DevotionRules<'_>, layout: &[String], path: &str) -> bool {
    if layout.iter().any(|p| p == path) {
        return false;
    }
    if cost_of(rules, layout) + rules.constellations.get(path).map_or(0, |s| s.len() as u32)
        > rules.budget
    {
        return false;
    }
    if let Some(color) = rules.crossroads_color(path)
        && layout
            .iter()
            .any(|p| rules.crossroads_color(p) == Some(color))
    {
        return false;
    }
    let pool = pool_of(rules, layout);
    let Some(aff) = rules.affinity.get(path) else {
        return true;
    };
    (0..5).all(|k| aff[k].1 <= pool[k] + aff[k].0)
}

/// True iff removing `path` from `layout` keeps the remainder legal (the M10
/// removal rule: a removed feeder's granted affinity may no longer support
/// dependent stars).
pub fn removable(rules: &DevotionRules<'_>, layout: &[String], path: &str) -> bool {
    let Some(i) = layout.iter().position(|p| p == path) else {
        return false;
    };
    let mut rest = layout.to_vec();
    rest.remove(i);
    rules.legal(&rest)
}

/// The maximal pure-add set reachable from `start` within `universe`.
///
/// Because addability is monotone (the pool only grows), the closure is the
/// unique fixpoint of "add everything addable" and is order-independent: the
/// target is pure-add reachable from `start` iff `target ⊆ closure(...)`.
pub fn closure(rules: &DevotionRules<'_>, start: &[String], universe: &[String]) -> Vec<String> {
    let mut state: Vec<String> = start.to_vec();
    state.sort();
    let mut remaining: Vec<&String> = universe.iter().collect();
    remaining.sort();
    loop {
        let mut added = false;
        remaining.retain(|p| {
            if state.binary_search(p).is_ok() {
                return false;
            }
            if addable(rules, &state, p) {
                let pos = state.binary_search(p).unwrap_err();
                state.insert(pos, (*p).clone());
                added = true;
                false
            } else {
                true
            }
        });
        if !added {
            break;
        }
    }
    state
}

/// Sort + dedupe a layout (deterministic state representation).
fn canonical(layout: &[String]) -> Vec<String> {
    let mut out = layout.to_vec();
    out.sort();
    out.dedup();
    out
}

/// The blocking affinities of a pure-add attempt from `start` to `target`.
///
/// Every constellation of `target` outside the closure is a blocker for each
/// affinity color it needs beyond what the closure pool plus its own given
/// affinity can supply. Sorted by deficit, most blocking first.
pub fn add_blockers(
    rules: &DevotionRules<'_>,
    start: &[String],
    target: &[String],
) -> Vec<BlockingAffinity> {
    let reached = closure(rules, start, target);
    let pool = pool_of(rules, &reached);
    let mut blockers = Vec::new();
    for p in target {
        if reached.binary_search(p).is_ok() {
            continue;
        }
        let Some(aff) = rules.affinity.get(p) else {
            continue;
        };
        for k in 0..5 {
            if aff[k].1 > pool[k] + aff[k].0 {
                blockers.push(BlockingAffinity {
                    constellation: p.clone(),
                    color: k,
                    required: aff[k].1,
                    available: pool[k] + aff[k].0,
                });
            }
        }
    }
    blockers.sort_by(|a, b| {
        (b.required - b.available)
            .partial_cmp(&(a.required - a.available))
            .unwrap()
            .then_with(|| a.constellation.cmp(&b.constellation))
            .then_with(|| a.color.cmp(&b.color))
    });
    blockers
}

/// A pure-add construction from `start` to `target`: the constellation paths
/// in an order where every prefix's completed set is legal.
///
/// The start must be a subset of the target (an add-only walk cannot remove
/// a start constellation); mixed layouts must use [`respec`]. Every reachable
/// target has such an order (the closure activation order); any such order
/// allocates exactly `|target \ start|` constellations, so no order is better
/// than another — BFS would explore the same monotone lattice without finding
/// anything shorter.
pub fn construct(
    rules: &DevotionRules<'_>,
    start: &[String],
    target: &[String],
) -> Result<Vec<String>, DevPathFailure> {
    let from = canonical(start);
    let to = canonical(target);
    if !rules.legal(&to) {
        return Err(DevPathFailure::IllegalTarget(rules.violations(&to)));
    }
    if !rules.legal(&from) {
        return Err(DevPathFailure::IllegalStart(rules.violations(&from)));
    }
    if !from.iter().all(|p| to.binary_search(p).is_ok()) {
        return Err(DevPathFailure::NotPureAdd);
    }
    let reached = closure(rules, &from, &to);
    if to.iter().all(|p| reached.binary_search(p).is_ok()) {
        // Reconstruct a legal activation order from the start state so the
        // emitted sequence is a valid walk, not just a set.
        let order = activation_order(rules, &from, &to);
        Ok(order)
    } else {
        Err(DevPathFailure::Unreachable(add_blockers(rules, &from, &to)))
    }
}

/// A valid allocation order: at each step the next constellation is addable
/// to the current completed set. The closure round loop with a deterministic
/// (sorted) pick order guarantees this.
fn activation_order(rules: &DevotionRules<'_>, from: &[String], to: &[String]) -> Vec<String> {
    let mut state: Vec<String> = from.to_vec();
    state.sort();
    let mut remaining: Vec<&String> = to
        .iter()
        .filter(|p| state.binary_search(p).is_err())
        .collect();
    remaining.sort();
    let mut order = Vec::new();
    while !remaining.is_empty() {
        let mut progressed = false;
        let mut i = 0;
        while i < remaining.len() {
            if addable(rules, &state, remaining[i]) {
                let p = remaining.remove(i).clone();
                let pos = state.binary_search(&p).unwrap_err();
                state.insert(pos, p.clone());
                order.push(p);
                progressed = true;
            } else {
                i += 1;
            }
        }
        debug_assert!(progressed, "activation order stalls on a reachable target");
    }
    order
}

/// Minimum-edit respec from `from` to `to`.
///
/// The edit count is forced: every constellation of `from \ to` must be
/// removed and every constellation of `to \ from` must be added, so any
/// successful sequence is minimum-edit. The search therefore only has to
/// find a *legal order*. A greedy constructive walk (add the first addable
/// target constellation, else remove the first removable start-only one,
/// deterministically) handles the flat cases; when it dead-ends, an A* over
/// legal subsets of `from ∪ to` (Hamming heuristic, exact immediate-budget
/// and subset/closure prunes) finds the interleaving or reports the blocking
/// affinities. No temporary third-party constellations are used: every
/// intermediate state is a legal subset of `from ∪ to`.
pub fn respec(
    rules: &DevotionRules<'_>,
    from: &[String],
    to: &[String],
) -> Result<DevPathPlan, DevPathFailure> {
    const MAX_EXPANDED: usize = 200_000;
    let from = canonical(from);
    let to = canonical(to);
    if !rules.legal(&from) {
        return Err(DevPathFailure::IllegalStart(rules.violations(&from)));
    }
    if !rules.legal(&to) {
        return Err(DevPathFailure::IllegalTarget(rules.violations(&to)));
    }
    if from == to {
        return Ok(DevPathPlan { edits: Vec::new() });
    }
    // Pure-add fast path: no edits remove anything. Only valid when the
    // start carries no constellation outside the target — otherwise the
    // additions would end on a superset of `to`.
    if from.iter().all(|p| to.binary_search(p).is_ok()) {
        let reached = closure(rules, &from, &to);
        if to.iter().all(|p| reached.binary_search(p).is_ok()) {
            let order = activation_order(rules, &from, &to);
            return Ok(DevPathPlan {
                edits: order.into_iter().map(DevPathEdit::Add).collect(),
            });
        }
    }
    if let Some(plan) = greedy_respec(rules, &from, &to) {
        return Ok(plan);
    }

    let mut universe: Vec<String> = from.iter().chain(to.iter()).cloned().collect();
    universe.sort();
    universe.dedup();

    // A*: f = g + h with h = Hamming(state, to) (each move changes exactly
    // one constellation's membership). Nodes are stored in an arena; the heap
    // holds (f, g, node index).
    let mut nodes: Vec<(Vec<String>, Vec<DevPathEdit>)> = vec![(from.clone(), Vec::new())];
    let mut heap: BinaryHeap<std::cmp::Reverse<(u32, u32, usize)>> = BinaryHeap::new();
    let mut visited: HashSet<Vec<String>> = HashSet::new();
    visited.insert(from.clone());
    let mut expanded = 0usize;
    let hamming = |state: &[String]| -> u32 {
        let mut h = 0u32;
        for p in &to {
            if state.binary_search(p).is_err() {
                h += 1;
            }
        }
        for p in state {
            if to.binary_search(p).is_err() {
                h += 1;
            }
        }
        h
    };
    heap.push(std::cmp::Reverse((hamming(&from), 0, 0)));
    while let Some(std::cmp::Reverse((_f, g, idx))) = heap.pop() {
        if expanded >= MAX_EXPANDED {
            break;
        }
        expanded += 1;
        let (state, edits) = nodes[idx].clone();
        if state == to {
            return Ok(DevPathPlan {
                edits: edits.clone(),
            });
        }
        // Subset prune: with no removals left, closure decides reachability.
        if state.iter().all(|p| to.binary_search(p).is_ok()) {
            let reached = closure(rules, &state, &to);
            if to.iter().all(|p| reached.binary_search(p).is_ok()) {
                // The remaining path is pure additions; the closure order
                // allocates exactly the missing constellations.
                let mut final_edits = edits.clone();
                for p in activation_order(rules, &state, &to) {
                    final_edits.push(DevPathEdit::Add(p));
                }
                return Ok(DevPathPlan { edits: final_edits });
            }
            continue;
        }
        // Adds. Only the immediate budget (inside addable) is a sound prune
        // here: a path may add early and make room later by removing a
        // start-only constellation, so an eventual-total check would wrongly
        // reject legal interleavings. The subset branch above already
        // short-circuits the no-removals case.
        for p in &to {
            if state.binary_search(p).is_ok() {
                continue;
            }
            if !addable(rules, &state, p) {
                continue;
            }
            let mut next = state.clone();
            let pos = next.binary_search(p).unwrap_err();
            next.insert(pos, p.clone());
            if !visited.insert(next.clone()) {
                continue;
            }
            let mut next_edits = edits.clone();
            next_edits.push(DevPathEdit::Add(p.clone()));
            let idx = nodes.len();
            nodes.push((next.clone(), next_edits));
            heap.push(std::cmp::Reverse((g + 1 + hamming(&next), g + 1, idx)));
        }
        // Removes: any present constellation whose removal keeps the state
        // legal, including shared ones — a minimum-edit path may need to
        // remove a shared constellation temporarily (e.g. swapping a
        // Crossroads variant that strands its dependent). The Hamming
        // heuristic charges such a detour its full cost.
        for p in &universe {
            if state.binary_search(p).is_err() {
                continue;
            }
            if !removable(rules, &state, p) {
                continue;
            }
            let mut next = state.clone();
            let pos = next.binary_search(p).unwrap();
            next.remove(pos);
            if !visited.insert(next.clone()) {
                continue;
            }
            let mut next_edits = edits.clone();
            next_edits.push(DevPathEdit::Remove(p.clone()));
            let idx = nodes.len();
            nodes.push((next, next_edits));
            heap.push(std::cmp::Reverse((
                g + 1 + hamming(&nodes[idx].0),
                g + 1,
                idx,
            )));
        }
    }
    // No path: report the blockers seen on the explored frontier, honestly.
    let blockers = respec_blockers(rules, &nodes, &to);
    if expanded >= MAX_EXPANDED {
        Err(DevPathFailure::SearchExhausted(blockers))
    } else {
        Err(DevPathFailure::Unreachable(blockers))
    }
}

/// A deterministic greedy walk: at every state add the first addable target
/// constellation, else remove the first removable start-only constellation.
/// The walk restricts removals to `from \ to`: removing a shared
/// constellation would force a +2 detour, which can never be minimum-edit.
/// Because the edit count is forced, any successful walk is minimum-edit.
/// Returns `None` when the walk dead-ends (no addable addition and no
/// removable start-only constellation) — a structured case the A* must
/// untangle (e.g. a Crossroads swap that strands a shared dependent).
fn greedy_respec(rules: &DevotionRules<'_>, from: &[String], to: &[String]) -> Option<DevPathPlan> {
    let mut state = from.to_vec();
    let mut edits = Vec::new();
    while state != to {
        let mut progressed = false;
        for b in to {
            if state.binary_search(b).is_err() && addable(rules, &state, b) {
                let pos = state.binary_search(b).unwrap_err();
                state.insert(pos, b.clone());
                edits.push(DevPathEdit::Add(b.clone()));
                progressed = true;
                break;
            }
        }
        if progressed {
            continue;
        }
        for a in from.iter().filter(|a| to.binary_search(a).is_err()) {
            if state.binary_search(a).is_ok() && removable(rules, &state, a) {
                let pos = state.binary_search(a).unwrap();
                state.remove(pos);
                edits.push(DevPathEdit::Remove(a.clone()));
                progressed = true;
                break;
            }
        }
        if !progressed {
            return None;
        }
    }
    Some(DevPathPlan { edits })
}

/// The blocking-affinity report for a failed respec: for every expanded
/// state, the affinity deficits of the not-yet-addable target constellations
/// (pool + own given), plus the stranding deficits of the states from which
/// no legal removal exists. Union, sorted by deficit.
fn respec_blockers(
    rules: &DevotionRules<'_>,
    nodes: &[(Vec<String>, Vec<DevPathEdit>)],
    to: &[String],
) -> Vec<BlockingAffinity> {
    let mut out: Vec<BlockingAffinity> = Vec::new();
    for (state, _) in nodes {
        let pool = pool_of(rules, state);
        for p in to {
            if state.binary_search(p).is_ok() {
                continue;
            }
            let Some(aff) = rules.affinity.get(p) else {
                continue;
            };
            for k in 0..5 {
                if aff[k].1 > pool[k] + aff[k].0 {
                    out.push(BlockingAffinity {
                        constellation: p.clone(),
                        color: k,
                        required: aff[k].1,
                        available: pool[k] + aff[k].0,
                    });
                }
            }
        }
        for p in state {
            if to.binary_search(p).is_ok() {
                continue;
            }
            let Some(i) = state.iter().position(|x| x == p) else {
                continue;
            };
            let mut rest = state.clone();
            rest.remove(i);
            if rules.legal(&rest) {
                continue;
            }
            // The stranding deficits are exactly the affinity violations of
            // the remaining layout: a removed constellation's granted
            // affinity may no longer support the stars it enabled, and the
            // stranded constellation's own given affinity is already in the
            // reported pool.
            for v in rules.violations(&rest) {
                if let DevotionViolation::AffinityUnmet(path, color, required, available) = v {
                    out.push(BlockingAffinity {
                        constellation: path,
                        color,
                        required,
                        available,
                    });
                }
            }
        }
    }
    // De-dup by (constellation, color) keeping the worst deficit; stable-ish
    // ordering by deficit.
    let mut best: HashMap<(String, usize), BlockingAffinity> = HashMap::new();
    for b in out {
        let entry = best
            .entry((b.constellation.clone(), b.color))
            .or_insert_with(|| b.clone());
        if b.required - b.available > entry.required - entry.available {
            *entry = b;
        }
    }
    let mut all: Vec<BlockingAffinity> = best.into_values().collect();
    all.sort_by(|a, b| {
        (b.required - b.available)
            .partial_cmp(&(a.required - a.available))
            .unwrap()
            .then_with(|| a.constellation.cmp(&b.constellation))
            .then_with(|| a.color.cmp(&b.color))
    });
    all.truncate(20);
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devotions::DEVOTION_POINT_BUDGET;

    type ConstellationMap = HashMap<String, Vec<String>>;
    type AffinityMap = HashMap<String, [(f32, f32); 5]>;

    /// Affinity arrays with a single colored (given, required) pair.
    fn aff(given: (f32, f32)) -> [(f32, f32); 5] {
        let mut a = [(0.0f32, 0.0f32); 5];
        a[0] = given;
        a
    }

    /// The devotions.rs M10 fixture plus a self-supporter and a plain
    /// filler, all with fixed star counts: feeder (1 star, gives Eldritch 1),
    /// strong (8 stars, requires Eldritch 1, gives Eldritch 2), dependent
    /// (2 stars, requires Eldritch 1, gives 0), plain (1 star, no affinity),
    /// and 51 one-point fillers (the M10 search fixture's universe).
    fn fixture_maps() -> (ConstellationMap, AffinityMap) {
        let mut constellations = ConstellationMap::new();
        let mut affinity = AffinityMap::new();
        constellations.insert("feeder".to_string(), vec!["star/f1".to_string()]);
        affinity.insert("feeder".to_string(), aff((1.0, 0.0)));
        constellations.insert(
            "strong".to_string(),
            (0..4).map(|i| format!("star/strong{i}")).collect(),
        );
        affinity.insert("strong".to_string(), aff((2.0, 1.0)));
        constellations.insert(
            "dependent".to_string(),
            vec!["star/d1".to_string(), "star/d2".to_string()],
        );
        affinity.insert("dependent".to_string(), aff((0.0, 1.0)));
        constellations.insert("plain".to_string(), vec!["star/p1".to_string()]);
        affinity.insert("plain".to_string(), [(0.0, 0.0); 5]);
        for i in 0..51 {
            constellations.insert(format!("filler{i:02}"), vec![format!("star/f{i}")]);
        }
        (constellations, affinity)
    }

    fn leak<T>(v: T) -> &'static mut T {
        Box::leak(Box::new(v))
    }

    fn fixture_rules() -> DevotionRules<'static> {
        let (constellations, affinity) = fixture_maps();
        DevotionRules::new(leak(constellations), leak(affinity), leak(HashMap::new()))
    }

    /// Walk a plan's edits through the legality checker: every prefix legal,
    /// ends exactly on the target layout.
    fn walk_plan(rules: &DevotionRules<'_>, plan: &DevPathPlan, from: &[String], to: &[String]) {
        let mut state = canonical(from);
        assert!(rules.legal(&state), "start must be legal");
        for edit in &plan.edits {
            match edit {
                DevPathEdit::Add(p) => {
                    assert!(
                        addable(rules, &state, p),
                        "add {p} must be legal from {state:?}"
                    );
                    let pos = state.binary_search(p).unwrap_err();
                    state.insert(pos, p.clone());
                }
                DevPathEdit::Remove(p) => {
                    assert!(
                        removable(rules, &state, p),
                        "remove {p} must be legal from {state:?}"
                    );
                    let pos = state.binary_search(p).unwrap();
                    state.remove(pos);
                }
            }
            assert!(rules.legal(&state), "every prefix must be legal");
        }
        assert_eq!(
            state,
            canonical(to),
            "the sequence must hit the target exactly"
        );
    }

    #[test]
    fn construction_reaches_the_m10_fixture_layout_from_zero() {
        let rules = fixture_rules();
        let target = [
            "feeder".to_string(),
            "strong".to_string(),
            "dependent".to_string(),
            "plain".to_string(),
        ];
        let order = construct(&rules, &[], &target).expect("fixture layout is constructible");
        // Feeder must come before dependent and strong: nothing else grants
        // Eldritch before the feeder does.
        let feeder_at = order.iter().position(|p| p == "feeder").unwrap();
        let dependent_at = order.iter().position(|p| p == "dependent").unwrap();
        let strong_at = order.iter().position(|p| p == "strong").unwrap();
        assert!(feeder_at < dependent_at && feeder_at < strong_at);
        let plan = DevPathPlan {
            edits: order.into_iter().map(DevPathEdit::Add).collect(),
        };
        walk_plan(&rules, &plan, &[], &target);
    }

    #[test]
    fn construction_reaches_self_supporting_layouts_without_feeders() {
        let rules = fixture_rules();
        // The M10 add/remove search's winning layout: strong self-supports,
        // and 51 one-point fillers need nothing. Budget 4 + 51 = 55.
        let mut target: Vec<String> = (0..51).map(|i| format!("filler{i:02}")).collect();
        target.push("strong".to_string());
        let order = construct(&rules, &[], &target).expect("self-supporting layout constructs");
        assert_eq!(order.len(), 52);
        let plan = DevPathPlan {
            edits: order.into_iter().map(DevPathEdit::Add).collect(),
        };
        walk_plan(&rules, &plan, &[], &target);
    }

    #[test]
    fn construction_never_exceeds_the_point_budget_at_any_prefix() {
        let rules = fixture_rules();
        let mut target: Vec<String> = (0..51).map(|i| format!("filler{i:02}")).collect();
        target.push("strong".to_string());
        let order = construct(&rules, &[], &target).unwrap();
        let mut points = 0u32;
        for p in &order {
            points += rules.constellations[p].len() as u32;
            assert!(points <= DEVOTION_POINT_BUDGET);
        }
        assert_eq!(points, 55);
    }

    #[test]
    fn mutual_dependence_layout_is_unreachable_and_reports_blocking_affinity() {
        let mut constellations = ConstellationMap::new();
        constellations.insert("x".to_string(), vec!["star/x".to_string()]);
        constellations.insert("y".to_string(), vec!["star/y".to_string()]);
        let mut affinity = AffinityMap::new();
        // X needs Eldritch 2 and grants 1; Y needs Eldritch 2 and grants 1.
        // {X, Y} is a legal final layout (pool 2 >= 2 for both) but neither
        // can be completed first: a mutual-dependence stall.
        affinity.insert("x".to_string(), aff((1.0, 2.0)));
        affinity.insert("y".to_string(), aff((1.0, 2.0)));
        let names = HashMap::new();
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        assert!(rules.legal(&["x".to_string(), "y".to_string()]));
        let target = ["x".to_string(), "y".to_string()];
        match construct(&rules, &[], &target) {
            Err(DevPathFailure::Unreachable(blockers)) => {
                assert!(!blockers.is_empty(), "blockers must be reported");
                assert!(blockers.iter().any(|b| {
                    b.constellation == "x"
                        && b.color == 0
                        && b.required == 2.0
                        && b.available == 1.0
                }));
                assert!(blockers.iter().any(|b| {
                    b.constellation == "y"
                        && b.color == 0
                        && b.required == 2.0
                        && b.available == 1.0
                }));
            }
            other => panic!("mutual dependence must be unreachable, got {other:?}"),
        }
        // The same stall blocks the reverse: removing everything is
        // impossible because each removal strands the other.
        let from = target.clone();
        let empty: Vec<String> = Vec::new();
        match respec(&rules, &from, &empty) {
            Err(DevPathFailure::Unreachable(blockers)) => {
                assert!(!blockers.is_empty(), "respec blockers must be reported");
            }
            other => panic!("fully-stuck respec must be unreachable, got {other:?}"),
        }
    }

    #[test]
    fn respec_with_shared_stars_is_minimum_edit_and_hits_target() {
        let rules = fixture_rules();
        // A: feeder + dependent (dependent needs the feeder's Eldritch).
        // B: feeder + strong (strong self-supports; the feeder is obsolete
        // but shared). Minimum edit: exactly 2 moves (drop dependent, add
        // strong); the shared feeder is never touched.
        let from = ["feeder".to_string(), "dependent".to_string()];
        let to = ["feeder".to_string(), "strong".to_string()];
        let plan = respec(&rules, &from, &to).expect("respec succeeds");
        assert_eq!(plan.edits.len(), 2);
        assert!(
            plan.edits
                .iter()
                .all(|e| e != &DevPathEdit::Add("feeder".to_string())
                    && e != &DevPathEdit::Remove("feeder".to_string()))
        );
        walk_plan(&rules, &plan, &from, &to);
    }

    #[test]
    fn respec_does_not_touch_shared_constellations() {
        let rules = fixture_rules();
        let from = [
            "feeder".to_string(),
            "dependent".to_string(),
            "plain".to_string(),
        ];
        let to = [
            "feeder".to_string(),
            "strong".to_string(),
            "plain".to_string(),
        ];
        let plan = respec(&rules, &from, &to).expect("respec succeeds");
        assert_eq!(plan.edits.len(), 2, "shared feeder+plain stay untouched");
        walk_plan(&rules, &plan, &from, &to);
    }

    #[test]
    fn respec_finds_remove_then_add_through_a_crossroads_conflict() {
        let mut constellations = HashMap::new();
        let mut affinity = HashMap::new();
        let mut names = HashMap::new();
        for (p, c, given) in [
            ("cross-a", 0usize, 1.0f32),
            ("cross-b", 0usize, 1.0f32),
            ("cross-c", 1usize, 1.0f32),
        ] {
            constellations.insert(p.to_string(), vec![format!("star/{p}")]);
            let mut a = [(0.0f32, 0.0f32); 5];
            a[c] = (given, 0.0);
            affinity.insert(p.to_string(), a);
            names.insert(p.to_string(), "Crossroads".to_string());
        }
        // dependent needs Eldritch 1, granted only by the Crossroads variants.
        constellations.insert("dependent".to_string(), vec!["star/d1".to_string()]);
        affinity.insert("dependent".to_string(), aff((0.0, 1.0)));
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        // A = {cross-a (Eldritch), dependent}; B = {cross-b (Eldritch),
        // dependent}: the Eldritch crossroads must be swapped, but dependent
        // is stranded the moment cross-a leaves — so dependent must go first.
        let from = ["cross-a".to_string(), "dependent".to_string()];
        let to = ["cross-b".to_string(), "dependent".to_string()];
        assert!(rules.legal(&from) && rules.legal(&to));
        let plan = respec(&rules, &from, &to).expect("respec succeeds");
        assert_eq!(
            plan.edits,
            vec![
                DevPathEdit::Remove("dependent".to_string()),
                DevPathEdit::Remove("cross-a".to_string()),
                DevPathEdit::Add("cross-b".to_string()),
                DevPathEdit::Add("dependent".to_string()),
            ]
        );
        walk_plan(&rules, &plan, &from, &to);
    }

    #[test]
    fn respec_removes_before_adding_when_the_budget_binds() {
        // 55 one-point constellations, budget 55: adding anything requires
        // removing something first. A: a00..a54, B: b00..b54 (disjoint).
        let mut constellations = ConstellationMap::new();
        let mut affinity = AffinityMap::new();
        for i in 0..55 {
            constellations.insert(format!("a{i:02}"), vec![format!("star/a{i}")]);
            constellations.insert(format!("b{i:02}"), vec![format!("star/b{i}")]);
            affinity.insert(format!("a{i:02}"), [(0.0, 0.0); 5]);
            affinity.insert(format!("b{i:02}"), [(0.0, 0.0); 5]);
        }
        let names = HashMap::new();
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        let from: Vec<String> = (0..55).map(|i| format!("a{i:02}")).collect();
        let to: Vec<String> = (0..55).map(|i| format!("b{i:02}")).collect();
        assert!(rules.legal(&from) && rules.legal(&to));
        let plan = respec(&rules, &from, &to).expect("respec succeeds");
        assert_eq!(
            plan.edits.len(),
            110,
            "disjoint 55-point layouts need 55 removes + 55 adds"
        );
        // Every prefix must stay within budget: the search interleaves
        // removals and additions rather than adding first.
        let mut state = canonical(&from);
        for edit in &plan.edits {
            match edit {
                DevPathEdit::Remove(p) => {
                    state.remove(state.binary_search(p).unwrap());
                }
                DevPathEdit::Add(p) => {
                    let pos = state.binary_search(p).unwrap_err();
                    state.insert(pos, p.clone());
                }
            }
            assert!(cost_of(&rules, &state) <= DEVOTION_POINT_BUDGET);
            assert!(rules.legal(&state));
        }
        assert_eq!(state, to);
    }

    #[test]
    fn respec_of_identical_layouts_is_empty() {
        let rules = fixture_rules();
        let layout = ["feeder".to_string(), "dependent".to_string()];
        let plan = respec(&rules, &layout, &layout).unwrap();
        assert!(plan.edits.is_empty());
    }

    #[test]
    fn construct_rejects_an_illegal_target_with_violations() {
        let rules = fixture_rules();
        // dependent alone requires Eldritch 1 with no pool.
        match construct(&rules, &[], &["dependent".to_string()]) {
            Err(DevPathFailure::IllegalTarget(violations)) => {
                assert!(
                    violations
                        .iter()
                        .any(|v| matches!(v, DevotionViolation::AffinityUnmet(..)))
                );
            }
            other => panic!("illegal target must be reported, got {other:?}"),
        }
    }

    #[test]
    fn construct_rejects_an_illegal_start() {
        let rules = fixture_rules();
        match construct(&rules, &["dependent".to_string()], &[]) {
            Err(DevPathFailure::IllegalStart(violations)) => {
                assert!(!violations.is_empty());
            }
            other => panic!("illegal start must be reported, got {other:?}"),
        }
    }

    #[test]
    fn pure_add_from_current_layout_is_found_by_respec() {
        let rules = fixture_rules();
        // Current layout {feeder}; target {feeder, dependent, plain} — pure
        // additions, no removals.
        let from = ["feeder".to_string()];
        let to = [
            "feeder".to_string(),
            "dependent".to_string(),
            "plain".to_string(),
        ];
        let plan = respec(&rules, &from, &to).expect("pure add succeeds");
        assert!(plan.edits.iter().all(|e| matches!(e, DevPathEdit::Add(_))));
        walk_plan(&rules, &plan, &from, &to);
    }

    #[test]
    fn construct_from_partial_layout_reaches_a_larger_target() {
        let rules = fixture_rules();
        let from = ["feeder".to_string()];
        let to = ["feeder".to_string(), "dependent".to_string()];
        let order = construct(&rules, &from, &to).unwrap();
        assert_eq!(order, vec!["dependent".to_string()]);
        let plan = DevPathPlan {
            edits: order.into_iter().map(DevPathEdit::Add).collect(),
        };
        walk_plan(&rules, &plan, &from, &to);
    }
}
