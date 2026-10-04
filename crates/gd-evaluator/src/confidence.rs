//! A3: mechanics confidence metadata.
//!
//! A small ordinal classification of how trustworthy an evaluation
//! component is. This is NOT a probabilistic uncertainty framework:
//! every component carries exactly one level, and a candidate reports
//! an absolute confidence plus a baseline-relative confidence.
//!
//! The acceptance rule: a candidate that depends on
//! an approximate or unsupported mechanic cannot masquerade as equally
//! validated. [`ConfidenceReport::absolute`] is the worst level over
//! all components, so a candidate can never be more trustworthy than
//! its weakest mechanism.
//!
//! The baseline-relative confidence implements the cancel-out
//! semantics: a term that is identical in the baseline and the
//! candidate cancels in a relative comparison, so it must not drag the
//! relative confidence down. An imperfect absolute DPS multiplier with
//! a devotion-only delta is the canonical example: the imperfect term
//! cancels and the delta can still be highly reliable.

/// How trustworthy one evaluation component is.
///
/// The order is strict: `CaptureValidated` is the most trustworthy and
/// `Unsupported` the least. The variant declaration order is the
/// ascending order of the spec, so the derived `Ord` is the mandated
/// ordering and `min` over a set of levels is "the worst level".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    /// Not modeled. The effect is unknown or zeroed by policy.
    Unsupported,
    /// Modeled with known error: a fitted or simplified term, an
    /// estimated stream, or a documented residual.
    Approximate,
    /// Modeled with the established rules, with structural assumptions
    /// (expectation-based resets, stream-averaged energy) that are
    /// documented but not known to introduce error.
    Modeled,
    /// Derived from the game rules, with the behavior established by
    /// record/tooltip tests; no in-game capture pins this exact term.
    RuleValidated,
    /// Pinned by external capture or direct observation (for example
    /// the 160,642 sheet-DPS anchor or the Ulzuin charge breakpoints).
    CaptureValidated,
}

impl Confidence {
    /// Machine-stable short label (the report and CLI use it).
    pub fn label(self) -> &'static str {
        match self {
            Self::CaptureValidated => "capture-validated",
            Self::RuleValidated => "rule-validated",
            Self::Modeled => "modeled",
            Self::Approximate => "approximate",
            Self::Unsupported => "unsupported",
        }
    }

    /// Hard blocker: a candidate that depends on an unsupported
    /// mechanic cannot rank as trustworthy.
    pub fn is_blocking(self) -> bool {
        self == Self::Unsupported
    }

    /// Must be visibly flagged everywhere: approximate or worse.
    pub fn is_flagged(self) -> bool {
        self <= Self::Approximate
    }

    /// The worst (minimum) level over the given components; `None`
    /// when there are no components.
    ///
    /// This is the component-confidence combinator: combine two
    /// component levels by taking the worst of the two, because a
    /// claim is only as strong as its weakest mechanism.
    pub fn worst_of<'a>(
        components: impl IntoIterator<Item = &'a ComponentConfidence>,
    ) -> Option<Self> {
        components.into_iter().map(|c| c.confidence).min()
    }
}

/// How much a mechanism matters to the candidate's claim. Higher is
/// more important for the flagging policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Relevance {
    /// Drives the headline claim (the reported DPS or survival delta).
    Headline,
    /// Contributes materially, but is not the headline claim.
    Supporting,
    /// Present in the build, but negligible for the claim.
    Minor,
}

impl Relevance {
    pub fn label(self) -> &'static str {
        match self {
            Self::Headline => "headline",
            Self::Supporting => "supporting",
            Self::Minor => "minor",
        }
    }
}

/// One classified evaluation component: a record, the mechanic it
/// exercises, how relevant the mechanism is to the claim, and the
/// confidence level with the reason for it.
///
/// `cancels_in_relative` marks a term that is identical between the
/// baseline and the candidate, so it cancels in a relative comparison
/// and must not drag the relative confidence down. The term stays in
/// the report for transparency; only the relative computation ignores
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentConfidence {
    /// Record path or name (item, skill, devotion, target, ...).
    pub record: String,
    /// The mechanic name, for example "cooldown charges" or "pet
    /// summon uptime".
    pub mechanic: String,
    /// Expected relevance of this mechanism to the claim.
    pub relevance: Relevance,
    /// Why the level is what it is.
    pub reason: String,
    /// The confidence level.
    pub confidence: Confidence,
    /// True when the term is shared verbatim by the baseline and the
    /// candidate and therefore cancels in a relative comparison.
    pub cancels_in_relative: bool,
}

impl ComponentConfidence {
    pub fn new(
        record: impl Into<String>,
        mechanic: impl Into<String>,
        relevance: Relevance,
        confidence: Confidence,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            record: record.into(),
            mechanic: mechanic.into(),
            relevance,
            reason: reason.into(),
            confidence,
            cancels_in_relative: false,
        }
    }

    /// Mark this term as cancelling in a relative comparison.
    pub fn cancels(mut self) -> Self {
        self.cancels_in_relative = true;
        self
    }
}

/// The confidence view of one candidate.
///
/// - `absolute` is the worst level over ALL components: a candidate
///   cannot be more trustworthy than its weakest mechanism.
/// - `relative` (relative to the baseline) is the worst level over the
///   components that do NOT cancel in the baseline comparison. A term
///   identical in baseline and candidate (for example an imperfect
///   absolute DPS multiplier under a devotion-only delta) cancels and
///   does not drag the delta down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfidenceReport {
    components: Vec<ComponentConfidence>,
    absolute: Confidence,
    relative: Confidence,
}

impl ConfidenceReport {
    /// Build a report from classified components.
    ///
    /// An empty component list is deliberately NOT capture-validated:
    /// nothing classified means nothing is known, so the report is
    /// `Unsupported` both absolutely and relatively. Nothing is ever
    /// silently equal to validated.
    pub fn new(components: Vec<ComponentConfidence>) -> Self {
        let absolute = Confidence::worst_of(&components).unwrap_or(Confidence::Unsupported);
        let relative = relative_confidence(&components);
        Self {
            components,
            absolute,
            relative,
        }
    }

    pub fn components(&self) -> &[ComponentConfidence] {
        &self.components
    }

    /// The candidate's absolute confidence: the worst level over every
    /// classified component.
    pub fn absolute(&self) -> Confidence {
        self.absolute
    }

    /// The candidate's baseline-relative confidence: the worst level
    /// over the components that do not cancel in the baseline
    /// comparison. Every component cancelling yields
    /// `CaptureValidated`; an empty report stays `Unsupported`.
    pub fn relative(&self) -> Confidence {
        self.relative
    }

    /// Add one component and re-derive both confidences.
    pub fn push(&mut self, component: ComponentConfidence) {
        self.components.push(component);
        self.recompute();
    }

    /// Merge components (for example a base-build report with a
    /// rotation report) and re-derive both confidences.
    pub fn extend(&mut self, more: impl IntoIterator<Item = ComponentConfidence>) {
        self.components.extend(more);
        self.recompute();
    }

    fn recompute(&mut self) {
        self.absolute = Confidence::worst_of(&self.components).unwrap_or(Confidence::Unsupported);
        self.relative = relative_confidence(&self.components);
    }

    /// The components that must be visibly flagged: approximate or
    /// unsupported.
    pub fn flagged(&self) -> impl Iterator<Item = &ComponentConfidence> {
        self.components.iter().filter(|c| c.confidence.is_flagged())
    }

    /// The default policy verdicts.
    ///
    /// - An unsupported mechanism is a hard blocker: the candidate
    ///   cannot rank as trustworthy.
    /// - An approximate mechanism is visibly flagged.
    /// - A report with no classified components is flagged: nothing is
    ///   silently validated.
    pub fn policy_flags(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in self.flagged() {
            let tag = if c.confidence.is_blocking() {
                "BLOCKED: depends on an unsupported mechanism"
            } else {
                "FLAGGED: depends on an approximate mechanism"
            };
            out.push(format!(
                "{tag} — {} ({} relevance): {}",
                c.mechanic,
                c.relevance.label(),
                c.reason
            ));
        }
        if self.components.is_empty() {
            out.push(
                "FLAGGED: no confidence components classified; nothing is silently validated"
                    .to_string(),
            );
        }
        out
    }

    /// The full formatted confidence block, ready for the explain
    /// path. Lists every approximate/unsupported mechanism as
    /// `record | mechanic | expected relevance | reason`.
    pub fn render(&self) -> String {
        let mut out = format!(
            "confidence: absolute {} / relative {}\n",
            self.absolute.label(),
            self.relative.label()
        );
        let flagged: Vec<_> = self.flagged().collect();
        if flagged.is_empty() {
            if self.components.is_empty() {
                out.push_str("  no mechanisms classified — nothing is validated\n");
            } else {
                out.push_str("  no approximate or unsupported mechanisms\n");
            }
        } else {
            out.push_str(
                "  approximate/unsupported mechanisms \
                 (record | mechanic | expected relevance | reason):\n",
            );
            for c in flagged {
                out.push_str(&format!(
                    "    {} | {} | {} | {}\n",
                    c.record,
                    c.mechanic,
                    c.relevance.label(),
                    c.reason
                ));
            }
        }
        out
    }
}

