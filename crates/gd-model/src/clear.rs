//! Clear/AoE score model (M15).
//!
//! Clear is scored as a separate, bounded metric: the fraction of a pack's
//! single-target reference clear rate this build achieves through multi-target
//! mechanics. A build with no area/radius, no extra projectiles, no pierce,
//! and no chain scores 0 by construction; the score is monotone in radius and
//! projectile count, which is what the M15 acceptance fixtures exercise.
//!
//! The model is deliberately coarse (the brief allows and expects that):
//!
//! 1. `expected_targets` — per-cast target count from pack geometry and the
//!    skill's clear mechanics. Pack `size` enemies are assumed uniformly
//!    spread over a disc of `radius` meters; a cast's blast disc covers
//!    `size * r^2 / pack_radius^2` of the pack (minus the primary target).
//!    Pierce and chain add damage-weighted extra targets: pierce `r` passes
//!    a geometric series of damage through (`r/(1-r)` extra targets),
//!    chain sparks hit `sparkMaxNumber - 1` further targets. Projectiles are
//!    independent hits, so the per-projection target count multiplies by the
//!    projectile count (capped at the pack size — hits beyond the pack are
//!    wasted).
//! 2. `placement_utilization` — movement/placement penalty as a multiplicative
//!    uptime factor: ground-targeted projectiles cost 15% (the player aims at
//!    a spot the pack may have left), melee movement archetypes
//!    (leap/spin/wave) cost 30% (repositioning per swing), everything else is
//!    free.
//! 3. `score` — `utilization * (expected_targets - 1) / (pack_size - 1)`:
//!    the multi-target multiplier of the pack clear rate relative to a
//!    single-target reference of the *same build*. Cooldown and damage per
//!    target are inputs to that reference (they cancel in the ratio: the
//!    score measures how many pack members are removed per unit time compared
//!    with hitting one at a time), and are reported alongside for the user.

use crate::damage::TargetProfile;

/// Clear-relevant skill metadata parsed from the skill record (and its buff
/// chain) at load time. All values are the top-level (highest-level) values
/// of the data arrays.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClearMeta {
    /// Effect radius in meters: max of `projectileExplosionRadius`,
    /// `explosionRadius`, and `skillTargetRadius` (0 = no area effect).
    pub radius: f32,
    /// Projectiles per cast: `skillProjectileNumber` + `numProjectiles` +
    /// `projectileFragmentsLaunchNumberMax` (fragment launches).
    pub projectiles: f32,
    /// Chain targets: `sparkMaxNumber` scaled by `sparkChance`/100
    /// (0 = no chain).
    pub chain_targets: f32,
    /// Pierce ratio 0..1: average of `offensivePierceRatioMin`/`Max`
    /// (0 = no pierce).
    pub pierce_ratio: f32,
    /// Ground-targeted-only projectile (`skillProjectileTargetGroundOnly`).
    pub ground_targeted: bool,
    /// Melee movement archetype (leap/spin/wave type names): the player must
    /// reposition per swing.
    pub melee_movement: bool,
}

impl ClearMeta {
    /// Element-wise max merge of the main skill's and its modifiers' clear
    /// metadata (a modifier can add blast radius, projectiles, or chain).
    pub fn merge(self, other: ClearMeta) -> ClearMeta {
        ClearMeta {
            radius: self.radius.max(other.radius),
            projectiles: self.projectiles.max(other.projectiles),
            chain_targets: self.chain_targets.max(other.chain_targets),
            pierce_ratio: self.pierce_ratio.max(other.pierce_ratio),
            ground_targeted: self.ground_targeted || other.ground_targeted,
            melee_movement: self.melee_movement || other.melee_movement,
        }
    }

    /// Does the skill carry any multi-target mechanic at all? The clear score
    /// is zero by construction when this is false (M15 acceptance: nonzero
    /// only for builds with area/projectile/multi-target mechanics).
    pub fn is_multi_target(&self) -> bool {
        self.radius > 0.0
            || self.projectiles > 1.0
            || self.pierce_ratio > 0.0
            || self.chain_targets > 1.0
    }
}

/// The pack a clear-relevant target sits in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pack {
    /// Enemies in the pack.
    pub size: f32,
    /// Radius of the pack's spread disc in meters.
    pub radius: f32,
}

