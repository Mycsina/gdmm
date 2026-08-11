use serde::{Deserialize, Serialize};

pub const CUMULATIVE_BUDGETS_SECONDS: [u64; 6] = [1, 5, 15, 60, 300, 900];
pub const INCREMENTAL_BUDGETS_SECONDS: [u64; 6] = [1, 4, 10, 45, 240, 600];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmStartBudgetStep {
    pub cumulative_seconds: u64,
    pub incremental_seconds: u64,
    pub parent_cumulative_seconds: Option<u64>,
}

impl WarmStartBudgetStep {
    pub fn for_cumulative(cumulative_seconds: u64) -> Result<Self, String> {
        let index = CUMULATIVE_BUDGETS_SECONDS
            .iter()
            .position(|budget| *budget == cumulative_seconds)
            .ok_or_else(|| {
                format!(
                    "unsupported cumulative budget {cumulative_seconds}; expected one of {}",
                    display_budgets()
                )
            })?;
        Ok(Self {
            cumulative_seconds,
            incremental_seconds: INCREMENTAL_BUDGETS_SECONDS[index],
            parent_cumulative_seconds: index
                .checked_sub(1)
                .map(|parent| CUMULATIVE_BUDGETS_SECONDS[parent]),
        })
    }
}

/// A nonempty prefix of the locked cumulative warm-start schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmStartBudgetPlan {
    steps: Vec<WarmStartBudgetStep>,
}

impl WarmStartBudgetPlan {
    pub fn new(cumulative_budgets: &[u64]) -> Result<Self, String> {
        if cumulative_budgets.is_empty() {
            return Err("warm-start budget plan must not be empty".to_string());
        }
        let expected = &CUMULATIVE_BUDGETS_SECONDS[..cumulative_budgets.len().min(6)];
        if cumulative_budgets.len() > CUMULATIVE_BUDGETS_SECONDS.len()
            || cumulative_budgets != expected
        {
            return Err(format!(
                "warm-start budgets must be a nonempty prefix of {}; got {:?}",
                display_budgets(),
                cumulative_budgets
            ));
        }
        let steps = cumulative_budgets
            .iter()
            .copied()
            .map(WarmStartBudgetStep::for_cumulative)
            .collect::<Result<_, _>>()?;
        Ok(Self { steps })
    }

    pub fn steps(&self) -> &[WarmStartBudgetStep] {
        &self.steps
    }

    /// Search seconds the plan allocates: the sum of the incremental
    /// allocations (1, 4, 10, 45, 240, 600 for the full lineage: 900).
    pub fn allocated_seconds(&self) -> u64 {
        self.steps.iter().map(|step| step.incremental_seconds).sum()
    }

    /// The plan's final cumulative budget (900 for the full lineage).
    pub fn last_cumulative_seconds(&self) -> u64 {
        self.steps
            .last()
            .expect("warm-start plans are never empty")
            .cumulative_seconds
    }
}

/// The predeclared independent cold-start controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ColdStartBudget(u64);

impl ColdStartBudget {
    pub const ALLOWED_SECONDS: [u64; 2] = [60, 900];

    pub fn new(seconds: u64) -> Result<Self, String> {
        if !Self::ALLOWED_SECONDS.contains(&seconds) {
            return Err(format!(
                "cold-start controls are predeclared only at 60 and 900 seconds, got {seconds}"
            ));
        }
        Ok(Self(seconds))
    }

    pub fn seconds(self) -> u64 {
        self.0
    }
}

fn display_budgets() -> String {
    CUMULATIVE_BUDGETS_SECONDS
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_schedule_has_the_declared_increments_and_parents() {
        let plan = WarmStartBudgetPlan::new(&CUMULATIVE_BUDGETS_SECONDS).unwrap();
        assert_eq!(
            plan.steps()
                .iter()
                .map(|step| step.incremental_seconds)
                .collect::<Vec<_>>(),
            INCREMENTAL_BUDGETS_SECONDS
        );
        assert_eq!(plan.steps()[0].parent_cumulative_seconds, None);
        assert_eq!(plan.steps()[5].parent_cumulative_seconds, Some(300));
        assert_eq!(
            plan.steps()
                .iter()
                .map(|step| step.incremental_seconds)
                .sum::<u64>(),
            900
        );
    }

    #[test]
    fn warm_start_schedule_rejects_skips_reordering_and_unknown_budgets() {
        for invalid in [
            &[][..],
            &[1, 15][..],
            &[5, 15][..],
            &[1, 5, 5][..],
            &[1, 5, 14][..],
        ] {
            assert!(
                WarmStartBudgetPlan::new(invalid).is_err(),
                "accepted {invalid:?}"
            );
        }
        assert!(WarmStartBudgetPlan::new(&[1, 5, 15, 60]).is_ok());
    }

    #[test]
    fn locked_schedule_and_increments_are_pinned_literally() {
        assert_eq!(CUMULATIVE_BUDGETS_SECONDS, [1, 5, 15, 60, 300, 900]);
        assert_eq!(INCREMENTAL_BUDGETS_SECONDS, [1, 4, 10, 45, 240, 600]);
    }

    #[test]
    fn completed_lineage_consumes_900_search_seconds_per_seed() {
        let plan = WarmStartBudgetPlan::new(&CUMULATIVE_BUDGETS_SECONDS).unwrap();
        assert_eq!(plan.allocated_seconds(), 900);
        assert_eq!(plan.last_cumulative_seconds(), 900);
        let sum_of_cumulatives: u64 = CUMULATIVE_BUDGETS_SECONDS.iter().sum();
        assert_eq!(sum_of_cumulatives, 1_281);
        assert_ne!(sum_of_cumulatives, 900);
    }

    #[test]
    fn cold_start_controls_are_explicit() {
        assert!(ColdStartBudget::new(60).is_ok());
        assert!(ColdStartBudget::new(900).is_ok());
        assert!(ColdStartBudget::new(300).is_err());
    }
}