/// The baseline-relative confidence: the worst level over the
/// non-cancelling components. When every component cancels, the
/// relative comparison is fully trustworthy (`CaptureValidated`);
/// when there are no components at all, nothing is known
/// (`Unsupported`).
fn relative_confidence(components: &[ComponentConfidence]) -> Confidence {
    match Confidence::worst_of(components.iter().filter(|c| !c.cancels_in_relative)) {
        Some(worst) => worst,
        None if components.is_empty() => Confidence::Unsupported,
        None => Confidence::CaptureValidated,
    }
}

/// The extension point for classification: every major evaluation
/// component (build result, damage ledger, constraint report, rotation
/// report, ensemble scores, ...) implements this to expose its
/// classified mechanisms.
pub trait ConfidenceSource {
    fn confidence_components(&self) -> Vec<ComponentConfidence>;

    fn confidence_report(&self) -> ConfidenceReport {
        ConfidenceReport::new(self.confidence_components())
    }
}

/// The expected relevance of a granted skill from its A1 relevance tags
/// (a comma-separated stream list such as "damage, buff" or "rr/debuff").
/// Damage tags are headline (the skill contributes to the reported DPS);
/// debuff/healing/defensive tags are supporting; plain buff/utility/stats
/// tags are minor.
pub fn relevance_from_grant_tags(tags: &str) -> Relevance {
    if tags.split(',').any(|t| t.trim() == "damage") {
        Relevance::Headline
    } else if tags
        .split(',')
        .any(|t| matches!(t.trim(), "rr/debuff" | "healing" | "defensive"))
    {
        Relevance::Supporting
    } else {
        Relevance::Minor
    }
}

/// The main skill of the build, resolved like the report's main skill.
fn main_skill<'a>(
    ev: &'a crate::build::Evaluator<'a>,
    main_skill: Option<&str>,
) -> Option<&'a gd_model::skills::Skill> {
    main_skill.and_then(|p| ev.find_action_skill(p))
}

/// Every authored chance-gated modifier source this build's
/// evaluation routes into the typed additive percent pool, as
/// `(record path, detail)` pairs. Mirrors `player_wide_skill_bonus` (stars,
/// permanent sheet skills + their buff payloads, granted toggles/passives)
/// plus the main skill chain's own tree modifiers (Savagery's transmuter).

fn chance_gated_carriers_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator<'_>,
) -> Vec<(String, String)> {
    let build = prepared.build();
    let mut out: Vec<(String, String)> = Vec::new();
    if ev.refs.chance_routes.is_empty() {
        return out;
    }
    let mut check = |path: &str, slice: &[gd_model::vocab::SparseStat]| {
        let routing = ev.bonus_routing(slice);
        if routing.is_empty() {
            return;
        }
        let mut types: Vec<String> = Vec::new();
        for (_, tt, _) in &routing.routed {
            for &t in tt {
                types.push(gd_model::damage::type_name(t).to_string());
            }
        }
        types.dedup();
        out.push((path.to_string(), format!("({})", types.join(", "))));
    };
    // Devotion stars, both layout representations.
    let mut stars: Vec<&str> = build.devotions.stars.iter().map(String::as_str).collect();
    for c in &build.devotions.constellations {
        if let Some(ss) = ev.constellations.get(c) {
            stars.extend(ss.iter().map(String::as_str));
        }
    }
    for star in &stars {
        if star.ends_with("_skill.dbr") {
            continue;
        }
        if let Some(stats) = ev.star_stats.get(*star) {
            check(star, stats);
        }
    }
    // Permanent sheet skills (toggles/passives) and their buff payloads.
    // The active-exclusive rule mirrors the fold and the player-wide scan:
    // a learned-but-inactive exclusive carries no live stats.
    let active_exclusive = ev.active_exclusive_path(build);
    for skill in ev.trees.iter().flat_map(|t| &t.skills) {
        let Some(&pts) = build.skills.points.get(&skill.path) else {
            continue;
        };
        if pts == 0 || !crate::build::Evaluator::is_permanent_sheet_skill(skill) {
            continue;
        }
        if skill.exclusive && active_exclusive != Some(skill.path.as_str()) {
            continue;
        }
        let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
        check(&skill.path.clone(), ev.skill_at(skill, level));
        for (field, target) in &skill.links {
            if field == "buffSkillName"
                && let Some(buff) = ev.find_skill(target)
            {
                let buff_level = (level + prepared.skill_bonus(target)).min(buff.ultimate);
                check(target, ev.skill_at(buff, buff_level));
            }
        }
    }
    // Granted toggles/passives.
    for grant in ev.resolved_grants(build) {
        if !grant.class.folds_into_base() {
            continue;
        }
        let Some(skill) = ev.items.grants.skill(&grant.skill) else {
            continue;
        };
        let idx = (grant.level as usize)
            .saturating_sub(1)
            .min(skill.level_stats.len().saturating_sub(1));
        if let Some(stats) = skill.level_stats.get(idx) {
            check(&grant.skill.clone(), stats);
        }
    }
    out
}

/// The chance-gated carriers on the main skill's own chain: the skill and each
/// allocated tree modifier at their effective levels.

fn main_chain_carriers_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator<'_>,

    skill: &gd_model::skills::Skill,
) -> Vec<(String, String)> {
    let build = prepared.build();
    let mut out = Vec::new();
    let mut check = |path: &str, slice: &[gd_model::vocab::SparseStat]| {
        let routing = ev.bonus_routing(slice);
        if routing.is_empty() {
            return;
        }
        let mut types: Vec<String> = Vec::new();
        for (_, tt, _) in &routing.routed {
            for &t in tt {
                types.push(gd_model::damage::type_name(t).to_string());
            }
        }
        types.dedup();
        out.push((path.to_string(), format!("({})", types.join(", "))));
    };
    // The chain's effective levels mirror `collect_skill_inputs` (points +
    // gear bonus, capped at ultimate), so a carrier gated only outside the
    // evaluated level is not flagged.
    let skill_pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
    let skill_level = (skill_pts + prepared.skill_bonus(&skill.path))
        .min(skill.ultimate)
        .max(1);
    check(&skill.path.clone(), ev.skill_at(skill, skill_level));
    for mod_path in &skill.modifiers {
        let pts = build.skills.points.get(mod_path).copied().unwrap_or(0);
        if pts == 0 && prepared.skill_bonus(mod_path) == 0 {
            continue;
        }
        let Some(m) = ev.find_skill(mod_path) else {
            continue;
        };
        let level = (pts + prepared.skill_bonus(mod_path))
            .min(m.ultimate)
            .max(1);
        check(mod_path, ev.skill_at(m, level));
    }
    out
}

const COMBO_CHARGE_FIELDS: [&str; 2] = ["skillComboChargeLevel", "skillComboChargeDuration"];

/// Return the authored combo-charge fields that are non-zero at one
/// effective skill level.
fn combo_charge_fields_at_level(
    ev: &crate::build::Evaluator<'_>,
    skill: &gd_model::skills::Skill,
    level: u8,
) -> Vec<&'static str> {
    combo_charge_fields_in_stats(ev.vocab, ev.skill_at(skill, level))
}

fn combo_charge_fields_in_stats(
    vocab: &gd_model::vocab::StatVocab,
    stats: &[gd_model::vocab::SparseStat],
) -> Vec<&'static str> {
    COMBO_CHARGE_FIELDS
        .into_iter()
        .filter(|field| {
            vocab
                .get(field)
                .is_some_and(|idx| stats.iter().any(|(i, value)| *i == idx && *value != 0.0))
        })
        .collect()
}

/// Find allocated active skills and their allocated modifiers that carry
/// combo-charge metadata at the level folded by the evaluator.

fn active_combo_charge_sources_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator<'_>,

    main_skill_path: Option<&str>,
) -> Vec<(String, u8, Vec<&'static str>, Relevance)> {
    let build = prepared.build();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let active_exclusive = ev.active_exclusive_path(build);
    for skill in ev.trees.iter().flat_map(|tree| &tree.skills) {
        let points = build.skills.points.get(&skill.path).copied().unwrap_or(0);
        if points == 0
            || !gd_model::skills::button_class(skill).is_button()
            || (skill.exclusive && active_exclusive != Some(skill.path.as_str()))
        {
            continue;
        }
        let level = (points + prepared.skill_bonus(&skill.path))
            .min(skill.ultimate)
            .max(1);
        let relevance = if main_skill_path == Some(skill.path.as_str()) {
            Relevance::Headline
        } else {
            Relevance::Supporting
        };
        let fields = combo_charge_fields_at_level(ev, skill, level);
        if !fields.is_empty() && seen.insert(skill.path.clone()) {
            out.push((skill.path.clone(), level, fields, relevance));
        }
        for modifier_path in &skill.modifiers {
            let modifier_points = build.skills.points.get(modifier_path).copied().unwrap_or(0);
            if modifier_points == 0 {
                continue;
            }
            let Some(modifier) = ev.find_skill(modifier_path) else {
                continue;
            };
            let level = (modifier_points + prepared.skill_bonus(modifier_path))
                .min(modifier.ultimate)
                .max(1);
            let fields = combo_charge_fields_at_level(ev, modifier, level);
            if fields.is_empty() || !seen.insert(modifier.path.clone()) {
                continue;
            }
            let relevance = if main_skill_path == Some(skill.path.as_str()) {
                Relevance::Headline
            } else {
                Relevance::Supporting
            };
            out.push((modifier.path.clone(), level, fields, relevance));
        }
    }
    out
}

