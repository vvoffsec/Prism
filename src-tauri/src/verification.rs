//! Fixed adapter definitions. Suggestions and disclosures are inventory metadata.
#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(not(feature = "webview"))]
pub mod discovery;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    CargoFmt,
    CargoCheck,
    CargoTest,
    Node,
    Jest,
    Vitest,
    Playwright,
    Blood,
    NativeBuild,
    Sampler,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Baseline,
    Publication,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preparation {
    None,
    NpmOffline,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub key: String,
    pub version: u32,
    pub kind: Kind,
    pub argv: Vec<String>,
    pub cwd: String,
    pub stage: Stage,
    pub scope: Vec<String>,
    pub setup: String,
    pub preparation: Preparation,
    pub blocked: Option<String>,
}

fn contains(root: &str, path: &str) -> bool {
    root == "." || path == root || path.strip_prefix(root).is_some_and(|p| p.starts_with('/'))
}

fn runner_config(path: &str) -> Option<Kind> {
    let name = path.rsplit('/').next()?;
    match name.split_once(".config.")?.0 {
        "jest" | "babel" => Some(Kind::Jest),
        "vitest" | "vite" => Some(Kind::Vitest),
        "playwright" => Some(Kind::Playwright),
        "node" => Some(Kind::Node),
        _ => None,
    }
}

impl Check {
    // Project coverage is broader than the literal argv entries Node runs.
    fn node_entry(&self, path: &str) -> bool {
        if self.kind != Kind::Node {
            return false;
        }
        let relative = if self.cwd == "." {
            path
        } else if let Some(relative) = path
            .strip_prefix(&self.cwd)
            .and_then(|s| s.strip_prefix('/'))
        {
            relative
        } else {
            return false;
        };
        self.argv
            .iter()
            .skip(2)
            .any(|arg| arg.strip_prefix("./").unwrap_or(arg) == relative)
    }

    pub fn applies(&self, path: &str) -> bool {
        self.scope.iter().any(|root| contains(root, path))
    }
}

#[derive(Default)]
pub struct Root {
    pub notes: Vec<String>,
    pub malformed: bool,
}

#[derive(Default)]
pub struct Inventory {
    pub head: String,
    pub roots: BTreeMap<String, Root>,
    pub checks: Vec<Check>,
    pub suggested: BTreeSet<String>,
    pub inputs: BTreeMap<String, BTreeMap<String, String>>,
    files: BTreeSet<String>,
}

impl Inventory {
    pub(crate) fn has_file(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    fn owner<'a>(&self, path: &'a str) -> Option<&'a str> {
        let mut dir = path;
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if self.roots.contains_key(parent) {
                return Some(parent);
            }
            dir = parent;
        }
        self.roots.contains_key(".").then_some(".")
    }

    /// Pass both names of renames. A removed owner still needs a decision.
    pub fn gaps(&self, current: &Self, paths: &[&str], chosen: &[Check]) -> Vec<String> {
        let mut gaps = BTreeSet::new();
        for inv in [self, current] {
            for &path in paths {
                if !inv.files.contains(path) {
                    continue;
                }
                let Some(owner) = inv.owner(path) else {
                    continue;
                };
                if inv.roots[owner].malformed
                    || !chosen.iter().any(|c| {
                        c.blocked.is_none()
                            && current.checks.contains(c)
                            && c.scope.iter().any(|p| {
                                p == owner || (p == path && inv.owner(p) == current.owner(p))
                            })
                    })
                {
                    gaps.insert(owner.to_owned());
                }
            }
        }
        gaps.into_iter().collect()
    }
}
pub mod audit;
#[cfg(not(feature = "webview"))]
pub mod queue;
#[cfg(not(feature = "webview"))]
pub mod run;
pub mod state;
#[cfg(not(feature = "webview"))]
pub mod storage;
#[cfg(not(feature = "webview"))]
pub mod targets;
#[cfg(all(test, not(feature = "webview")))]
mod verification_targets;
