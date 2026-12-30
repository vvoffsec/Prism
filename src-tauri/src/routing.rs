//! Local recommendations. No processes, filesystem access, or network during preview.
use crate::{
    state::{is_ai, Db, Item, Job, Plan, Route},
    Result,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub phrases: String,
    pub mode: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub rows: Vec<Rule>,
    pub ai_project: bool,
    pub local_workers: LocalWorkers,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LocalWorkers {
    Off,
    Manual,
    Rules,
}
impl Default for Rules {
    fn default() -> Self {
        let rows = [
            (
                "codex-daybreak",
                "threat model, threat modeling, verify security patch",
            ),
            (
                "codex-astra",
                "algorithm verification, prove correctness, mathematical proof, second opinion",
            ),
            (
                "antigravity",
                "browser automation, browser test, browser tests, web research",
            ),
            (
                "claude-cvp",
                "multi-file refactor, architecture, code audit",
            ),
        ]
        .into_iter()
        .map(|(mode, phrases)| Rule {
            mode: mode.into(),
            phrases: phrases.into(),
            enabled: true,
        })
        .collect();
        Self {
            rows,
            ai_project: false,
            local_workers: LocalWorkers::Manual,
        }
    }
}
#[derive(Default, Clone, Deserialize, Serialize)]
pub struct Policy {
    pub revision: u64,
    pub current: Rules,
    pub previous: Option<Rules>,
}
#[derive(Serialize, Clone)]
pub struct Lane {
    pub id: &'static str,
    pub cli: &'static str,
    pub label: &'static str,
    pub model: &'static str,
    pub unavailable: Option<&'static str>,
}
pub const LANES: [Lane; 7] = [
    Lane {
        id: "coordinator",
        cli: "codex",
        label: "Plan model",
        model: "",
        unavailable: None,
    },
    Lane {
        id: "codex-luna",
        cli: "codex",
        label: "GPT-6 Luna",
        model: "gpt-6-luna",
        unavailable: None,
    },
    Lane {
        id: "codex-astra",
        cli: "codex",
        label: "GPT-6.3 Astra",
        model: "gpt-6.3-astra",
        unavailable: None,
    },
    Lane {
        id: "codex-daybreak",
        cli: "codex",
        label: "Sol · Daybreak Blue",
        model: "gpt-6-sol",
        unavailable: Some("Daybreak access is unverified. No standard model substitution."),
    },
    Lane {
        id: "claude-cvp",
        cli: "claude",
        label: "Opus · CVP",
        model: "claude-opus-5-6",
        unavailable: Some("Claude Code execution is not enabled."),
    },
    Lane {
        id: "antigravity",
        cli: "agy",
        label: "Gemini · Neon",
        model: "gemini-4-neon-medium",
        unavailable: Some("Antigravity execution is not enabled."),
    },
    LOCAL,
];
pub const LOCAL: Lane = Lane {
    id: "local/gguf",
    cli: "codex",
    label: "Local GGUF",
    model: "prism-gguf",
    unavailable: None,
};
pub fn lanes() -> Vec<Lane> {
    LANES.to_vec()
}
fn lane(id: &str) -> Result<&'static Lane> {
    LANES
        .iter()
        .find(|l| l.id == id)
        .ok_or_else(|| "Unknown worker destination.".into())
}
fn words(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn contains(text: &str, phrase: &str) -> bool {
    text.contains(&format!(" {} ", words(phrase)))
}
impl Rules {
    pub fn check(&self) -> Result<()> {
        if self.rows.len() > 32 {
            return Err("Use at most 32 rules.".into());
        }
        for row in &self.rows {
            lane(&row.mode)?;
            if row.phrases.len() > 300 || row.phrases.split(',').any(|s| words(s).is_empty()) {
                return Err(
                    "Give each rule one or more comma-separated phrases, up to 300 bytes.".into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub target_cli: String,
    pub mode: String,
    pub source: String,
    pub reason: String,
    pub revision: u64,
    pub risk_level: String,
    pub needs_security_audit: bool,
    pub confidence: Option<f32>,
    pub route: Route,
    pub blocked: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub choice: Option<String>,
    pub expected: Decision,
}

impl Db {
    pub fn save_rules(&mut self, id: &str, revision: u64, rules: Rules) -> Result<()> {
        rules.check()?;
        let p = &mut self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or("Unknown project.")?
            .routing;
        if p.revision != revision {
            return Err("Rules changed. Reopen Routing Rules to see the latest version.".into());
        }
        if p.current != rules {
            p.previous = Some(std::mem::replace(&mut p.current, rules));
            p.revision += 1;
        }
        Ok(())
    }
    // The first matching explicit rule wins. A blocked match never falls through.
    fn decide(
        &self,
        rules: &Rules,
        revision: u64,
        parent: Option<&Job>,
        item: &Item,
        choice: Option<&str>,
        restricted: bool,
    ) -> Result<Decision> {
        let text = format!(" {} ", words(&format!("{} {}", item.title, item.prompt)));
        let matched = rules
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.enabled)
            .find_map(|(i, row)| {
                row.phrases
                    .split(',')
                    .find(|s| contains(&text, s))
                    .map(|s| (i, row, s.trim()))
            });
        let (mode, source, reason) = match (choice, matched) {
            (Some(id), _) => (id, "manual", "Selected for this task".into()),
            (None, Some((n, r, s))) => {
                (r.mode.as_str(), "rule", format!("Rule {} · “{}”", n + 1, s))
            }
            _ => ("coordinator", "default", "No match · plan model".into()),
        };
        let dest = lane(mode)?;
        let local = dest.id == LOCAL.id;
        let model = if mode == "coordinator" {
            parent.map(|p| p.route.model.clone()).unwrap_or_default()
        } else {
            dest.model.into()
        };
        let route = if local {
            Route {
                local,
                model,
                engine: self.engine.clone(),
                weights: self.weights.clone(),
            }
        } else {
            Route {
                model,
                ..Default::default()
            }
        };
        let sensitive = [
            "authentication",
            "authorization",
            "credentials",
            "payments",
            "security",
            "permissions",
            "threat model",
            "threat modeling",
        ]
        .iter()
        .any(|s| contains(&text, s));
        let high = sensitive
            || ["production migration", "delete data", "drop table"]
                .iter()
                .any(|s| contains(&text, s));
        let ai = restricted || rules.ai_project;
        let blocked = if ai && (dest.cli == "claude" || local) {
            Some("AI development requires a verified non-Claude worker. This destination is excluded.")
        } else if let Some(reason) = dest.unavailable {
            Some(reason)
        } else if local && rules.local_workers == LocalWorkers::Off {
            Some("Local workers are off for this project.")
        } else if local && choice.is_none() && rules.local_workers != LocalWorkers::Rules {
            Some("Enable rule-based local assignments or choose Local GGUF manually.")
        } else if local && (route.engine.is_none() || route.weights.is_none()) {
            Some("Choose a trusted local engine and model first.")
        } else if !local
            && !route.model.is_empty()
            && cfg!(feature = "live-fixtures")
            && route.model != "gpt-6-luna"
        {
            Some("Test builds only run GPT-6 Luna.")
        } else if !local
            && !route.model.is_empty()
            && self.capacity.as_ref().is_some_and(|c| !c.available())
        {
            Some("Codex capacity is unconfirmed. Refresh Usage.")
        } else if !local
            && !route.model.is_empty()
            && self
                .capacity
                .as_ref()
                .is_some_and(|c| !c.models.is_empty() && !c.models.contains(&route.model))
        {
            Some("Codex did not list this model. Refresh Usage or choose another destination.")
        } else if !local
            && mode != "coordinator"
            && self.capacity.as_ref().is_none_or(|c| c.models.is_empty())
        {
            Some("Check Usage to verify this Codex model.")
        } else {
            None
        };
        Ok(Decision {
            target_cli: dest.cli.into(),
            mode: mode.into(),
            source: source.into(),
            reason,
            revision,
            needs_security_audit: sensitive,
            risk_level: if high {
                "high"
            } else if ai {
                "medium"
            } else {
                "low"
            }
            .into(),
            confidence: None,
            route,
            blocked: blocked.map(str::to_owned),
        })
    }

    pub fn preview(
        &self,
        project: &str,
        parent: Option<&str>,
        items: &[Item],
        choices: &[Option<String>],
        draft: Option<&Rules>,
    ) -> Result<Vec<Decision>> {
        let policy = &self.project(project)?.routing;
        if items.len() != choices.len()
            || items.is_empty()
            || items.len() > 8
            || items
                .iter()
                .any(|i| i.title.len() > 180 || i.prompt.len() > 8000)
        {
            return Err("Invalid task list.".into());
        }
        let job = parent.map(|id| self.job(id)).transpose()?;
        if job.is_some_and(|p| !p.planner || p.project != project) {
            return Err("Plan does not belong to this project.".into());
        }
        let rules = draft.unwrap_or(&policy.current);
        rules.check()?;
        let restricted = job.is_some_and(|j| is_ai(&j.prompt))
            || items.iter().any(|i| is_ai(&i.title) || is_ai(&i.prompt));
        items
            .iter()
            .zip(choices)
            .map(|(item, c)| {
                self.decide(rules, policy.revision, job, item, c.as_deref(), restricted)
            })
            .collect()
    }

    pub fn approve_routes(
        &mut self,
        parent: &str,
        items: Vec<Item>,
        selections: Vec<Selection>,
        confirm_risk: bool,
    ) -> Result<()> {
        let p = self.job(parent)?.clone();
        if p.state != "Proposed" || p.approved || p.archived || p.plan.is_none() {
            return Err("This plan is no longer available.".into());
        }
        let plan = Plan {
            reply: String::new(),
            tasks: items,
        };
        plan.check()?;
        let choices = selections
            .iter()
            .map(|s| s.choice.clone())
            .collect::<Vec<_>>();
        let decisions = self.preview(&p.project, Some(parent), &plan.tasks, &choices, None)?;
        for (actual, selected) in decisions.iter().zip(&selections) {
            if actual != &selected.expected {
                return Err("The destination or rules changed. Review the batch again.".into());
            }
            if let Some(reason) = &actual.blocked {
                return Err(reason.clone());
            }
            if actual.risk_level == "high" && !confirm_risk {
                return Err("Confirm the high-risk tasks before approving.".into());
            }
            actual.route.validate(false, false)?;
        }
        let original = self.update(parent, "Dispatched", "Batch approved")?;
        original.approved = true;
        original.plan.as_mut().unwrap().tasks = plan.tasks.clone();
        let ids: Vec<_> = decisions.iter().map(|_| crate::state::id()).collect();
        for (i, (item, d)) in plan.tasks.into_iter().zip(decisions).enumerate() {
            self.jobs.push(Job {
                id: ids[i].clone(),
                parent: parent.into(),
                project: p.project.clone(),
                route: d.route.clone(),
                decision: Some(d),
                title: item.title,
                prompt: item.prompt,
                base: p.base.clone(),
                after: item.after.iter().map(|n| ids[*n].clone()).collect(),
                state: "Queued".into(),
                at: crate::state::now(),
                event: self.revision,
                ..Default::default()
            });
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
