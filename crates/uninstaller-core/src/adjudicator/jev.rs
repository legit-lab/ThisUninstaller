use crate::adjudicator::{DeterministicAdjudicator, LeftoverAdjudicator};
use crate::model::{AdjudicationInfo, AppEntry, LeftoverItem, RiskLevel};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const DEFAULT_JEV_ENDPOINT: &str = "https://api.typesafe.ai/v1/decisions";

/// User configuration for optional TypeSafe AI Jev ("System One") adjudication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JevConfig {
    pub enabled: bool,
    pub endpoint: String,
    pub api_key: String,
    /// Minimum calibrated probability required before a candidate can be auto-checked.
    pub auto_select_threshold: f32,
    pub timeout_ms: u64,
}

impl Default for JevConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: DEFAULT_JEV_ENDPOINT.to_string(),
            api_key: String::new(),
            auto_select_threshold: 0.90,
            timeout_ms: 4000,
        }
    }
}

impl JevConfig {
    pub fn is_ready(&self) -> bool {
        self.enabled && !self.endpoint.trim().is_empty() && !self.api_key.trim().is_empty()
    }
}

/// TypeSafe AI Jev adjudicator.
///
/// Only evaluates ambiguous or non-trivial candidates in parallel using typed
/// questions (`belongs_to_app`, `deletion_risk`), masking all local usernames/paths
/// before transmission and falling back cleanly to `DeterministicAdjudicator` on error.
pub struct JevAdjudicator {
    config: JevConfig,
}

impl JevAdjudicator {
    pub fn new(config: JevConfig) -> Self {
        Self { config }
    }

    fn evaluate_candidate(&self, app: &AppEntry, item: &LeftoverItem) -> Option<AdjudicationInfo> {
        let masked_path = redact_pii_path(&item.display_path);
        let payload = serde_json::json!({
            "context": {
                "app_name": app.display_name,
                "publisher": app.publisher,
                "app_source": app.source.label(),
                "candidate_kind": item.kind.label(),
                "candidate_path": masked_path,
                "local_reason": item.reason,
            },
            "questions": [
                {
                    "id": "belongs_to_app",
                    "type": "boolean",
                    "prompt": "Does this leftover file, folder, or registry entry belong exclusively to the uninstalled application?"
                },
                {
                    "id": "deletion_risk",
                    "type": "enum",
                    "options": ["Safe", "SharedComponent", "Uncertain", "SystemCritical"],
                    "prompt": "Classify the risk of deleting this item after uninstalling the application."
                }
            ]
        });

        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(self.config.timeout_ms.max(500)))
            .build();

        let response = agent
            .post(self.config.endpoint.trim())
            .set(
                "Authorization",
                &format!("Bearer {}", self.config.api_key.trim()),
            )
            .set("Content-Type", "application/json")
            .send_json(payload)
            .ok()?;

        let body: serde_json::Value = response.into_json().ok()?;
        parse_jev_response(&body)
    }
}

impl LeftoverAdjudicator for JevAdjudicator {
    fn name(&self) -> &'static str {
        "TypeSafe Jev"
    }

    fn adjudicate(&self, app: &AppEntry, items: &mut [LeftoverItem]) {
        if !self.config.is_ready() {
            DeterministicAdjudicator.adjudicate(app, items);
            return;
        }

        let threshold = self.config.auto_select_threshold.clamp(0.50, 0.99);

        items.par_iter_mut().for_each(|item| {
            // Never override hard OS protection.
            if item.risk == RiskLevel::SystemCritical {
                item.selected = false;
                return;
            }

            if let Some(info) = self.evaluate_candidate(app, item) {
                // A score cannot establish ownership of user data or shared registry references.
                let require_review = item.risk != RiskLevel::Safe || item.env_path_entry.is_some();
                item.risk = if require_review && info.risk == RiskLevel::Safe {
                    RiskLevel::Uncertain
                } else {
                    info.risk
                };
                item.selected =
                    item.risk == RiskLevel::Safe && info.belongs_probability >= threshold;
                item.adjudication = Some(info);
            } else {
                // Graceful per-item fallback to offline baseline.
                let prob = match item.risk {
                    RiskLevel::Safe => 0.95,
                    RiskLevel::Uncertain => 0.65,
                    RiskLevel::SharedComponent => 0.25,
                    RiskLevel::SystemCritical => 0.01,
                };
                item.adjudication = Some(AdjudicationInfo {
                    provider: "Local (Jev offline)".into(),
                    belongs_probability: prob,
                    risk: item.risk,
                    note: item.reason.clone(),
                });
                item.selected = item.risk.default_selected();
            }
        });
    }
}

