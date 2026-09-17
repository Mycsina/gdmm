use gd_evaluator::hashes::{PathLookup, devotions_components_with, path_value_with};
use gd_model::build_spec::DevotionSet;
use std::collections::HashMap;

// Independent reference for the occurrence-tag contract.
// Recomputes every devotion-signature input directly from the build spec
// and compares component values and the 64-bit hash with the evaluator.
fn reference(lookup: PathLookup<'_>, devotions: &DevotionSet) -> Vec<u64> {
    let paths: Vec<&str> = if !devotions.stars.is_empty() {
        devotions.stars.iter().map(String::as_str).collect()
    } else {
        devotions
            .constellations
            .iter()
            .map(String::as_str)
            .collect()
    };
    let mut entries: Vec<u64> = paths.iter().map(|p| path_value_with(lookup, p)).collect();
    entries.sort_unstable();
    let mut occurrences = HashMap::<u64, u64>::new();
    let mut out = Vec::with_capacity(entries.len());
    for value in entries {
        let occurrence = occurrences.entry(value).or_insert(0);
        out.push(value ^ *occurrence);
        *occurrence += 1;
    }
    out
}

fn fixture(count: usize, distinct: usize, stars: bool) -> DevotionSet {
    let paths = (0..count)
        .map(|i| format!("records/skills/devotion/star_{:03}.dbr", i % distinct))
        .collect();
    if stars {
        DevotionSet {
            stars: paths,
            constellations: vec!["ignored/constellation.dbr".into()],
            ..Default::default()
        }
    } else {
        DevotionSet {
            stars: Vec::new(),
            constellations: paths,
            ..Default::default()
        }
    }
}

#[test]
fn devotion_signature_matches_reference() {
    let empty = DevotionSet::default();
    assert_eq!(
        devotions_components_with(None, &empty),
        reference(None, &empty)
    );
    for count in [1, 2, 8, 55, 128] {
        for distinct in [1, 3, 55, 128] {
            for stars in [false, true] {
                let mut build = fixture(count, distinct, stars);
                // Include zero and collisions: occurrence tags group path values,
                // not strings. Missing entries exercise the lookup fallback.
                let lookup: HashMap<String, u64> = (0..distinct / 2 + 1)
                    .map(|i| {
                        (
                            format!("records/skills/devotion/star_{i:03}.dbr"),
                            (i % 3) as u64,
                        )
                    })
                    .collect();
                for memo in [None, Some(&lookup)] {
                    let expected = reference(memo, &build);
                    assert_eq!(devotions_components_with(memo, &build), expected);
                    build.stars.reverse();
                    build.constellations.reverse();
                    assert_eq!(devotions_components_with(memo, &build), expected);
                }
            }
        }
    }
}

#[test]
#[ignore = "manual release microbenchmark; run without competing workloads"]
fn devotion_signature_benchmark() {
    use std::hint::black_box;
    use std::time::Instant;

    // Fixed mixed corpus: small constellation selections, full star selections,
    // and duplicates. Construction and lookup preparation are outside timing.
    let cases = [
        fixture(8, 8, false),
        fixture(55, 55, true),
        fixture(55, 12, true),
    ];
    let lookup: HashMap<String, u64> = cases
        .iter()
        .flat_map(|d| d.stars.iter().chain(&d.constellations))
        .map(|p| (p.clone(), path_value_with(None, p)))
        .collect();
    let run = |f: fn(PathLookup<'_>, &DevotionSet) -> Vec<u64>| {
        let start = Instant::now();
        for _ in 0..20_000 {
            for case in &cases {
                black_box(f(black_box(Some(&lookup)), black_box(case)));
            }
        }
        start.elapsed().as_nanos() as f64 / 60_000.0
    };
    run(reference);
    run(devotions_components_with);
    let mut old = Vec::new();
    let mut current = Vec::new();
    for sample in 0..9 {
        let (a, b) = if sample % 2 == 0 {
            (run(reference), run(devotions_components_with))
        } else {
            let b = run(devotions_components_with);
            (run(reference), b)
        };
        println!("sample={sample} reference_ns={a:.1} production_ns={b:.1}");
        old.push(a);
        current.push(b);
    }
    old.sort_by(f64::total_cmp);
    current.sort_by(f64::total_cmp);
    println!(
        "devotion-signature-v1 median reference_ns={:.1} production_ns={:.1} speedup={:.3}",
        old[4],
        current[4],
        old[4] / current[4]
    );
}
