//! M23 A3: mechanics confidence metadata.
//!
//! A small ordinal classification of how trustworthy an evaluation
//! component is. This is NOT a probabilistic uncertainty framework:
//! every component carries exactly one level, and a candidate reports
//! an absolute confidence plus a baseline-relative confidence.
//!
//! The product rule (M23 acceptance gate): a candidate that depends on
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
    /// Pinned by external capture or owner observation (for example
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

    /// The default M23 policy verdicts.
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
/// classified mechanisms. Phase 2 (after the A1/A2 sync) adds the
/// implementors.
pub trait ConfidenceSource {
    fn confidence_components(&self) -> Vec<ComponentConfidence>;

    fn confidence_report(&self) -> ConfidenceReport {
        ConfidenceReport::new(self.confidence_components())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(report.render().contains("nothing is validated"));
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
    fn unsupported_headline_mechanic_is_blocked_by_default_policy() {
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
        assert!(flags[0].starts_with("BLOCKED: depends on an unsupported mechanism"));
        assert!(flags[0].contains("grenado charges"));
        assert!(flags[0].contains("headline"));
    }

    #[test]
    fn approximate_headline_mechanic_is_visibly_flagged() {
        let report = ConfidenceReport::new(vec![comp(
            "pet summon uptime",
            Relevance::Headline,
            Confidence::Approximate,
        )]);
        let flags = report.policy_flags();
        assert_eq!(flags.len(), 1);
        assert!(flags[0].starts_with("FLAGGED: depends on an approximate mechanism"));
    }

    #[test]
    fn render_lists_record_mechanic_relevance_reason() {
        let report = ConfidenceReport::new(vec![
            ComponentConfidence::new(
                "records/example.dbr",
                "cooldown charges",
                Relevance::Headline,
                Confidence::Unsupported,
                "test fixture",
            ),
            ComponentConfidence::new(
                "records/other.dbr",
                "energy stream",
                Relevance::Supporting,
                Confidence::Approximate,
                "test fixture",
            ),
        ]);
        let rendered = report.render();
        assert!(rendered.contains("confidence: absolute unsupported / relative unsupported"));
        assert!(rendered.contains("records/example.dbr | cooldown charges | headline"));
        assert!(rendered.contains("records/other.dbr | energy stream | supporting"));
        assert!(rendered.contains("test fixture"));
    }

    #[test]
    fn render_shows_cancelling_terms_stay_listed() {
        let report = ConfidenceReport::new(vec![
            ComponentConfidence::new(
                "records/example.dbr",
                "pet summon uptime",
                Relevance::Headline,
                Confidence::Approximate,
                "test fixture",
            )
            .cancels(),
        ]);
        let rendered = report.render();
        assert!(rendered.contains("absolute approximate / relative capture-validated"));
        assert!(rendered.contains("pet summon uptime"));
    }
}