fn combo_generator_caps_are_resolved_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator<'_>,
) -> bool {
    let build = prepared.build();
    let mut caps = std::collections::HashSet::new();
    for skill in ev.trees.iter().flat_map(|tree| &tree.skills) {
        let points = build.skills.points.get(&skill.path).copied().unwrap_or(0);
        if points == 0
            || !(skill.type_name.starts_with("Skill_WeaponPool")
                || skill.type_name.starts_with("Skill_WPAttack"))
        {
            continue;
        }
        let level = (points + prepared.skill_bonus(&skill.path))
            .min(skill.ultimate)
            .max(1);
        let cap = ev.combo_generator_cap_prepared(prepared, skill, level);
        if cap > 0 {
            caps.insert(cap);
        }
    }
    !caps.is_empty() && caps.len() <= 1
}

fn combo_generator_mode_is_known(
    ev: &crate::build::Evaluator<'_>,
    build: &crate::build::Build,
) -> bool {
    let Some(path) = build.gear.items.get(&gd_model::items::Slot::MainHand) else {
        return false;
    };
    let Some(&id) = ev.items.by_path.get(path) else {
        return false;
    };
    let Some(item) = ev.items.items.get(id as usize) else {
        return false;
    };
    item.type_name.starts_with("WeaponHunting_Ranged") || item.type_name.starts_with("WeaponMelee_")
}

fn rotation_is_generator_only(
    actions: &[gd_model::rotation_report::Action],
    supported_paths: &std::collections::HashSet<String>,
) -> bool {
    !actions.is_empty()
        && actions.iter().all(|action| {
            action.kind == gd_model::rotation_report::ActionKind::Cast
                && action
                    .skill
                    .as_deref()
                    .is_some_and(|path| supported_paths.contains(path))
        })
}

/// Whether the allocated Tempest star (tier2_13e, the star the game's
/// sheet excludes from the damage pool) is present in the build's layout.
/// Returns the star path for the report (the constellation path when the
/// layout is constellation-based).
fn tempest_star_allocated(
    ev: &crate::build::Evaluator,
    build: &crate::build::Build,
) -> Option<String> {
    let tempest_constellation = ev
        .constellations
        .iter()
        .find(|(path, _)| ev.devotion_names.get(*path).is_some_and(|n| n == "Tempest"))?;
    let (constellation_path, stars) = tempest_constellation;
    if !build.devotions.constellations.is_empty() {
        return build
            .devotions
            .constellations
            .iter()
            .any(|c| c == constellation_path)
            .then(|| constellation_path.clone());
    }
    // The excluded star is tier2_13e (the +250% lightning modifier); the
    // constellation also carries tier2_13a-d/f/g stars, which the game
    // does fold. Only the specific star creates the pool exclusion.
    if !build.devotions.stars.is_empty() {
        return stars
            .iter()
            .find(|s| s.ends_with("tier2_13e.dbr") && build.devotions.stars.iter().any(|t| t == *s))
            .cloned();
    }
    // Constellation-based layouts allocate the whole constellation.
    build
        .devotions
        .constellations
        .iter()
        .any(|c| c == constellation_path)
        .then(|| constellation_path.clone())
}

/// Whether the main skill's charge count sits on the captured
/// Grenado/Ulzuin breakpoint curve: the main skill is Grenado and every
/// dependency contributor that adds charges has an effective level of 15
/// or less (the observation covers ranks 0 to 15; ranks above 15 are not
/// inferred from it).

fn charge_breakpoint_pinned_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator,

    main_skill_path: &str,
) -> bool {
    let build = prepared.build();
    if !main_skill_path.ends_with("grenado1.dbr") {
        return false;
    }
    for tree in ev.trees {
        for contributor in &tree.skills {
            let declares = contributor
                .links
                .iter()
                .any(|(field, target)| field == "skillDependancy" && target == main_skill_path);
            if declares {
                let level = build
                    .skills
                    .points
                    .get(&contributor.path)
                    .copied()
                    .unwrap_or(0)
                    + prepared.skill_bonus(&contributor.path);
                if level > 15 {
                    return false;
                }
            }
        }
    }
    true
}

/// Classify the major evaluation components of one evaluated build.
///
/// Every component carries a level and a reason based on model behavior and
/// capture checks:
///
/// - the damage pool terms (the skill-side bonus term, the Tempest star
///   exclusion) are [`Confidence::Approximate`] with the open capture
///   requests as pending checks;
/// - the captured charge breakpoints are [`Confidence::CaptureValidated`],
///   the generic per-level charge/rate machinery is
///   [`Confidence::RuleValidated`] / [`Confidence::Modeled`];
/// - granted skills use the grant report: every explicitly unsupported
///   grant becomes an [`Confidence::Unsupported`] component with its
///   reason; evaluated grants are [`Confidence::Modeled`] /
///   [`Confidence::RuleValidated`];
/// - the display fields are rule-validated/modeled where pinned and
///   approximate where a display gap is documented; they are display-only
///   and marked as cancelling in a relative comparison;
/// - survival magnitudes are [`Confidence::Approximate`] (evaluator-only,
///   never capture-validated);
/// - conversion stages are [`Confidence::RuleValidated`] where the current
///   source and fixtures cover them; linked-modifier percentage routing and
///   owner-build capture remain unverified;
/// - the rotation scheduler is [`Confidence::Modeled`] (expectation-based
///   streams).
pub fn build_confidence_components(
    ev: &crate::build::Evaluator,
    build: &crate::build::Build,
    main_skill_path: Option<&str>,
    result: &crate::build::BuildResult,
) -> Vec<ComponentConfidence> {
    let prepared = ev.prepare_gear_bonuses(build);
    build_confidence_components_prepared(&prepared, ev, main_skill_path, result)
}

