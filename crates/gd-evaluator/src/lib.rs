//! Build evaluation: the `Evaluator` + DPS pipeline, damage ledger, quality
//! scoring, eval cache, delta analysis, build hashing, and ensemble scoring.

pub mod build;
pub mod cache;
pub mod confidence;
pub mod delta;
pub mod ensemble;
pub mod gearbonus;
pub mod hashes;
pub mod ledger;
pub mod proccredit;
pub mod procstream;
pub mod quality;