impl Pack {
    pub fn from_target(target: &TargetProfile) -> Pack {
        Pack {
            size: target.pack_size,
            radius: target.pack_radius,
        }
    }
}

/// One computed clear score for one target profile.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClearScore {
    /// Effect radius the model used (meters).
    pub radius: f32,
    /// Projectiles per cast the model used.
    pub projectiles: f32,
    /// Chain targets the model used.
    pub chain_targets: f32,
    /// Pierce ratio the model used.
    pub pierce_ratio: f32,
    /// Placement/movement utilization (0..1).
    pub placement_utilization: f32,
    /// Expected distinct targets hit per cast (1 on single-target profiles).
    pub expected_targets: f32,
    /// The normalized clear score (0..1; 0 for single-target builds).
    pub score: f32,
}

/// The clear model. See the module docs for the exact semantics.
pub fn clear_score(meta: &ClearMeta, pack: &Pack) -> ClearScore {
    let utilization = placement_utilization(meta);
    let expected = expected_targets(meta, pack);
    let score = if meta.is_multi_target() && pack.size > 1.0 {
        utilization * (expected - 1.0) / (pack.size - 1.0)
    } else {
        0.0
    };
    ClearScore {
        radius: meta.radius,
        projectiles: meta.projectiles,
        chain_targets: meta.chain_targets,
        pierce_ratio: meta.pierce_ratio,
        placement_utilization: utilization,
        expected_targets: expected,
        score: score.clamp(0.0, 1.0),
    }
}

/// Expected distinct targets hit per cast, capped by the pack size.
pub fn expected_targets(meta: &ClearMeta, pack: &Pack) -> f32 {
    if pack.size <= 1.0 {
        return 1.0;
    }
    let density = pack.size / (std::f32::consts::PI * pack.radius * pack.radius);
    let blast_area = std::f32::consts::PI * meta.radius * meta.radius;
    // Enemies inside the blast disc other than the primary target.
    let area_extra = (density * blast_area - 1.0).max(0.0);
    // Damage-weighted pierce: each pass carries `r` of the remaining damage,
    // so the total hit count across the line is 1/(1-r) (clamped below the
    // data's all-pierce degenerate case).
    let pierce_extra = if meta.pierce_ratio > 0.0 {
        let r = meta.pierce_ratio.min(0.99);
        r / (1.0 - r)
    } else {
        0.0
    };
    let chain_extra = (meta.chain_targets - 1.0).max(0.0);
    let per_projection = 1.0 + area_extra + pierce_extra + chain_extra;
    (meta.projectiles.max(1.0) * per_projection).min(pack.size)
}