fn build_confidence_components_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &crate::build::Evaluator,

    main_skill_path: Option<&str>,
    result: &crate::build::BuildResult,
) -> Vec<ComponentConfidence> {
    let build = prepared.build();
    let mut components: Vec<ComponentConfidence> = Vec::new();

    // Main-skill damage pool terms (sheet and combat share the pools).
    if let Some(skill) = main_skill(ev, main_skill_path) {
        let role = ev.main_action_role(Some(build), build.classes, &skill.path, true);
        let support = gd_model::audit::skill_template_support(&skill.type_name);
        let unmodeled_main = match support {
            gd_model::audit::SkillSupport::Unsupported
            | gd_model::audit::SkillSupport::ParsedEvalUnsupported => Some(format!(
                "selected main action template {} is {} in the typed evaluator",
                skill.type_name,
                support.label()
            )),
            gd_model::audit::SkillSupport::Partial
                if role == Ok(gd_model::skills::MainActionRole::DefaultWeaponStream)
                    && skill.type_name.starts_with("Skill_WeaponPool_Charged") =>
            {
                Some(format!(
                    "selected charged weapon-pool action {} has a partial practical attack stream",
                    skill.type_name
                ))
            }
            // TargetedSpawnPet is a mixed family. Fully parsed Pet-class
            // summons already have their own pet components; unmodeled
            // player-scaling summons are reported by that same path.
            gd_model::audit::SkillSupport::Partial | gd_model::audit::SkillSupport::Supported => {
                None
            }
        };
        if let Some(reason) = unmodeled_main {
            components.push(ComponentConfidence::new(
                skill.path.clone(),
                "selected main action mechanics",
                Relevance::Headline,
                Confidence::Unsupported,
                reason,
            ));
        }
        let pinned = charge_breakpoint_pinned_prepared(prepared, ev, &skill.path);
        let (level, reason) = if pinned {
            (
                Confidence::CaptureValidated,
                "Owner capture pins the Grenado charge curve: 1, 2, 2, 2, 3 charges \
                 at Ulzuin ranks 0, 1 to 14, and 15.",
            )
        } else {
            (
                Confidence::RuleValidated,
                "The data-driven additive charge rule with per-level arrays; record \
                 and tooltip tests pin the authored breakpoints.",
            )
        };
        components.push(ComponentConfidence::new(
            skill.path.clone(),
            "cooldown charges (main skill)",
            if result.charges > 1.0 {
                Relevance::Headline
            } else {
                Relevance::Minor
            },
            level,
            reason,
        ));
        components.push(ComponentConfidence::new(
            skill.path.clone(),
            "charge cycle rate",
            Relevance::Supporting,
            Confidence::Modeled,
            "The decompiled cast-gate formula; the 0.19% cast-speed residual is \
             documented and attributed.",
        ));
    }

    // Combo-charge fields on unsupported paths remain unsupported.
    let supported_combo_paths: std::collections::HashSet<String> = main_skill(ev, main_skill_path)
        .filter(|skill| {
            skill.type_name.starts_with("Skill_WeaponPool")
                || skill.type_name.starts_with("Skill_WPAttack")
        })
        .map(|skill| {
            std::iter::once(skill.path.clone())
                .chain(skill.modifiers.iter().cloned())
                .collect()
        })
        .unwrap_or_default();
    for (record, level, fields, relevance) in
        active_combo_charge_sources_prepared(prepared, ev, main_skill_path)
    {
        let generator_only = result.rotation.as_ref().is_some_and(|rotation| {
            rotation_is_generator_only(&rotation.actions, &supported_combo_paths)
        });
        let supported = result.rotation.is_some()
            && supported_combo_paths.contains(&record)
            && generator_only
            && combo_generator_mode_is_known(ev, build)
            && combo_generator_caps_are_resolved_prepared(prepared, ev);
        components.push(ComponentConfidence::new(
            record,
            "combo-charge stacks",
            relevance,
            if supported {
                Confidence::RuleValidated
            } else {
                Confidence::Unsupported
            },
            if supported {
                format!(
                    "Fields {} are active at effective level {level}. The rotation contains only the weapon-pool generator; no consuming action is modeled.",
                    fields.join(", ")
                )
            } else {
                format!(
                    "Fields {} are active at effective level {level}, but the rotation has an unsupported combo path, generator gate, cap, or consuming action.",
                    fields.join(", ")
                )
            },
        ));
    }

    // The chance-gated Modifier stream is expected-value weighted and joins
    // the typed additive percent pool.
    let mut carriers = chance_gated_carriers_prepared(prepared, ev);
    if let Some(skill) = main_skill(ev, main_skill_path) {
        carriers.extend(main_chain_carriers_prepared(prepared, ev, skill));
    }
    for (source, note) in carriers {
        components.push(ComponentConfidence::new(
            source,
            "chance-gated additive percent pool",
            Relevance::Headline,
            Confidence::Modeled,
            format!(
                "adds value x chance/100 to the matching damage type; \
                 structure confirmed statically{}",
                if note.is_empty() {
                    String::new()
                } else {
                    format!(" {}", note)
                }
            ),
        ));
    }

    // The Tempest star exclusion (the game's sheet omits the star).
    if let Some(star) = tempest_star_allocated(ev, build) {
        components.push(ComponentConfidence::new(
            star,
            "damage pool: the game sheet excludes this star",
            Relevance::Headline,
            Confidence::Approximate,
            "The star's +250% lightning @30% contributes +75 expected \
             lightning-percent points to deterministic damage scoring.",
        ));
    }

    // Granted skills: consume the grant report entries. Explicitly
    // unsupported grants surface as unsupported components with the reason
    // verbatim; approximate trigger streams (the encounter-rate
    // assumptions behind defensive families and static attack triggers)
    // surface per grant as Approximate so no rate assumption upgrades
    // itself to modeled; evaluated grants aggregate by class.
    let mut evaluated_procs = 0usize;
    let mut evaluated_grants = 0usize;
    let mut evaluated_headline = false;
    let resolved = ev.resolved_grants(build);
    for report in &result.grants {
        let class = resolved
            .iter()
            .find(|g| g.skill == report.record)
            .map(|g| g.class);
        match &report.status {
            gd_model::procs::GrantStatus::Unsupported(reason) => {
                components.push(ComponentConfidence::new(
                    report.record.clone(),
                    report.mechanic.clone(),
                    relevance_from_grant_tags(&report.relevance),
                    Confidence::Unsupported,
                    reason.clone(),
                ));
            }
            gd_model::procs::GrantStatus::Approximate(note) => {
                evaluated_headline |=
                    relevance_from_grant_tags(&report.relevance) == Relevance::Headline;
                components.push(ComponentConfidence::new(
                    report.record.clone(),
                    report.mechanic.clone(),
                    relevance_from_grant_tags(&report.relevance),
                    Confidence::Approximate,
                    note.clone(),
                ));
            }
            gd_model::procs::GrantStatus::Evaluated => {
                let relevance = relevance_from_grant_tags(&report.relevance);
                if relevance == Relevance::Headline {
                    evaluated_headline = true;
                }
                match class {
                    Some(gd_model::procs::GrantClass::AutoProc) => evaluated_procs += 1,
                    _ => evaluated_grants += 1,
                }
            }
        }
    }
    if evaluated_procs > 0 {
        components.push(ComponentConfidence::new(
            "granted skills",
            "evaluated auto-cast procs (stream-bound)",
            if evaluated_headline {
                Relevance::Headline
            } else {
                Relevance::Supporting
            },
            Confidence::Modeled,
            "Evaluated through the shared proc machinery with stream-derived \
             trigger rates.",
        ));
    }
    if evaluated_grants > 0 {
        components.push(ComponentConfidence::new(
            "granted skills",
            "evaluated non-proc grants",
            if evaluated_headline {
                Relevance::Headline
            } else {
                Relevance::Supporting
            },
            Confidence::RuleValidated,
            "Folded or scheduled through the native-equivalent or explicit filler-stream path.",
        ));
    }

    // Default-attack filler stream. Positive-cadence WPS grants riding it
    // surface per grant as Approximate above; a known-zero grant is Evaluated.
    // The filler's own DPS term (the basic-attack share plus any allocated
    // tree-WPS share) gets an explicit component so a candidate that gains
    // DPS from idle-window weapon attacks cannot rank as fully validated.
    if let Some(rotation) = &result.rotation
        && let Some(filler) = &rotation.filler
    {
        let term = rotation
            .skills
            .iter()
            .find(|t| t.path == "default-attack filler");
        let dps = term.map(|t| t.dps).unwrap_or(0.0);
        if dps > 0.0 {
            let relevance = if dps > f64::from(result.dps * 0.1) {
                Relevance::Headline
            } else {
                Relevance::Supporting
            };
            components.push(ComponentConfidence::new(
                "default-attack filler",
                "idle-window default attacks",
                relevance,
                Confidence::Approximate,
                format!(
                    "Cadence assumption: {:.3} default attacks/s across the simulated \
                     idle windows ({} attacks); the player is assumed to fill every gap \
                     with weapon attacks at the weapon rate. Real play fills less when \
                     moving or repositioning. --no-filler reproduces the pre-filler \
                     evaluation.",
                    filler.attacks_per_sec, filler.attacks
                ),
            ));
        }
    }

    // Pet model. Every modeled pet term gets
    // an explicit component so a pet-dependent delta cannot hide behind
    // unclassified assumptions. Relevance is headline when the pets carry
    // more DPS than the character's own stream.
    let unmodeled_pet_spawns = active_unmodeled_pet_spawns(ev, build);
    for skill in &unmodeled_pet_spawns {
        components.push(ComponentConfidence::new(
            skill.path.clone(),
            "pet summon damage",
            Relevance::Headline,
            Confidence::Unsupported,
            "Damage from this allocated summon is omitted from DPS. Only Pet-class \
             attack chains are currently modeled.",
        ));
    }
    let has_allocated_typed_pet_spawn = ev.trees.iter().any(|tree| {
        tree.skills.iter().any(|skill| {
            skill.pet_spawn.is_some()
                && build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
        })
    });
    let has_allocated_pet_stream =
        has_allocated_typed_pet_spawn || !unmodeled_pet_spawns.is_empty();

    let pet_dps_sum: f32 = result.pets.iter().map(|p| p.dps).sum();
    if !result.pets.is_empty() {
        let relevance = if pet_dps_sum > result.dps {
            Relevance::Headline
        } else {
            Relevance::Supporting
        };
        components.push(ComponentConfidence::new(
            "pets",
            "pet bio level and expected active count",
            relevance,
            Confidence::Unsupported,
            "Each supported Pet-class row uses effective summon rank for linked pet-stat ranks and, where a bio equation is parsed, substitutes it for charLevel; the evaluator reports one copy per allocated summon. The engine trace proves only a narrow Skill_SpawnPet activation clamp; it does not establish the bio level input, spawn variant/count distribution, applicability to other summon types, or expected alive count. Do not treat the aggregate pet contribution as calibrated.",
        ));
        components.push(ComponentConfidence::new(
            "pets",
            "pet attack speed",
            relevance,
            Confidence::RuleValidated,
            "The capture-validated player percentage rule applied to the pet's own \
             pool of attack-speed stats (innate growth and equipped pet-bonus \
             records); the engine speed pipeline is shared.",
        ));
        components.push(ComponentConfidence::new(
            "pets",
            "pet crit roll",
            relevance,
            Confidence::Modeled,
            "Pets roll the shared OA-vs-DA crit table: pet monster records carry \
             criticalHitSound and pet-bonus records author crit-damage stats. \
             Base OA comes from the bio growth equations. Not capture-validated.",
        ));
        let any_static = result
            .pets
            .iter()
            .any(|p| p.uptime_source == gd_model::skills::UptimeSource::StaticCadence);
        let any_ledger = result
            .pets
            .iter()
            .any(|p| p.uptime_source == gd_model::skills::UptimeSource::RotationLedger);
        let all_permanent = result
            .pets
            .iter()
            .all(|p| p.uptime_source == gd_model::skills::UptimeSource::Permanent);
        let (level, reason) = if all_permanent {
            (
                Confidence::RuleValidated,
                "Every allocated summon lacks an authored lifespan \
                 (spawnObjectsTimeToLive): permanent by data.",
            )
        } else if any_static {
            (
                Confidence::Approximate,
                "A temporary summon's uptime uses the static default cadence \
                 max(cooldown, cast time); the real resummon cadence depends on \
                 play. Sensitivity: uptime scales linearly below 1.",
            )
        } else if any_ledger {
            (
                Confidence::Modeled,
                "Temporary summons take their uptime from the rotation ledger's \
                 achieved resummon cadence over the simulated window.",
            )
        } else {
            (
                Confidence::RuleValidated,
                "Summon uptime derived from authored lifespans.",
            )
        };
        components.push(ComponentConfidence::new(
            "pets",
            "pet summon uptime",
            relevance,
            level,
            reason,
        ));
        // Tree-allocated pet-modifier nodes:
        // an allocated SkillSecondary_PetModifier node folds its resolved
        // arrays into the pet's own pool. The flat/% fold is the direct
        // analog of gear pet bonuses; the authored weaponDamagePct on
        // claw-style upgrades has no modeled analog (pets have no weapon
        // pool), so the term stays Approximate.
        let allocated_pet_nodes = ev.trees.iter().any(|tree| {
            tree.skills.iter().any(|s| {
                s.type_name == "SkillSecondary_PetModifier"
                    && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                    && ev.trees.iter().any(|t| {
                        t.skills.iter().any(|sum| {
                            sum.pet_spawn
                                .as_ref()
                                .is_some_and(|pet| pet.modifier_nodes.iter().any(|p| p == &s.path))
                        })
                    })
            })
        });
        if allocated_pet_nodes {
            components.push(ComponentConfidence::new(
                "pets",
                "tree pet-modifier nodes",
                relevance,
                Confidence::Approximate,
                "Allocated SkillSecondary_PetModifier nodes fold their \
                 pet-skill arrays into the pet's pool; the authored \
                 weapon-scaling on claw upgrades has no modeled analog.",
            ));
        }
    }

    // The proved direct `petBonusName` class route is modeled only for
    // invested permanent sheet sources. Keep every unresolved or unsupported
    // linked target explicit so a retained source path cannot look like a
    // successfully parsed zero bonus.
    let pet_headline = pet_dps_sum > result.dps;
    if has_allocated_pet_stream {
        for source in ev.active_pet_bonus_sources(prepared) {
            let resolved = source.stats.is_some();
            components.push(ComponentConfidence::new(
                source.skill_path,
                format!("class pet bonus {} at rank {}", source.bonus_path, source.rank),
                if !resolved || pet_headline {
                    Relevance::Headline
                } else {
                    Relevance::Supporting
                },
                if resolved {
                    Confidence::Modeled
                } else {
                    Confidence::Unsupported
                },
                if resolved {
                    "Ranked petBonusName stats are folded into each modeled Pet-class pet's separate pool. Permanent class toggles are assumed on."
                } else {
                    "This invested permanent source links a petBonusName record that is unresolved or outside the supported direct petbonus.tpl shape; its pet effect is omitted. Permanent class toggles are assumed on."
                },
            ));
        }
    }

    // Secondary attack riders: allocated
    // SkillSecondary_* templates attached to their parent's per-activation
    // hit. Radius/chain riders are Modeled (the authored trigger is exactly
    // once per parent activation, and excluded multi-target chain arcs are
    // irrelevant to single-target DPS); ground-trail and projectile-ring
    // geometry collapses to one hit per activation, so those stay
    // Approximate.
    {
        let mut riders: Vec<(String, Confidence)> = Vec::new();
        for tree in ev.trees {
            for skill in &tree.skills {
                if !gd_model::skills::is_secondary_rider(&skill.type_name) {
                    continue;
                }
                let pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
                if pts == 0 {
                    continue;
                }
                let level = match skill.type_name.as_str() {
                    "SkillSecondary_AttackRadius" | "SkillSecondary_ChainLightning" => {
                        Confidence::Modeled
                    }
                    _ => Confidence::Approximate,
                };
                riders.push((skill.path.clone(), level));
            }
        }
        for (record, level) in riders {
            let reason = if level == Confidence::Modeled {
                "The node's pools join its parent's once-per-activation hit (the \
                 authored trigger fires on every parent hit); multi-target chain \
                 arcs are excluded, which is exact for single-target DPS."
            } else {
                "Ground-trail / projectile-ring geometry collapses to one hit per \
                 parent activation; the engine's repeated pool ticks and radial \
                 projectile passes are not scheduled."
            };
            components.push(ComponentConfidence::new(
                record,
                "secondary attack rider",
                Relevance::Supporting,
                level,
                reason,
            ));
        }
    }

    // Devotion-star auto-cast procs do not appear in the grant reports;
    // classify their modeled streams here so a star's contribution cannot
    // hide behind unclassified rate assumptions.
    // Attack/crit stars bound on the rotation ledger are Modeled; in
    // static mode and for every defensive family the numbers ride on the
    // documented encounter assumptions and are Approximate.
    {
        let allocated_stars: Vec<String> = if build.devotions.stars.is_empty() {
            build
                .devotions
                .constellations
                .iter()
                .flat_map(|c| {
                    ev.constellations
                        .get(c)
                        .map(|s| s.iter())
                        .into_iter()
                        .flatten()
                })
                .cloned()
                .collect()
        } else {
            build.devotions.stars.clone()
        };
        let mut defensive_families: Vec<&str> = Vec::new();
        let mut static_attack = false;
        for star in &allocated_stars {
            let Some(proc) = ev.procs.get(star) else {
                continue;
            };
            if proc.trigger.is_modeled_defensive() {
                let label = proc.trigger.label();
                if !defensive_families.contains(&label) {
                    defensive_families.push(label);
                }
            } else if proc.trigger.is_bindable() && result.rotation.is_none() {
                static_attack = true;
            }
        }
        if let [label] = defensive_families[..] {
            components.push(ComponentConfidence::new(
                "devotion stars",
                format!("auto-cast trigger stream ({label})"),
                Relevance::Supporting,
                Confidence::Approximate,
                "Expected-frequency scheduling on the documented default encounter \
                 (attacker OA 1850, 2.25 attacks/s, 30% projectiles; evaluator-only \
                 calibration, never capture-validated).",
            ));
        } else if defensive_families.len() > 1 {
            components.push(ComponentConfidence::new(
                "devotion stars",
                format!(
                    "auto-cast trigger streams ({})",
                    defensive_families.join(", ")
                ),
                Relevance::Supporting,
                Confidence::Approximate,
                "Expected-frequency scheduling on the documented default encounter \
                 (attacker OA 1850, 2.25 attacks/s, 30% projectiles; evaluator-only \
                 calibration, never capture-validated).",
            ));
        }
        if static_attack {
            components.push(ComponentConfidence::new(
                "devotion stars",
                "auto-cast trigger stream (static isolated-rate assumption)",
                Relevance::Supporting,
                Confidence::Approximate,
                "Static mode assumes the main skill's isolated cast rate as the \
                 proc's attack stream; the achieved rotation stream can differ.",
            ));
        }
    }

    // Uptime-weighted proc payload folds. Every folded
    // term gets an explicit component — data-driven ledger uptimes are
    // Modeled, assumption-driven static/encounter uptimes are Approximate —
    // so a folded +X% damage or -X% resist can never print as silently
    // validated. Skipped terms stay visible on the report rows with their
    // reasons; they contribute zero and carry no component.
    if !result.proc_buffs.is_empty() {
        let headline = result.proc_buffs.iter().any(|t| {
            t.kind == Some(crate::procstream::PayloadKind::PlayerBuff)
                && t.stats.iter().any(|(n, v)| {
                    *v != 0.0
                        && (n.starts_with("offensive") && n.ends_with("Modifier")
                            || n.starts_with("characterOffensiveAbility")
                            || n.starts_with("characterAttackSpeed"))
                })
        });
        let relevance = if headline {
            Relevance::Headline
        } else {
            Relevance::Supporting
        };
        let modeled_count = result
            .proc_buffs
            .iter()
            .filter(|t| t.kind.is_some() && t.modeled)
            .count();
        let assumed_count = result
            .proc_buffs
            .iter()
            .filter(|t| t.kind.is_some() && !t.modeled)
            .count();
        if modeled_count > 0 {
            components.push(ComponentConfidence::new(
                "proc payload folds",
                format!("stat windows at rotation-ledger uptimes ({modeled_count} terms)"),
                relevance,
                Confidence::Modeled,
                "Folded at the §8.1 uptime of the proc's authored window on the \
                 simulated stream. Sensitivity is linear in uptime below 1; the \
                 buffed stats' feedback onto the trigger rates is not iterated.",
            ));
        }
        if assumed_count > 0 {
            components.push(ComponentConfidence::new(
                "proc payload folds",
                format!("stat windows at documented default uptimes ({assumed_count} terms)"),
                relevance,
                Confidence::Approximate,
                "Folded at uptimes from the documented default rate assumptions \
                 (main skill's isolated cast rate / default encounter). The real \
                 stream can differ; sensitivity is linear in uptime below 1.",
            ));
        }
    }

    // Uptime-weighted timed self-buff folds. The sheet
    // never shows these stats and the always-on treatment is gone, so every
    // folded record gets an explicit Approximate component citing the
    // cadence assumption that produced its uptime.
    if !result.timed_buffs.is_empty() {
        let headline = result.timed_buffs.iter().any(|t| {
            t.stats.iter().any(|(n, v)| {
                *v != 0.0
                    && (n.starts_with("offensive") && n.ends_with("Modifier")
                        || n.starts_with("characterOffensiveAbility")
                        || n.starts_with("characterAttackSpeed"))
            })
        });
        components.push(ComponentConfidence::new(
            "timed buff folds",
            format!(
                "stat windows at expected uptime ({} record{})",
                result.timed_buffs.len(),
                if result.timed_buffs.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
            if headline {
                Relevance::Headline
            } else {
                Relevance::Supporting
            },
            Confidence::Approximate,
            "Folded at min(1, duration/(cooldown+cast time)) from authored \
             record values; cooldown reduction and cast speed are ignored, \
             so real upkeep is usually better. Sensitivity is linear in \
             uptime below 1.",
        ));
    }

    // Display fields: display-only diagnostics; every one cancels in a
    // relative comparison because no delta claim depends on it.
    let tempest = tempest_star_allocated(ev, build);
    components.push(
        ComponentConfidence::new(
            "sheet display",
            "crit damage display",
            Relevance::Minor,
            Confidence::RuleValidated,
            "The folded pool matches the game's +7%; display-only.",
        )
        .cancels(),
    );
    components.push(
        ComponentConfidence::new(
            "sheet display",
            "life leech display",
            Relevance::Minor,
            Confidence::Modeled,
            "The folded pool value displays; the game's sheet row is not captured \
             yet; display-only.",
        )
        .cancels(),
    );
    components.push(
        ComponentConfidence::new(
            "sheet display",
            "attack speed display",
            Relevance::Minor,
            if tempest.is_some() {
                Confidence::Approximate
            } else {
                Confidence::RuleValidated
            },
            if tempest.is_some() {
                "The display reads 162 vs the game's 155; the star exclusion and \
                 the remaining difference are the open capture; display-only."
            } else {
                "The display formula is validated; display-only."
            },
        )
        .cancels(),
    );

    // Survival magnitudes: evaluator-only, never capture-validated.
    components.push(ComponentConfidence::new(
        "survival model",
        "life / DA / armor magnitudes",
        Relevance::Supporting,
        Confidence::Approximate,
        "Evaluator-only magnitudes; never validated by an in-game capture.",
    ));

    // Crowd-control resistance contributes to the character sheet, not
    // survival math, because its effect depends on the opponent.
    // GetTotalDefenseType (0x180107440) confirms within-bucket additive
    // stacking for the sheet fold. The six defensive*Type fields are parsed
    // and classified Supported, but do not contribute a survival confidence
    // component.

    // The official guide documents the stage order, but the current fixture
    // covers direct main-skill-record conversion only. Linked-modifier
    // percentage routing and owner-build capture remain unverified.
    let has_conversion = !ev.gear_conversions(build, true).is_empty()
        || main_skill(ev, main_skill_path).is_some_and(|s| !s.conversions.is_empty());
    if has_conversion {
        components.push(ComponentConfidence::new(
            "conversion pipeline",
            "damage conversion order",
            Relevance::Supporting,
            Confidence::RuleValidated,
            "The official guide documents conversion stages. Current fixtures cover \
             direct main-skill-record cases, not linked-modifier percentage routing \
             or an owner-build capture; off-hand behavior is not capture-validated.",
        ));
    }

    // The rotation scheduler (rotation mode only).
    if result.rotation.is_some() {
        components.push(ComponentConfidence::new(
            "rotation scheduler",
            "stream scheduling and proc binding",
            Relevance::Headline,
            Confidence::Modeled,
            "Expectation-based stream scheduling with the selected execution profile.",
        ));
    }

    // Weapon speed tag factors. Fast,
    // Average, and Slow are sheet-validated at 1.00; the two extreme tags
    // carry provisional factors that one sheet observation each settles
    // (the validating observation is documented on damage::base_aps).
    // Metadata only: no evaluation output depends on this classification.
    for (slot_name, slot) in [
        ("main hand", gd_model::items::Slot::MainHand),
        ("off hand", gd_model::items::Slot::OffHand),
    ] {
        let tag = build
            .gear
            .items
            .get(&slot)
            .and_then(|path| {
                ev.items
                    .by_path
                    .get(path)
                    .and_then(|&id| ev.items.items.get(id as usize))
            })
            .and_then(|item| item.attack_speed_tag.as_deref());
        if tag.is_some_and(is_provisional_speed_tag) {
            components.push(ComponentConfidence::new(
                format!("equipped weapon ({slot_name})"),
                "weapon speed tag factor",
                Relevance::Headline,
                Confidence::Modeled,
                format!(
                    "The {} base-APS factor is provisional: one contradictory \
                     2026-08-01 sheet reading for VerySlow and none for VeryFast. \
                     One sheet Attack-Speed observation on the equipped weapon \
                     validates or replaces it.",
                    tag.unwrap()
                ),
            ));
        }
    }

    components
}

/// Whether a `characterBaseAttackSpeedTag` value carries a provisional
/// `base_aps` factor. Fast/Average/Slow (both name families) are
/// sheet-validated at 1.00; the two extremes are not.
fn is_provisional_speed_tag(tag: &str) -> bool {
    tag.ends_with("VeryFast") || tag.ends_with("VerySlow")
}

/// The baseline-relative confidence of one candidate delta: pair the
/// baseline's classified components with the candidate's. A component
/// with the same classification (record, mechanic, relevance, level) in
/// both reports is a term shared verbatim by the two states, so it
/// cancels in the delta and does not drag the relative confidence down.
/// Components present in only one of the two reports do not cancel: the
/// delta depends on them. When every classified term cancels, the delta
/// is fully trustworthy (`CaptureValidated`); two empty reports stay
/// `Unsupported` (nothing is known).
pub fn relative_confidence_for_delta(
    base: &[ComponentConfidence],
    candidate: &[ComponentConfidence],
) -> Confidence {
    let remaining = relative_components_for_delta(base, candidate);
    match remaining.is_empty() {
        false => ConfidenceReport::new(remaining).relative(),
        true if base.is_empty() && candidate.is_empty() => Confidence::Unsupported,
        true => Confidence::CaptureValidated,
    }
}

/// Return the classified terms that do not cancel in a baseline-relative
/// comparison. The report layer owns the verdict and policy wording; this
/// helper only exposes the existing cancellation rule to other reports.
pub fn relative_components_for_delta(
    base: &[ComponentConfidence],
    candidate: &[ComponentConfidence],
) -> Vec<ComponentConfidence> {
    let base_keys: std::collections::HashSet<(&str, &str, Relevance, Confidence)> = base
        .iter()
        .map(|c| {
            (
                c.record.as_str(),
                c.mechanic.as_str(),
                c.relevance,
                c.confidence,
            )
        })
        .collect();
    let candidate_keys: std::collections::HashSet<(&str, &str, Relevance, Confidence)> = candidate
        .iter()
        .map(|c| {
            (
                c.record.as_str(),
                c.mechanic.as_str(),
                c.relevance,
                c.confidence,
            )
        })
        .collect();
    let mut remaining = Vec::new();
    for c in base {
        let key = (
            c.record.as_str(),
            c.mechanic.as_str(),
            c.relevance,
            c.confidence,
        );
        if !candidate_keys.contains(&key) {
            remaining.push(c.clone());
        }
    }
    for c in candidate {
        let key = (
            c.record.as_str(),
            c.mechanic.as_str(),
            c.relevance,
            c.confidence,
        );
        if !base_keys.contains(&key) {
            remaining.push(c.clone());
        }
    }
    remaining
}

fn active_unmodeled_pet_spawns<'a>(
    ev: &'a crate::build::Evaluator,
    build: &gd_model::build_spec::Build,
) -> Vec<&'a gd_model::skills::Skill> {
    ev.trees
        .iter()
        .flat_map(|tree| &tree.skills)
        .filter(|skill| {
            let is_spawn = skill.type_name == "Skill_SpawnPet"
                || skill.type_name == "Skill_TargetedSpawnPet"
                || (skill.type_name.starts_with("Skill_Attack")
                    && skill.type_name.ends_with("SpawnPet"));
            is_spawn
                && skill.pet_spawn.is_none()
                && build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_charge_detection_names_only_nonzero_authored_fields() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let level = vocab.intern("skillComboChargeLevel");
        let duration = vocab.intern("skillComboChargeDuration");
        let multipliers = vocab.intern("skillComboChargeMultipliers");
        let spend_reduction = vocab.intern("skillComboChargeSpendReduction");
        let weapon = vocab.intern("weaponDamagePct");
        let stats = vec![
            (level, 3.0),
            (duration, 5.0),
            (multipliers, 15.0),
            (spend_reduction, 1.0),
            (weapon, 100.0),
        ];

        assert_eq!(
            combo_charge_fields_in_stats(&vocab, &stats),
            vec!["skillComboChargeLevel", "skillComboChargeDuration",]
        );
    }

    #[test]
    fn combo_charge_detection_has_no_offensive_field_false_positive() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let weapon = vocab.intern("weaponDamagePct");
        let level = vocab.intern("skillComboChargeLevel");

        assert!(combo_charge_fields_in_stats(&vocab, &[(weapon, 100.0)]).is_empty());
        assert!(combo_charge_fields_in_stats(&vocab, &[(level, 0.0)]).is_empty());
    }

    #[test]
    fn combo_rotation_confidence_rejects_non_generator_actions() {
        let generator = "records/skills/onslaught.dbr".to_string();
        let paths = std::collections::HashSet::from([generator.clone()]);
        let cast = gd_model::rotation_report::Action {
            t: 0.0,
            skill: Some(generator),
            kind: gd_model::rotation_report::ActionKind::Cast,
        };
        assert!(rotation_is_generator_only(
            std::slice::from_ref(&cast),
            &paths
        ));

        let filler = gd_model::rotation_report::Action {
            t: 0.0,
            skill: Some("records/skills/default/defaultwpbasicattack.dbr".to_string()),
            kind: gd_model::rotation_report::ActionKind::FillerAttack,
        };
        assert!(!rotation_is_generator_only(&[filler], &paths));

        let toggle = gd_model::rotation_report::Action {
            t: 0.0,
            skill: None,
            kind: gd_model::rotation_report::ActionKind::Toggle,
        };
        assert!(!rotation_is_generator_only(&[toggle], &paths));
    }

    #[test]
    fn combo_charge_component_is_an_explicit_policy_blocker() {
        let component = ComponentConfidence::new(
            "records/example/active.dbr",
            "combo-charge stacks",
            Relevance::Headline,
            Confidence::Unsupported,
            "Fields skillComboChargeLevel are active at effective level 3. The evaluator does not model shared stacks, expiry, consumption, eligibility, or damage scope.",
        );
        let report = ConfidenceReport::new(vec![component]);

        assert_eq!(report.absolute(), Confidence::Unsupported);
        assert_eq!(report.relative(), Confidence::Unsupported);
        assert_eq!(report.policy_flags().len(), 1);
    }

    #[test]
    fn confidence_traversal_flags_combo_and_unmodeled_summon() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let combo_level = vocab.intern("skillComboChargeLevel");
        let weapon_damage = vocab.intern("weaponDamagePct");
        let skill = |path: &str, type_name: &str, stats, modifiers| gd_model::skills::Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 3,
            ultimate: 3,
            links: vec![],
            modifiers,
            conversions: vec![],
            level_stats: vec![stats],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: gd_model::clear::ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            pet_bonuses: vec![],
            damage_payload_levels: vec![],
            is_charge_skill: false,
        };
        let active_path = "records/synthetic/active.dbr";
        let ordinary_path = "records/synthetic/ordinary.dbr";
        let unallocated_path = "records/synthetic/unallocated.dbr";
        let thermite_path = "records/skills/thermite/thermitemines1.dbr";
        let pet_control_path = "records/synthetic/pet_control.dbr";
        let active = skill(
            active_path,
            "Skill_WeaponPool_BasicAttack",
            vec![(combo_level, 2.0), (weapon_damage, 100.0)],
            vec![],
        );
        let ordinary = skill(
            ordinary_path,
            "Skill_Attack",
            vec![(weapon_damage, 100.0)],
            vec![],
        );
        let unallocated = skill(
            unallocated_path,
            "Skill_WeaponPool_BasicAttack",
            vec![(combo_level, 2.0)],
            vec![],
        );
        let targeted_spawn = skill(thermite_path, "Skill_TargetedSpawnPet", vec![], vec![]);
        let mut unresolved_pet_bonus = skill(
            "records/synthetic/masterofdeath.dbr",
            "Skill_BuffSelfToggled",
            vec![],
            vec![],
        );
        unresolved_pet_bonus.links.push((
            "petBonusName".to_string(),
            "records/synthetic/unresolved_petbonus.dbr".to_string(),
        ));
        let resolved_source_path = "records/synthetic/resolved_source.dbr";
        let resolved_bonus_path = "records/synthetic/resolved_petbonus.dbr";
        let mut resolved_pet_bonus = skill(
            resolved_source_path,
            "Skill_BuffSelfToggled",
            vec![],
            vec![],
        );
        resolved_pet_bonus
            .links
            .push(("petBonusName".to_string(), resolved_bonus_path.to_string()));
        resolved_pet_bonus
            .pet_bonuses
            .push(gd_model::skills::PetBonus {
                path: resolved_bonus_path.to_string(),
                level_stats: vec![vec![]; 3],
            });
        let mut pet_class_spawn = skill(pet_control_path, "Skill_TargetedSpawnPet", vec![], vec![]);
        pet_class_spawn.pet_spawn = Some(gd_model::skills::PetSpawn {
            attack: Box::new(ordinary.clone()),
            innate: None,
            attack_speed_tag: None,
            pet_type: "Pet".to_string(),
            modifier_nodes: vec![],
            ttl_seconds: Some(18.0),
            base_oa: None,
        });
        let trees = vec![
            gd_model::skills::ClassTree {
                id: 1,
                name: "synthetic one".to_string(),
                mastery: active.clone(),
                skills: vec![
                    active,
                    ordinary,
                    unallocated,
                    targeted_spawn,
                    pet_class_spawn,
                    unresolved_pet_bonus,
                    resolved_pet_bonus,
                ],
            },
            gd_model::skills::ClassTree {
                id: 2,
                name: "synthetic two".to_string(),
                mastery: skill(
                    "records/synthetic/mastery.dbr",
                    "Skill_Mastery",
                    vec![],
                    vec![],
                ),
                skills: vec![],
            },
        ];
        let items = gd_model::items::ItemDb::default();
        let constellations = std::collections::HashMap::new();
        let star_stats = std::collections::HashMap::new();
        let affinity = std::collections::HashMap::new();
        let devotion_names = std::collections::HashMap::new();
        let procs = std::collections::HashMap::new();
        let mut ev = crate::build::Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &constellations,
            star_stats: &star_stats,
            affinity: &affinity,
            devotion_names: &devotion_names,
            procs: &procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: Default::default(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();

        let mut build = gd_model::build_spec::Build {
            level: 100,
            classes: [1, 2],
            mastery: [50, 50],
            main_skill: Some(active_path.to_string()),
            ..Default::default()
        };
        build.skills.points.insert(active_path.to_string(), 2);
        build.skills.points.insert(ordinary_path.to_string(), 1);
        build.skills.points.insert(unallocated_path.to_string(), 0);
        build.skills.points.insert(thermite_path.to_string(), 1);
        build.skills.points.insert(pet_control_path.to_string(), 1);
        build
            .skills
            .points
            .insert("records/synthetic/masterofdeath.dbr".to_string(), 12);
        build
            .skills
            .points
            .insert(resolved_source_path.to_string(), 1);

        let prepared = ev.prepare_gear_bonuses(&build);
        let sources = active_combo_charge_sources_prepared(&prepared, &ev, Some(active_path));
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].0, active_path);
        assert_eq!(sources[0].1, 2);
        assert_eq!(sources[0].2, vec!["skillComboChargeLevel"]);

        let result = ev.evaluate(
            &build,
            Some(active_path),
            &[0.0; gd_model::damage::N_TYPES],
            &gd_model::charsheet::CharConfig::default(),
        );
        let components = build_confidence_components(&ev, &build, Some(active_path), &result);
        let pet_summon: Vec<_> = components
            .iter()
            .filter(|component| component.mechanic == "pet summon damage")
            .collect();
        assert_eq!(pet_summon.len(), 1);
        assert_eq!(pet_summon[0].record, thermite_path);
        assert_eq!(pet_summon[0].relevance, Relevance::Headline);
        assert_eq!(pet_summon[0].confidence, Confidence::Unsupported);
        assert_eq!(
            ConfidenceReport::new(components.clone()).absolute(),
            Confidence::Unsupported
        );
        let class_pet_bonuses: Vec<_> = components
            .iter()
            .filter(|component| component.mechanic.starts_with("class pet bonus "))
            .collect();
        assert_eq!(class_pet_bonuses.len(), 2);
        let unresolved = class_pet_bonuses
            .iter()
            .find(|component| component.record == "records/synthetic/masterofdeath.dbr")
            .unwrap();
        assert_eq!(unresolved.confidence, Confidence::Unsupported);
        let resolved = class_pet_bonuses
            .iter()
            .find(|component| component.record == resolved_source_path)
            .unwrap();
        assert_eq!(resolved.confidence, Confidence::Modeled);
        let pet_progression = components
            .iter()
            .find(|component| component.mechanic == "pet bio level and expected active count")
            .expect("supported Pet-class rows keep D's open level/count evidence visible");
        assert_eq!(pet_progression.confidence, Confidence::Unsupported);
        assert_eq!(pet_progression.relevance, Relevance::Supporting);

        let mut pet_class_only = build.clone();
        pet_class_only
            .skills
            .points
            .insert(thermite_path.to_string(), 0);
        pet_class_only
            .skills
            .points
            .insert(pet_control_path.to_string(), 1);
        assert!(active_unmodeled_pet_spawns(&ev, &pet_class_only).is_empty());
        let mut omitted_pet_result = ev.evaluate(
            &pet_class_only,
            Some(active_path),
            &[0.0; gd_model::damage::N_TYPES],
            &gd_model::charsheet::CharConfig::default(),
        );
        omitted_pet_result.pets.clear();
        omitted_pet_result.dps = f32::MAX;
        let omitted_pet_components = build_confidence_components(
            &ev,
            &pet_class_only,
            Some(active_path),
            &omitted_pet_result,
        );
        let unresolved_pet_bonus = omitted_pet_components
            .iter()
            .find(|component| {
                component.record == "records/synthetic/masterofdeath.dbr"
                    && component.mechanic.starts_with("class pet bonus ")
            })
            .expect("an allocated typed pet keeps its linked bonus relevant when output rows are absent");
        assert_eq!(unresolved_pet_bonus.confidence, Confidence::Unsupported);
        assert_eq!(unresolved_pet_bonus.relevance, Relevance::Headline);

        let mut player_only = build.clone();
        player_only
            .skills
            .points
            .insert(thermite_path.to_string(), 0);
        player_only
            .skills
            .points
            .insert(pet_control_path.to_string(), 0);
        let mut player_result = ev.evaluate(
            &player_only,
            Some(active_path),
            &[0.0; gd_model::damage::N_TYPES],
            &gd_model::charsheet::CharConfig::default(),
        );
        player_result.pets.clear();
        let player_components =
            build_confidence_components(&ev, &player_only, Some(active_path), &player_result);
        assert!(
            player_components
                .iter()
                .all(|component| !component.mechanic.starts_with("class pet bonus "))
        );

        let combo: Vec<_> = components
            .iter()
            .filter(|component| component.mechanic == "combo-charge stacks")
            .collect();
        assert_eq!(combo.len(), 1);
        assert_eq!(combo[0].record, active_path);
        assert_eq!(combo[0].confidence, Confidence::Unsupported);
    }

    fn comp(mechanic: &str, relevance: Relevance, confidence: Confidence) -> ComponentConfidence {
        ComponentConfidence::new(
            "records/example.dbr",
            mechanic,
            relevance,
            confidence,
            "test fixture",
        )
    }

    #[test]
    fn ordinal_order_is_strict_and_matches_the_spec() {
        let levels = [
            Confidence::CaptureValidated,
            Confidence::RuleValidated,
            Confidence::Modeled,
            Confidence::Approximate,
            Confidence::Unsupported,
        ];
        for i in 0..levels.len() {
            for j in 0..levels.len() {
                let ord = levels[i].cmp(&levels[j]);
                if i < j {
                    assert_eq!(ord, std::cmp::Ordering::Greater, "{i} > {j} failed");
                } else if i == j {
                    assert_eq!(ord, std::cmp::Ordering::Equal);
                } else {
                    assert_eq!(ord, std::cmp::Ordering::Less, "{i} < {j} failed");
                }
            }
        }
    }

    #[test]
    fn labels_are_stable() {
        assert_eq!(Confidence::CaptureValidated.label(), "capture-validated");
        assert_eq!(Confidence::RuleValidated.label(), "rule-validated");
        assert_eq!(Confidence::Modeled.label(), "modeled");
        assert_eq!(Confidence::Approximate.label(), "approximate");
        assert_eq!(Confidence::Unsupported.label(), "unsupported");
        assert_eq!(Relevance::Headline.label(), "headline");
        assert_eq!(Relevance::Supporting.label(), "supporting");
        assert_eq!(Relevance::Minor.label(), "minor");
    }

    #[test]
    fn blocking_and_flagged_predicates() {
        assert!(Confidence::Unsupported.is_blocking());
        assert!(!Confidence::Approximate.is_blocking());
        assert!(Confidence::Unsupported.is_flagged());
        assert!(Confidence::Approximate.is_flagged());
        for level in [
            Confidence::CaptureValidated,
            Confidence::RuleValidated,
            Confidence::Modeled,
        ] {
            assert!(!level.is_flagged(), "{:?} must not be flagged", level);
        }
    }

    #[test]
    fn worst_of_picks_the_minimum_and_empty_is_none() {
        let components = [
            comp("a", Relevance::Headline, Confidence::RuleValidated),
            comp("b", Relevance::Headline, Confidence::Approximate),
            comp("c", Relevance::Minor, Confidence::CaptureValidated),
        ];
        assert_eq!(
            Confidence::worst_of(components.iter()),
            Some(Confidence::Approximate)
        );
        assert_eq!(Confidence::worst_of(std::iter::empty()), None);
    }

    #[test]
    fn absolute_confidence_is_the_worst_of_all_components() {
        let report = ConfidenceReport::new(vec![
            comp("main", Relevance::Headline, Confidence::CaptureValidated),
            comp("proc", Relevance::Supporting, Confidence::RuleValidated),
            comp("leech", Relevance::Minor, Confidence::Modeled),
            comp("energy", Relevance::Supporting, Confidence::Approximate),
        ]);
        assert_eq!(report.absolute(), Confidence::Approximate);
    }

    #[test]
    fn empty_report_is_unsupported_not_validated() {
        let report = ConfidenceReport::new(vec![]);
        assert_eq!(report.absolute(), Confidence::Unsupported);
        assert_eq!(report.relative(), Confidence::Unsupported);
        assert!(!report.policy_flags().is_empty());
    }

    #[test]
    fn all_validated_components_report_clean() {
        let report = ConfidenceReport::new(vec![
            comp("main", Relevance::Headline, Confidence::CaptureValidated),
            comp("proc", Relevance::Supporting, Confidence::RuleValidated),
            comp("leech", Relevance::Minor, Confidence::CaptureValidated),
        ]);
        assert_eq!(report.absolute(), Confidence::RuleValidated);
        assert_eq!(report.relative(), Confidence::RuleValidated);
        assert_eq!(report.flagged().count(), 0);
        assert!(report.policy_flags().is_empty());
    }

    #[test]
    fn cancelling_approximate_term_keeps_relative_confidence_high() {
        let report = ConfidenceReport::new(vec![
            comp(
                "pet summon uptime",
                Relevance::Headline,
                Confidence::Approximate,
            )
            .cancels(),
            comp(
                "devotion proc damage",
                Relevance::Headline,
                Confidence::RuleValidated,
            ),
        ]);
        assert_eq!(report.absolute(), Confidence::Approximate);
        assert_eq!(report.relative(), Confidence::RuleValidated);
        assert!(report.relative() > report.absolute());
    }

    #[test]
    fn devotion_only_delta_cancels_the_absolute_imperfection() {
        let report = ConfidenceReport::new(vec![
            comp(
                "pet summon uptime",
                Relevance::Headline,
                Confidence::Approximate,
            )
            .cancels(),
            comp(
                "devotion proc damage",
                Relevance::Headline,
                Confidence::CaptureValidated,
            )
            .cancels(),
        ]);
        assert_eq!(report.absolute(), Confidence::Approximate);
        assert_eq!(report.relative(), Confidence::CaptureValidated);
    }

    #[test]
    fn non_cancelling_approximate_term_drags_relative_down() {
        let report = ConfidenceReport::new(vec![
            comp(
                "pet summon uptime",
                Relevance::Headline,
                Confidence::Approximate,
            )
            .cancels(),
            comp(
                "energy stream",
                Relevance::Headline,
                Confidence::Approximate,
            ),
        ]);
        assert_eq!(report.absolute(), Confidence::Approximate);
        assert_eq!(report.relative(), Confidence::Approximate);
    }

    #[test]
    fn all_cancelling_yields_capture_validated_relative_but_empty_does_not() {
        let all_cancel = ConfidenceReport::new(vec![
            comp("a", Relevance::Headline, Confidence::Modeled).cancels(),
        ]);
        assert_eq!(all_cancel.relative(), Confidence::CaptureValidated);
        assert_eq!(
            ConfidenceReport::new(vec![]).relative(),
            Confidence::Unsupported
        );
    }

    #[test]
    fn push_and_extend_recompute_both_confidences() {
        let mut report = ConfidenceReport::new(vec![comp(
            "a",
            Relevance::Headline,
            Confidence::RuleValidated,
        )]);
        assert_eq!(report.absolute(), Confidence::RuleValidated);
        report.push(comp("b", Relevance::Headline, Confidence::Unsupported));
        assert_eq!(report.absolute(), Confidence::Unsupported);
        assert_eq!(report.relative(), Confidence::Unsupported);
        report.extend(vec![
            comp("c", Relevance::Supporting, Confidence::CaptureValidated).cancels(),
            comp("d", Relevance::Supporting, Confidence::CaptureValidated).cancels(),
        ]);
        assert_eq!(report.absolute(), Confidence::Unsupported);
        assert_eq!(report.relative(), Confidence::Unsupported);
        assert_eq!(report.components().len(), 4);
    }

    #[test]
    fn flagged_lists_approximate_and_unsupported_only() {
        let report = ConfidenceReport::new(vec![
            comp("a", Relevance::Headline, Confidence::CaptureValidated),
            comp("b", Relevance::Supporting, Confidence::Modeled),
            comp("c", Relevance::Supporting, Confidence::Approximate),
            comp("d", Relevance::Minor, Confidence::Unsupported),
        ]);
        let flagged: Vec<_> = report.flagged().map(|c| c.mechanic.as_str()).collect();
        assert_eq!(flagged, vec!["c", "d"]);
    }

    #[test]
    fn unsupported_headline_mechanic_emits_one_policy_flag() {
        let report = ConfidenceReport::new(vec![
            comp(
                "grenado charges",
                Relevance::Headline,
                Confidence::Unsupported,
            ),
            comp("leech", Relevance::Minor, Confidence::RuleValidated),
        ]);
        let flags = report.policy_flags();
        assert_eq!(flags.len(), 1);
    }

    #[test]
    fn approximate_headline_mechanic_emits_one_policy_flag() {
        let report = ConfidenceReport::new(vec![comp(
            "pet summon uptime",
            Relevance::Headline,
            Confidence::Approximate,
        )]);
        let flags = report.policy_flags();
        assert_eq!(flags.len(), 1);
    }

    #[test]
    fn only_the_extreme_weapon_speed_tags_are_provisional() {
        // Sheet-validated at factor 1.00 (2026-08-01 measurements).
        for tag in [
            "tagAttackSpeedSlow",
            "tagAttackSpeedAverage",
            "tagAttackSpeedFast",
            "CharacterAttackSpeedSlow",
            "CharacterAttackSpeedAverage",
            "CharacterAttackSpeedFast",
        ] {
            assert!(
                !is_provisional_speed_tag(tag),
                "{tag} is validated and must not be marked provisional"
            );
        }
        // Provisional factors awaiting one sheet observation each
        // (damage::base_aps documents the validating observation).
        for tag in [
            "tagAttackSpeedVeryFast",
            "tagAttackSpeedVerySlow",
            "CharacterAttackSpeedVeryFast",
            "CharacterAttackSpeedVerySlow",
        ] {
            assert!(
                is_provisional_speed_tag(tag),
                "{tag} carries a provisional factor and must be marked"
            );
        }
    }
}
