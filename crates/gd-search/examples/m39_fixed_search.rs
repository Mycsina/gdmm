//! Evidence-only runner of the existing telemetry identity test's search workload.
use gd_search::{alns::SearchMode, bench::library, search::SearchEngine};
use std::time::{Duration, Instant};

fn main() {
    let instance = library()
        .into_iter()
        .find(|instance| instance.name == "restricted-r7-conversion")
        .expect("existing R7 fixture");
    let items = &instance
        .synthetic
        .as_ref()
        .expect("synthetic fixture")
        .items;
    let mut config = instance.search_config(Duration::from_secs(30), 37, false);
    config.search_mode = SearchMode::Alns;
    let budget: u64 = std::env::var("M39_EVALS")
        .unwrap_or_else(|_| "128".into())
        .parse()
        .expect("integer budget");
    config.budget_evals = Some(budget);
    let mut engine = SearchEngine::new(instance.evaluator(), config);
    let telemetry = std::env::args().any(|arg| arg == "--telemetry");
    if telemetry {
        engine.enable_telemetry();
    }
    println!(
        "before_run telemetry={telemetry} configured_budget={budget} engine_evals={}",
        engine.evals_used()
    );
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("one search worker");
    let start = Instant::now();
    let outcome = pool.install(|| engine.run(items));
    let elapsed = start.elapsed();
    let stats = outcome.alns_stats.as_ref().expect("ALNS stats");
    println!(
        "after_run engine_evals={} outcome_evals={} rejection={:?}",
        engine.evals_used(),
        outcome.evals,
        outcome.rejection
    );
    println!(
        "fixture={} seed=37 budget_evals={budget} workers=1",
        instance.name
    );
    println!(
        "evals={} iterations={} candidates={} accepted={} rejected={} restarts={} feasible_restarts={} init_started={} init_completed={} cache_hits={}",
        outcome.evals,
        stats.iterations,
        stats.candidates_generated,
        stats.accepted,
        stats.rejected,
        stats.restarts,
        outcome.feasible_restarts,
        stats.initializations_started,
        stats.initializations_completed,
        outcome.cache_hits
    );
    println!("work={:?}", outcome.work);
    println!("cache={:?}", outcome.cache_stats);
    println!("gates={:?}", engine.restart_gate_rejections());
    for (rank, build, result) in &outcome.builds {
        println!(
            "build rank_bits={} hash={} result={result:?}",
            rank.to_bits(),
            engine.ev.build_hash(build)
        );
    }
    for entry in &outcome.archive {
        println!("archive hash={} point={:?}", entry.hash, entry.point);
    }
    println!("provenance={:?}", outcome.candidate_provenance);
    println!("search_seconds={:.9}", elapsed.as_secs_f64());
}
