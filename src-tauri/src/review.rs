//! Immutable review packets are distinct from author chat and project memory.
use crate::{state::*, Result};
use serde::{Deserialize, Serialize};
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub snapshot: String,
    pub path: String,
    pub side: String,
    pub line: usize,
    pub text: String,
    pub at: u64,
    pub sent: Option<u64>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Record {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub round: String,
    pub snapshot: String,
    pub files: Vec<String>,
    pub created: u64,
    pub author_publisher: String,
    pub reviewer_publisher: String,
    pub findings: String,
    pub disposition: String,
    pub decided: Option<u64>,
}
impl Record {
    pub fn independent(&self) -> bool {
        !self.author_publisher.is_empty()
            && !self.reviewer_publisher.is_empty()
            && self.author_publisher != self.reviewer_publisher
    }
}
pub fn publisher(route: &Route, local: &str) -> String {
    if route.local {
        return match local.trim().to_ascii_lowercase().as_str() {
            "openai" | "open ai" => "OpenAI",
            "anthropic" => "Anthropic",
            "google" | "deepmind" | "google deepmind" => "Google",
            "alibaba" | "qwen" => "Alibaba",
            "meta" => "Meta",
            "mistral" | "mistral ai" => "Mistral",
            "deepseek" => "DeepSeek",
            "microsoft" => "Microsoft",
            "ibm" => "IBM",
            "nvidia" => "NVIDIA",
            _ => "",
        }
        .into();
    }
    match route.cli() {
        "codex" => "OpenAI",
        "claude" => "Anthropic",
        "agy" => "Google",
        _ => "",
    }
    .into()
}
fn weights(route: &Route) -> Option<&str> {
    route
        .fingerprint
        .as_deref()
        .map(|s| s.rsplit(':').next().unwrap_or(s))
}
pub fn validate_job(d: &Db, j: &Job) -> Result<()> {
    if j.candidate.is_some() {
        if j.session.is_some() {
            return Err("Combined review requires a fresh session.".into());
        }
        #[cfg(feature = "webview")]
        return Err("Open the native app to validate combined reviews.".into());
        #[cfg(not(feature = "webview"))]
        return integration::validate(d, j);
    }
    let Some(r) = &j.review else { return Ok(()) };
    let author = d.job(&j.parent)?;
    let project = d.project(&j.project)?;
    if j.planner
        || author.planner
        || author.review.is_some()
        || j.project != author.project
        || author.base != j.base
        || !j.memory.is_empty()
        || j.followup.is_some()
        || j.session.is_some()
        || !j.after.is_empty()
        || r.files.is_empty()
        || r.snapshot.is_empty()
    {
        return Err("Review needs a fresh session at the author's original base.".into());
    }
    let restricted = panel::restricted(d, project, author, &j.prompt);
    if !j.route.local && (panel::local_only(d, author) || crate::routing::local_only(&j.prompt)) {
        return Err("Keep this review local.".into());
    }
    let panel = !r.round.is_empty();
    if panel {
        panel::policy(d, author, &j.route)?;
    } else if !j.route.local
        && !matches!(j.route.model.as_str(), "gpt-6-luna" | crate::quota::CLAUDE)
    {
        return Err("No verified read-only adapter for this reviewer.".into());
    }
    if author.route.local && j.route.local && weights(&author.route) == weights(&j.route) {
        return Err("Choose a different local model.".into());
    }
    if r.author_publisher != publisher(&author.route, &r.author_publisher)
        || r.reviewer_publisher != publisher(&j.route, &r.reviewer_publisher)
    {
        return Err("Publisher mismatch.".into());
    }
    if restricted && (r.author_publisher == "Anthropic" || r.reviewer_publisher == "Anthropic") {
        return Err("Claude is excluded for AI work.".into());
    }
    if !panel && !r.author_publisher.is_empty() && r.author_publisher == r.reviewer_publisher {
        return Err("The reviewer must come from a different publisher.".into());
    }
    if !panel && !author.route.local && !j.route.local && author.route.cli() == j.route.cli() {
        return Err("Choose a different provider.".into());
    }
    if j.route.local {
        if project.routing.current.local_workers == crate::routing::LocalWorkers::Off
            || j.route.fingerprint.is_none()
            || !d.profiles.iter().any(|p| p.route == j.route)
        {
            return Err("Choose an enabled local profile.".into());
        }
    } else if j.route.cli() == "claude" && !d.claude_enabled {
        return Err("Claude Code is disabled.".into());
    }
    j.route.validate(restricted, false)
}

pub mod diff;
pub mod integration;
pub mod panel;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviews_require_independence_and_fresh_context() {
        let mut db = Db {
            claude_enabled: true,
            ..Default::default()
        };
        db.projects.push(Project {
            id: "p".into(),
            ..Default::default()
        });
        db.jobs.push(Job {
            id: "source".into(),
            project: "p".into(),
            base: "base".into(),
            route: Route {
                model: crate::quota::GEMINI.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let mut j = Job {
            parent: "source".into(),
            project: "p".into(),
            base: "base".into(),
            route: Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            review: Some(Record {
                files: vec!["a".into()],
                snapshot: "snapshot".into(),
                author_publisher: "Google".into(),
                reviewer_publisher: "OpenAI".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(validate_job(&db, &j).is_ok());
        j.memory = "private".into();
        assert!(validate_job(&db, &j).is_err());
        j.memory.clear();
        j.session = Some("old".into());
        assert!(validate_job(&db, &j).is_err());
        j.session = None;
        j.base = "other".into();
        assert!(validate_job(&db, &j).is_err());
        j.base = "base".into();
        db.jobs[0].route.local = true;
        assert!(validate_job(&db, &j).is_err());
        db.jobs[0].route.local = false;
        db.jobs[0].route.model = "gpt-6-sol".into();
        assert!(validate_job(&db, &j).is_err());
        j.review.as_mut().unwrap().author_publisher = "OpenAI".into();
        assert!(validate_job(&db, &j).is_err());
        j.route.model = crate::quota::CLAUDE.into();
        j.review.as_mut().unwrap().reviewer_publisher = "Anthropic".into();
        assert!(validate_job(&db, &j).is_ok());
        db.projects[0].routing.current.ai_project = true;
        assert!(validate_job(&db, &j).is_err());
        let r = Route {
            local: true,
            ..Default::default()
        };
        assert_eq!(publisher(&r, "Qwen"), "Alibaba");
        assert_eq!(publisher(&r, "gguf"), "");
        assert!(!Record {
            author_publisher: "OpenAI".into(),
            ..Default::default()
        }
        .independent());
    }
}
