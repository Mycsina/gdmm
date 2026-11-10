pub mod ablation;
pub mod allocator;
pub mod alns;
pub mod archive;
pub mod bench;
pub mod constraint_kernel;
pub mod delta;
pub mod diverse;
pub mod durable_io;
pub mod item_pool;
pub mod journal;
pub mod oracle;
pub mod portfolio;
pub mod search;

#[cfg(test)]
pub(crate) fn real_data_tests_enabled() -> bool {
    std::env::var_os("GDMM_REAL_TEST").is_some()
        || std::env::var_os("NEXTEST_PROFILE").as_deref() == Some(std::ffi::OsStr::new("full"))
}

#[cfg(test)]
mod constrained_quality_tests;
