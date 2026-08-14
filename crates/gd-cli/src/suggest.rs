//! Close-match suggestions for failed name lookups: rank a candidate
//! vocabulary against a query (case-insensitive) and return the closest
//! few names. Exact prefix matches rank first, then substring matches
//! ordered by match position, then candidates sharing most of the query's
//! prefix, then candidates within a small edit distance. Used by the
//! CLI's "did you mean" error tails.

use std::collections::HashSet;

/// Return up to `limit` distinct candidates closest to `query`, all
/// comparisons case-insensitive: exact prefix matches first, then substring
/// matches ordered by match position, then candidates sharing at least half
/// the query's prefix (longest first), then candidates within a small edit
/// distance (ordered by distance, then by length, then alphabetically).
/// Exact matches and empty candidates are excluded.
pub fn closest<'a>(
    query: &str,
    candidates: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> Vec<String> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, usize, usize, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for cand in candidates {
        let cand = cand.trim();
        if cand.is_empty() {
            continue;
        }
        let lower = cand.to_ascii_lowercase();
        if lower == q {
            continue;
        }
        let rank = if lower.starts_with(&q) {
            (0u8, 0, lower.len())
        } else if let Some(pos) = lower.find(&q) {
            (1u8, pos, lower.len())
        } else if let Some(tail) = common_prefix(&q, &lower) {
            (2u8, q.len() - tail, lower.len())
        } else if let Some(dist) = close_distance(&q, &lower) {
            (3u8, dist, lower.len())
        } else {
            continue;
        };
        if !seen.insert(lower) {
            continue;
        }
        scored.push((rank.0, rank.1, rank.2, cand.to_string()));
    }
    scored.sort();
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, _, name)| name).collect()
}

/// The "did you mean" tail of a one-line error message, or an empty string
/// when nothing is close enough.
pub fn suffix<'a>(
    query: &str,
    candidates: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> String {
    let names = closest(query, candidates, limit);
    if names.is_empty() {
        String::new()
    } else {
        format!(" \u{2014} did you mean: {}?", names.join(", "))
    }
}

/// The shared character prefix length when it is at least half the query
/// (and at least three characters): a strong sign the candidate is the
/// query's family even when neither is a prefix of the other.
fn common_prefix(query: &str, candidate: &str) -> Option<usize> {
    let prefix = query
        .chars()
        .zip(candidate.chars())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix >= query.len().div_ceil(2).max(3)).then_some(prefix)
}

/// Levenshtein distance when it is small enough to be a plausible typo,
/// `None` otherwise. A candidate is plausible only when its length is
/// within a third of the longer string's length and the distance is at
/// most a third of the longer length (at least one).
fn close_distance(query: &str, candidate: &str) -> Option<usize> {
    let longer = query.len().max(candidate.len());
    let max = (longer.div_ceil(3)).max(1);
    if candidate.len().abs_diff(query.len()) > max {
        return None;
    }
    let a: Vec<char> = query.chars().collect();
    let b: Vec<char> = candidate.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    (prev[b.len()] <= max).then_some(prev[b.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_matches_beat_substring_matches() {
        let names = closest("gren", ["mirror of gren", "grenado", "grenadier"], 5);
        assert_eq!(names, ["grenado", "grenadier", "mirror of gren"]);
    }

    #[test]
    fn substring_matches_beat_shared_prefix_matches() {
        let names = closest(
            "salvo",
            ["barrelsmith's salvo", "salvage", "seal of blades"],
            5,
        );
        assert_eq!(names, ["barrelsmith's salvo", "salvage"]);
    }

    #[test]
    fn shared_prefix_orders_by_tail_then_length() {
        let names = closest("grenedo", ["grenado1", "grened", "grenados"], 5);
        assert_eq!(names, ["grened", "grenado1", "grenados"]);
    }

    #[test]
    fn edit_distance_orders_by_distance_then_length() {
        let names = closest("grenedo", ["granada", "granado"], 5);
        assert_eq!(names, ["granado", "granada"]);
    }

    #[test]
    fn matching_is_case_insensitive() {
        let names = closest("GRENEDO", ["Grenado1", "CanisterBomb1"], 5);
        assert_eq!(names[0], "Grenado1");
    }

    #[test]
    fn exact_matches_and_duplicates_are_excluded() {
        let names = closest("grenado", ["Grenado", "GRENADO", "grenado1"], 5);
        assert_eq!(names, ["grenado1"]);
    }

    #[test]
    fn empty_query_returns_nothing() {
        assert!(closest("", ["grenado"], 5).is_empty());
        assert!(closest("  ", ["grenado"], 5).is_empty());
    }

    #[test]
    fn far_candidates_are_dropped() {
        assert!(closest("grenedo", ["fireball"], 5).is_empty());
    }

    #[test]
    fn suffix_formats_one_line_with_an_em_dash() {
        let s = suffix("grenedo", ["grened", "grenado1"], 5);
        assert_eq!(s, " \u{2014} did you mean: grened, grenado1?");
        assert!(!s.contains('\n'));
        assert!(suffix("zzz", ["grenado"], 5).is_empty());
    }
}
