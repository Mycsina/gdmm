pub mod ablation;
pub mod allocator;
pub mod alns;
pub mod archive;
pub mod bench;
pub mod constraint_kernel;
pub mod delta;
pub mod diverse;
pub mod durable_io;
mod evaluation_cache;
pub mod item_pool;
pub mod journal;
pub mod oracle;
pub mod parallel;
mod persistent_evaluation;
pub use persistent_evaluation::flush as flush_evaluation_cache;
pub use persistent_evaluation::warm as warm_evaluation_cache;
pub mod portfolio;
pub mod search;

#[cfg(test)]
pub(crate) fn real_data_tests_enabled() -> bool {
    std::env::var_os("GDMM_REAL_TEST").is_some()
        || std::env::var_os("NEXTEST_PROFILE").as_deref() == Some(std::ffi::OsStr::new("full"))
}

#[cfg(test)]
mod constrained_quality_tests;
