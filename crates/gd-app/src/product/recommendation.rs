//! Decision facts for an already accepted improvement candidate.
//!
//! This projection neither selects candidates nor attributes a metric change to
//! an individual edit. An absent physical row is not evidence of non-ownership.

use gd_model::build_spec::CandidateBuild;
use gd_model::inventory::OwnedItemInstance;
use gd_model::items::{SLOTS, Slot};
use gd_search::delta::{ChangeCost, ConfidenceDelta, MetricDeltas, StructuralDelta};

use super::{ProductAlternative, ProductAssumptions, ProductInspection};

#[derive(Debug, Clone)]
pub struct RecommendationSummary {
    /// Whole-build comparisons, including unavailable metrics and their direction.
    pub benefit: MetricDeltas,
    /// All modeled structural changes, without per-change causal claims.
    pub changes: StructuralDelta,
    pub change_counts: ChangeCost,
    /// Changed equipped slots and the evidence available for each candidate item.
    pub physical: Vec<PhysicalRequirement>,
    pub confidence: ConfidenceDelta,
    pub assumptions: ProductAssumptions,
    pub currency_cost: CurrencyCost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrencyCost {
    /// Neither a currency price nor an acquisition cost is supplied by the model.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysicalRequirement {
    pub slot: Slot,
    pub base_record: String,
    pub availability: PhysicalAvailability,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PhysicalAvailability {
    /// The physical copy and its complete equipped layers are source-backed.
    ExactOwned(OwnedItemInstance),
    /// No exact physical copy was supplied. Ownership and acquisition are unknown.
    Unknown,
}

impl RecommendationSummary {
    pub fn from_alternative(
        alternative: &ProductAlternative,
        baseline: &ProductInspection,
        assumptions: &ProductAssumptions,
    ) -> Self {
        let delta = &alternative.delta;
        Self {
            benefit: delta.metrics.clone(),
            changes: delta.structural.clone(),
            change_counts: delta.change_cost.clone(),
            physical: physical_requirements(&baseline.candidate, &alternative.inspection.candidate),
            confidence: delta.confidence.clone(),
            assumptions: assumptions.clone(),
            currency_cost: CurrencyCost::Unavailable,
        }
    }
}

fn physical_requirements(
    current: &CandidateBuild,
    candidate: &CandidateBuild,
) -> Vec<PhysicalRequirement> {
    let before = &current.build.gear;
    let after = &candidate.build.gear;
    // Candidate validation checks source fingerprints, distinct exact rows, and
    // agreement of every physical layer with the canonical build.
    let valid_provenance = candidate.validate().is_ok();
    SLOTS
        .iter()
        .copied()
        .filter_map(|slot| {
            let changed = before.items.get(&slot) != after.items.get(&slot)
                || before.prefix.get(&slot) != after.prefix.get(&slot)
                || before.suffix.get(&slot) != after.suffix.get(&slot)
                || before.ascended.get(&slot) != after.ascended.get(&slot)
                || before.component.get(&slot) != after.component.get(&slot)
                || before.augment.get(&slot) != after.augment.get(&slot)
                || (slot == Slot::Relic && before.relic_bonus != after.relic_bonus)
                || current.build.rolls.get(slot.name()) != candidate.build.rolls.get(slot.name())
                || current.owned_items.get(&slot) != candidate.owned_items.get(&slot);
            if !changed {
                return None;
            }
            let base_record = after.items.get(&slot)?.clone();
            let availability = match candidate
                .owned_items
                .get(&slot)
                .filter(|_| valid_provenance)
            {
                Some(item) => PhysicalAvailability::ExactOwned(item.clone()),
                None => PhysicalAvailability::Unknown,
            };
            Some(PhysicalRequirement {
                slot,
                base_record,
                availability,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::build_spec::Build;
    use gd_model::inventory::InventorySource;
    use std::collections::BTreeMap;

    fn item(source: InventorySource, base: &str) -> OwnedItemInstance {
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: 0,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
            is_hardcore: None,
            mod_name: None,
        }
    }

    #[test]
    fn hypothetical_item_availability_is_unknown() {
        let baseline = CandidateBuild::new(Build::default());
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "new".into());
        let requirements = physical_requirements(&baseline, &CandidateBuild::new(build));
        assert_eq!(requirements.len(), 1);
        assert_eq!(requirements[0].availability, PhysicalAvailability::Unknown);
    }

    #[test]
    fn exact_physical_copy_is_retained_even_if_build_records_match() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "hat".into());
        let baseline = CandidateBuild::new(build.clone());
        let source = InventorySource::SaveStash {
            save_sha256: "sha".into(),
            tab: 0,
            index: 1,
        };
        let row = item(source, "hat");
        let candidate = CandidateBuild::from_owned(
            build,
            BTreeMap::from([(Slot::Head, row.clone())]),
            BTreeMap::from([("player.gdc".into(), "sha".into())]),
        )
        .unwrap();
        let requirements = physical_requirements(&baseline, &candidate);
        assert_eq!(requirements.len(), 1);
        assert_eq!(
            requirements[0].availability,
            PhysicalAvailability::ExactOwned(row)
        );
    }

    #[test]
    fn changed_addon_without_physical_evidence_is_unknown() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "hat".into());
        let baseline = CandidateBuild::new(build.clone());
        build.gear.component.insert(Slot::Head, "component".into());
        let requirements = physical_requirements(&baseline, &CandidateBuild::new(build));
        assert_eq!(requirements.len(), 1);
        assert_eq!(requirements[0].availability, PhysicalAvailability::Unknown);
    }
}
