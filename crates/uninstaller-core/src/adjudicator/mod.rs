pub mod jev;

use crate::model::{AdjudicationInfo, AppEntry, LeftoverItem, RiskLevel};

/// Pluggable post-scan decision engine that scores discovered leftovers and
/// classifies deletion safety.
pub trait LeftoverAdjudicator: Send + Sync {
    fn name(&self) -> &'static str;
    fn adjudicate(&self, app: &AppEntry, items: &mut [LeftoverItem]);
}

/// Zero-latency, 100% offline deterministic adjudicator used by default and as a
/// fallback whenever cloud adjudication is disabled or unreachable.
pub struct DeterministicAdjudicator;

impl LeftoverAdjudicator for DeterministicAdjudicator {
    fn name(&self) -> &'static str {
        "Local Heuristics"
    }

    fn adjudicate(&self, _app: &AppEntry, items: &mut [LeftoverItem]) {
        for item in items {
            if item.adjudication.is_some() {
                continue;
            }
            let prob = match item.risk {
                RiskLevel::Safe => 0.96,
                RiskLevel::Uncertain => 0.65,
                RiskLevel::SharedComponent => 0.25,
                RiskLevel::SystemCritical => 0.01,
            };
            item.adjudication = Some(AdjudicationInfo {
                provider: self.name().into(),
                belongs_probability: prob,
                risk: item.risk,
                note: item.reason.clone(),
            });
            item.selected = item.risk.default_selected();
        }
    }
}