/// Movement/placement penalty: multiplicative uptime discount for the two
/// coarse archetype classes that force repositioning or spot-aiming.
pub fn placement_utilization(meta: &ClearMeta) -> f32 {
    let mut util = 1.0;
    if meta.ground_targeted {
        // Aimed at a spot the pack may have left by impact time.
        util *= 0.85;
    }
    if meta.melee_movement {
        // Repositioning between swings costs engagement time.
        util *= 0.70;
    }
    util
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(size: f32, radius: f32) -> Pack {
        Pack { size, radius }
    }

    fn single_target_meta() -> ClearMeta {
        ClearMeta::default()
    }

    #[test]
    fn single_target_build_scores_zero() {
        // M15 acceptance: nonzero only for builds with area/projectile/
        // multi-target mechanics.
        let meta = single_target_meta();
        let trash = pack(8.0, 6.0);
        let cs = clear_score(&meta, &trash);
        assert_eq!(cs.score, 0.0);
        assert_eq!(cs.expected_targets, 1.0);
        assert!(!meta.is_multi_target());
    }

    #[test]
    fn radius_raises_expected_targets_and_score() {
        let trash = pack(8.0, 6.0);
        let none = clear_score(&ClearMeta::default(), &trash);
        // Pack density: 8 enemies over a 6 m disc. A 3 m blast covers
        // exactly 2 enemies (1 extra), 4.5 m covers 4.5, 6 m covers all 8.
        let r3 = clear_score(
            &ClearMeta {
                radius: 3.0,
                ..Default::default()
            },
            &trash,
        );
        let r45 = clear_score(
            &ClearMeta {
                radius: 4.5,
                ..Default::default()
            },
            &trash,
        );
        let r6 = clear_score(
            &ClearMeta {
                radius: 6.0,
                ..Default::default()
            },
            &trash,
        );
        assert!(r3.expected_targets > none.expected_targets);
        assert!(r45.expected_targets > r3.expected_targets);
        assert!(r6.expected_targets > r45.expected_targets);
        assert!(r3.score > 0.0);
        assert!(r45.score > r3.score);
        assert!(r6.score > r45.score);
        // Full coverage of the pack caps at pack size.
        assert!((r3.expected_targets - 2.0).abs() < 1e-5);
        assert!((r45.expected_targets - 4.5).abs() < 1e-5);
        assert_eq!(r6.expected_targets, 8.0);
        assert_eq!(r6.score, 1.0);
    }

    #[test]
    fn projectile_count_raises_score() {
        let trash = pack(8.0, 6.0);
        let one = clear_score(
            &ClearMeta {
                projectiles: 1.0,
                ..Default::default()
            },
            &trash,
        );
        let three = clear_score(
            &ClearMeta {
                projectiles: 3.0,
                ..Default::default()
            },
            &trash,
        );
        assert_eq!(one.score, 0.0);
        assert_eq!(three.expected_targets, 3.0);
        assert!(three.score > one.score);
    }

    #[test]
    fn chain_and_pierce_raise_expected_targets() {
        let trash = pack(8.0, 6.0);
        let chain = ClearMeta {
            chain_targets: 4.0,
            ..Default::default()
        };
        let pierce = ClearMeta {
            pierce_ratio: 0.5,
            ..Default::default()
        };
        let both = chain.merge(pierce);
        assert_eq!(clear_score(&chain, &trash).expected_targets, 4.0);
        assert_eq!(clear_score(&pierce, &trash).expected_targets, 2.0);
        assert_eq!(clear_score(&both, &trash).expected_targets, 5.0);
        assert!(clear_score(&both, &trash).score > clear_score(&chain, &trash).score);
    }

    #[test]
    fn expected_targets_cap_at_pack_size() {
        let trash = pack(4.0, 4.0);
        let huge = ClearMeta {
            radius: 10.0,
            projectiles: 3.0,
            ..Default::default()
        };
        assert_eq!(clear_score(&huge, &trash).expected_targets, 4.0);
    }

    #[test]
    fn ground_targeted_and_melee_movement_discount_utilization() {
        let trash = pack(8.0, 6.0);
        let ground = ClearMeta {
            radius: 4.0,
            ground_targeted: true,
            ..Default::default()
        };
        let melee = ClearMeta {
            radius: 4.0,
            melee_movement: true,
            ..Default::default()
        };
        let free = ClearMeta {
            radius: 4.0,
            ..Default::default()
        };
        let cg = clear_score(&ground, &trash);
        let cm = clear_score(&melee, &trash);
        let cf = clear_score(&free, &trash);
        assert!((cg.placement_utilization - 0.85).abs() < 1e-6);
        assert!((cm.placement_utilization - 0.70).abs() < 1e-6);
        assert_eq!(cf.placement_utilization, 1.0);
        assert!(cg.score < cf.score);
        assert!(cm.score < cf.score);
    }

    #[test]
    fn single_target_pack_profile_scores_zero() {
        // A profile with pack_size 1 (every boss profile) has no clear score.
        let cs = clear_score(
            &ClearMeta {
                radius: 4.5,
                ..Default::default()
            },
            &pack(1.0, 6.0),
        );
        assert_eq!(cs.score, 0.0);
        assert_eq!(cs.expected_targets, 1.0);
    }

    #[test]
    fn merge_takes_element_max() {
        let a = ClearMeta {
            radius: 3.0,
            projectiles: 2.0,
            chain_targets: 0.0,
            ..Default::default()
        };
        let b = ClearMeta {
            radius: 1.0,
            projectiles: 1.0,
            chain_targets: 4.0,
            ..Default::default()
        };
        let m = a.merge(b);
        assert_eq!(m.radius, 3.0);
        assert_eq!(m.projectiles, 2.0);
        assert_eq!(m.chain_targets, 4.0);
    }
}