fn parse_jev_response(body: &serde_json::Value) -> Option<AdjudicationInfo> {
    let answers = body.get("answers").unwrap_or(body);

    let belongs_prob = answers
        .get("belongs_to_app")
        .and_then(|v| {
            v.get("probability")
                .or_else(|| v.get("true_probability"))
                .and_then(|p| p.as_f64())
                .or_else(|| v.as_f64())
        })
        .unwrap_or(0.5)
        .clamp(0.0, 1.0) as f32;

    let risk_str = answers
        .get("deletion_risk")
        .and_then(|v| {
            v.get("choice")
                .or_else(|| v.get("value"))
                .and_then(|s| s.as_str())
                .or_else(|| v.as_str())
        })
        .unwrap_or("Uncertain");

    let risk = match risk_str {
        "Safe" => RiskLevel::Safe,
        "SharedComponent" => RiskLevel::SharedComponent,
        "SystemCritical" => RiskLevel::SystemCritical,
        _ => RiskLevel::Uncertain,
    };

    Some(AdjudicationInfo {
        provider: "TypeSafe Jev".into(),
        belongs_probability: belongs_prob,
        risk,
        note: format!("Jev: {} ({:.0}%)", risk.label(), belongs_prob * 100.0),
    })
}

/// Redacts local usernames and profile paths before sending any candidate path
/// to an external decision service.
pub fn redact_pii_path(raw: &str) -> String {
    let mut out = raw.to_string();
    let replacements = [
        ("LOCALAPPDATA", "%LOCALAPPDATA%"),
        ("APPDATA", "%APPDATA%"),
        ("USERPROFILE", "%USERPROFILE%"),
        ("ProgramData", "%ProgramData%"),
        ("ProgramFiles(x86)", "%ProgramFiles(x86)%"),
        ("ProgramFiles", "%ProgramFiles%"),
    ];

    for (var, token) in replacements {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                out = replace_case_insensitive(&out, &val, token);
            }
        }
    }

    // Fallback generic redaction for `\Users\<name>\` segments even if env differs.
    redact_users_segment(&out)
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let hay_lower = haystack.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    if let Some(pos) = hay_lower.find(&needle_lower) {
        let mut out = String::with_capacity(haystack.len());
        out.push_str(&haystack[..pos]);
        out.push_str(replacement);
        out.push_str(&haystack[pos + needle.len()..]);
        out
    } else {
        haystack.to_string()
    }
}

fn redact_users_segment(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    if let Some(pos) = lower.find(r"\users\") {
        let after_users = pos + r"\users\".len();
        if let Some(next_slash) = path[after_users..].find('\\') {
            let mut out = String::with_capacity(path.len());
            out.push_str(&path[..after_users]);
            out.push_str("<USER>");
            out.push_str(&path[after_users + next_slash..]);
            return out;
        }
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_windows_usernames_in_paths() {
        let masked = redact_users_segment(r"C:\Users\alice\AppData\Local\Discord");
        assert_eq!(masked, r"C:\Users\<USER>\AppData\Local\Discord");
    }

    #[test]
    fn parses_calibrated_jev_decision() {
        let json = serde_json::json!({
            "answers": {
                "belongs_to_app": { "probability": 0.94 },
                "deletion_risk": { "choice": "Safe" }
            }
        });
        let info = parse_jev_response(&json).unwrap();
        assert_eq!(info.risk, RiskLevel::Safe);
        assert!((info.belongs_probability - 0.94).abs() < 0.001);
    }
}
