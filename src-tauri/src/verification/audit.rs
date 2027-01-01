use super::{state::*, Kind};
use crate::review::diff::Snapshot;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const STREAM_LIMIT: usize = 2 * 1024 * 1024;
const MAX_NAMES: usize = 2048;
#[derive(Default)]
pub struct Output<'a> {
    pub stdout: &'a [u8],
    pub stderr: &'a [u8],
    pub success: bool,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

// Cargo may print paths relative to its crate. Resolve a single unambiguous
// suffix only after checking for an exact match. Never guess absolute paths.
fn location(text: &str, tracked: &BTreeSet<String>) -> Option<(String, u32)> {
    let mut relative = None;
    let exact = text.split_whitespace().find_map(|token| {
        let token = token.trim_start_matches(['(', '\'']);
        let mut parts = token.split(':');
        let raw = parts.next()?;
        let line = parts.next()?.parse::<u32>().ok()?;
        if raw.len() > 512 || line == 0 {
            return None;
        }
        let path = raw.replace('\\', "/");
        if path.split('/').any(|s| matches!(s, "" | "." | "..")) {
            return None;
        }
        if tracked.contains(&path) {
            return Some((path, line));
        }
        if relative.is_none() && path.contains('/') {
            relative = Some((format!("/{path}"), line));
        }
        None
    });
    exact.or_else(|| {
        let (suffix, line) = relative?;
        let mut candidates = tracked
            .iter()
            .filter(|s| s.len() <= 512 && s.ends_with(&suffix));
        let path = candidates.next()?;
        candidates.next().is_none().then(|| (path.clone(), line))
    })
}

pub fn evaluate(
    kind: Kind,
    output: Output<'_>,
    tracked: &BTreeSet<String>,
) -> (Outcome, Option<String>) {
    let mut out = Outcome {
        elapsed_ms: output.elapsed_ms,
        ..Default::default()
    };
    let streams = |s: &[u8]| s.len() <= STREAM_LIMIT && !s.contains(&0);
    let mut message = "Incomplete runner report";
    if !output.truncated && streams(output.stdout) && streams(output.stderr) {
        if let (Ok(stdout), Ok(stderr)) = (
            std::str::from_utf8(output.stdout),
            std::str::from_utf8(output.stderr),
        ) {
            out.location = location(stderr, tracked).or_else(|| location(stdout, tracked));
            if kind == Kind::Node
                && stdout.lines().chain(stderr.lines()).any(|s| {
                    matches!(
                        s.trim(),
                        "code: 'ERR_ASSERTION'" | "code: \"ERR_ASSERTION\"" | "code: ERR_ASSERTION"
                    )
                })
            {
                out.diagnostic_code = Some("ERR_ASSERTION".into());
            }
            let complete = match kind {
                Kind::Node => tap(stdout, &mut out),
                Kind::CargoTest => rust(stdout, &mut out),
                Kind::Sampler => {
                    out.passed = u32::from(stdout.lines().last() == Some("Sampler checks passed."));
                    Some(())
                }
                Kind::Jest | Kind::Vitest | Kind::Playwright => {
                    serde_json::from_str::<Value>(stdout).ok().and_then(|v| {
                        if kind == Kind::Playwright {
                            playwright(&v, &mut out)
                        } else {
                            jest(&v, &mut out)
                        }
                    })
                }
                _ => {
                    out.status = Status::Passed;
                    Some(())
                }
            };
            if out.status == Status::Setup && out.failed == 0 {
                message = "Prepare the missing Playwright browser manually";
            } else if out.status == Status::Flaky {
                message = "Runner reported retries or flakes";
            } else if out.failed > 0 {
                out.status = Status::Failed;
            } else if !output.success {
                if stdout.trim().is_empty()
                    && matches!(
                        kind,
                        Kind::Node | Kind::Jest | Kind::Vitest | Kind::Playwright
                    )
                    && ["Error: Cannot find module ", "Error [ERR_MODULE_NOT_FOUND]"]
                        .iter()
                        .any(|s| stderr.lines().any(|line| line.starts_with(s)))
                {
                    out.status = Status::Setup;
                    message = "Missing package or browser";
                }
            } else if complete.is_some() && out.passed > 0 {
                out.status = Status::Passed;
            }
        }
    }
    if !output.success && !matches!(out.status, Status::Flaky | Status::Setup) {
        out.status = Status::Failed;
    }
    out.identities.sort_unstable();
    if out.identities.len() != out.passed as usize
        || out.identities.windows(2).any(|w| w[0] == w[1])
    {
        out.identities.clear();
    }
    if out.status == Status::Passed {
        return (out, None);
    }
    if out.status == Status::Failed {
        if let Ok(stderr) =
            std::str::from_utf8(&output.stderr[..output.stderr.len().min(STREAM_LIMIT)])
        {
            let rust = matches!(kind, Kind::CargoTest | Kind::CargoCheck | Kind::CargoFmt);
            if let Some(code) = stderr
                .lines()
                .find_map(|line| line.strip_prefix("error[E")?.split_once("]:").map(|p| p.0))
                .filter(|s| rust && s.len() == 4 && s.bytes().all(|c| c.is_ascii_digit()))
            {
                out.diagnostic_code = Some(format!("E{code}"));
                return (out, Some(format!("Rust compiler error E{code}")));
            }
            message = if stderr.contains("assertion failed") {
                "Assertion failed"
            } else if rust && stderr.contains("panicked at") {
                "Rust test panicked"
            } else {
                "Check exited with a failure"
            };
        }
    }

    // Only return recognized diagnostic fragments. Never echo arbitrary lines.
    (out, Some(message.into()))
}

fn identify(out: &mut Outcome, scope: &str, name: &str) {
    if out.identities.len() < MAX_NAMES
        && !name.trim().is_empty()
        && name.len() + scope.len() <= 1024
    {
        out.identities.push(identity(scope, name));
    }
}

fn identity(scope: &str, name: &str) -> u64 {
    let digest = Sha256::new()
        .chain_update(scope)
        .chain_update([0])
        .chain_update(name)
        .finalize();
    u64::from_be_bytes(digest[..8].try_into().unwrap())
}

// Node 22 non-TTY TAP. Cross-check the final plan and counters against
// actual case rows. Only flat names are usable without reconstructing suites.
fn tap(text: &str, out: &mut Outcome) -> Option<()> {
    let mut lines = text.lines();
    (lines.next()? == "TAP version 13").then_some(())?;
    let mut nested = false;
    let mut total = 0;
    let mut levels = vec![0u32];
    loop {
        let raw = lines.next()?;
        let s = raw.trim_start();
        let depth = (raw.len() - s.len()) / 4;
        if let Some(n) = s.strip_prefix("1..") {
            (depth + 1 == levels.len() && n.parse::<u32>().ok()? == levels.pop()?).then_some(())?;
            if depth == 0 {
                break;
            }
            continue;
        }
        if s.starts_with("not ok ") {
            out.failed += 1;
            return None;
        }
        if let Some(case) = s.strip_prefix("ok ") {
            total += 1;
            nested |= raw != s;
            let (id, name) = case.split_once(" - ")?;
            if depth == levels.len() {
                levels.push(0);
            }
            if depth + 1 != levels.len() {
                return None;
            }
            levels[depth] += 1;
            if id.parse::<u32>().ok()? != levels[depth] {
                return None;
            }
            let (name, directive) = name.split_once(" # ").unwrap_or((name, ""));
            if directive.starts_with("SKIP") {
                out.skipped += 1;
            } else if !directive.is_empty() {
                return None;
            } else {
                out.passed += 1;
                identify(out, "", name);
            }
        }
    }
    let mut count = |label: &str| lines.next()?.strip_prefix(label)?.parse::<u32>().ok();
    let tests = count("# tests ")?;
    let suites = count("# suites ")?;
    let passed = count("# pass ")?;
    let failed = count("# fail ")?;
    let cancelled = count("# cancelled ")?;
    let skipped = count("# skipped ")?;
    let todo = count("# todo ")?;
    if nested || suites > 0 {
        out.identities.clear();
    }
    (tests.checked_add(suites)? == total
        && tests == passed.checked_add(skipped)?
        && out.skipped == skipped
        && out.passed == passed.checked_add(suites)?
        && failed == 0
        && todo == 0
        && cancelled == 0
        && lines
            .next()?
            .strip_prefix("# duration_ms ")?
            .parse::<f64>()
            .ok()?
            .is_finite()
        && lines.next().is_none())
    .then_some(())?;
    out.passed = passed;
    Some(())
}

fn rust(text: &str, out: &mut Outcome) -> Option<()> {
    let mut running = None;
    for line in text.lines() {
        if let Some(n) = line.strip_prefix("running ") {
            if running.is_some() {
                return None;
            }
            let (n, word) = n.split_once(' ')?;
            if !matches!(word, "test" | "tests") {
                return None;
            }
            running = Some(n.parse::<u32>().ok()?);
        }
        if let Some(summary) = line.strip_prefix("test result: ") {
            let mut parts = summary.split_once(". ")?.1.split("; ");
            let mut count = |label: &str| parts.next()?.strip_suffix(label)?.parse::<u32>().ok();
            let passed = count(" passed")?;
            let failed = count(" failed")?;
            let skipped = count(" ignored")?;
            out.failed = out.failed.checked_add(failed)?;
            if !summary.starts_with("ok. ")
                || running.take()? != passed.checked_add(failed)?.checked_add(skipped)?
                || count(" measured")? != 0
                || count(" filtered out")? != 0
                || !parts.next()?.starts_with("finished in ")
            {
                return None;
            }
            out.passed = out.passed.checked_add(passed)?;
            out.skipped = out.skipped.checked_add(skipped)?;
        }
    }
    running.is_none().then_some(())
}

fn flagged(v: &Value) -> bool {
    [
        "only",
        "focused",
        "filtered",
        "failing",
        "fails",
        "expectedFailure",
    ]
    .iter()
    .any(|k| !matches!(&v[*k], Value::Null | Value::Bool(false)))
        || filtered(v)
        || filtered(&v["config"])
}

fn filtered(config: &Value) -> bool {
    [
        "testNamePattern",
        "testPathPattern",
        "testPathPatterns",
        "grep",
        "grepInvert",
        "shard",
        "onlyChanged",
        "onlyFailures",
        "lastFailed",
        "changedSince",
    ]
    .iter()
    .any(|key| match &config[*key] {
        Value::Null | Value::Bool(false) => false,
        Value::String(v) => !v.is_empty() && v != ".*" && v != "/.*/",
        Value::Array(v) => !v.is_empty(),
        // Playwright serializes its default RegExp as {}. Discovery
        // separately rejects explicit filters in the tracked config.
        Value::Object(v) => !v.is_empty() || *key != "grep",
        _ => true,
    }) || config["projects"]
        .as_array()
        .is_some_and(|v| v.iter().any(filtered))
}
fn jest(v: &Value, out: &mut Outcome) -> Option<()> {
    if flagged(v) {
        return None;
    }
    for file in v["testResults"].as_array()? {
        if flagged(file) {
            return None;
        }
        for test in file["assertionResults"].as_array()? {
            if flagged(test) {
                return None;
            }
            if test["invocations"].as_u64().unwrap_or(1) > 1
                || test["retryReasons"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
                || test["retryCount"].as_u64().unwrap_or(0) > 0
            {
                out.status = Status::Flaky;
                return None;
            }
            match test["status"].as_str()? {
                "passed" => {
                    out.passed += 1;
                    if let (Some(path), Some(name)) =
                        (file["name"].as_str(), test["fullName"].as_str())
                    {
                        identify(out, path, name);
                    }
                }
                "pending" | "skipped" | "disabled" => out.skipped += 1,
                "failed" => out.failed += 1,
                _ => return None,
            }
        }
        if file["status"] != "passed" {
            return None;
        }
    }
    (v["success"] == true
        && v["numFailedTests"] == out.failed
        && v["numPassedTests"] == out.passed
        && v["numPendingTests"] == out.skipped
        && v["numTotalTests"] == out.passed + out.failed + out.skipped
        && v["numTodoTests"].as_u64().unwrap_or(0) == 0)
        .then_some(())
}

fn playwright(v: &Value, out: &mut Outcome) -> Option<()> {
    let stats = &v["stats"];
    if stats["flaky"].as_u64()? > 0 {
        out.status = Status::Flaky;
        return None;
    }
    if flagged(v) || !v["errors"].as_array()?.is_empty() {
        return None;
    }
    fn walk(suite: &Value, out: &mut Outcome, browsers: &mut u32) -> Option<()> {
        if flagged(suite) {
            return None;
        }
        if let Some(children) = suite.get("suites") {
            for child in children.as_array()? {
                walk(child, out, browsers)?;
            }
        }
        if let Some(specs) = suite.get("specs") {
            for spec in specs.as_array()? {
                if flagged(spec) {
                    return None;
                }
                for test in spec["tests"].as_array()? {
                    let attempts = test["results"].as_array()?;
                    let retry = match attempts.first().and_then(|a| a.get("retry")) {
                        Some(n) => n.as_u64()?,
                        None => 0,
                    };
                    if attempts.len() > 1 || retry > 0 || test["status"] == "flaky" {
                        out.status = Status::Flaky;
                        return None;
                    }
                    if flagged(test) {
                        return None;
                    }
                    match test["status"].as_str()? {
                        "expected"
                            if test["expectedStatus"] == "passed"
                                && attempts.first()?["status"] == "passed" =>
                        {
                            out.passed += 1;
                            if let (Some(id), Some(project)) =
                                (spec["id"].as_str(), test["projectId"].as_str())
                            {
                                identify(out, project, id);
                            }
                        }
                        "skipped" => out.skipped += 1,
                        "unexpected"
                            if attempts.first()?["status"] == "failed"
                                && attempts.first()?["error"]["message"].as_str().is_some_and(
                                    |s| {
                                        s.contains(
                                            "browserType.launch: Executable doesn't exist at ",
                                        )
                                    },
                                ) =>
                        {
                            *browsers += 1;
                            out.failed += 1;
                        }
                        "unexpected" => out.failed += 1,
                        _ => return None,
                    }
                }
            }
        }
        Some(())
    }
    let mut browsers = 0;
    walk(v, out, &mut browsers)?;
    (stats["expected"] == out.passed
        && stats["skipped"] == out.skipped
        && stats["unexpected"] == out.failed)
        .then_some(())?;
    if browsers > 0 && out.failed == browsers {
        out.status = Status::Setup;
        out.failed = 0;
    }
    Some(())
}

pub fn defaults() -> BTreeMap<String, Protection> {
    let group = |paths: &[&str], keys: &[&str]| Protection {
        paths: paths.iter().map(|s| s.to_string()).collect(),
        checks: keys.iter().map(|s| s.to_string()).collect(),
    };
    BTreeMap::from([
        (
            "Memory reporting".into(),
            group(
                &[
                    "tests/live/report.mjs",
                    "tests/live/report.test.mjs",
                    "tests/live/sample.ps1",
                    "tests/live/sample.test.ps1",
                ],
                &[".:Node", ".:Sampler"],
            ),
        ),
        (
            "Immutable routing".into(),
            group(
                &["src-tauri/src/routing.rs", "src-tauri/src/routing/tests.rs"],
                &["src-tauri:CargoTest"],
            ),
        ),
    ])
}
fn compact(line: &str) -> String {
    line.split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase()
}
fn any(text: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|s| text.contains(s))
}

const OPT_IN_VARIABLES: &[&str] = &[
    "prism_panel_live",
    "prism_live",
    "prism_paid",
    "prism_network",
];

fn writes_opt_in(code: &str) -> bool {
    OPT_IN_VARIABLES.iter().any(|name| {
        code.match_indices(name).any(|(i, _)| {
            let before = code[..i].trim_end_matches(['\'', '"']);
            let after = code[i + name.len()..].trim_start_matches(['\'', '"', ']']);
            before.ends_with("set_var(")
                || before.ends_with(".env(")
                || before.ends_with("setenvironmentvariable(")
                || (before.contains("set-item")
                    && before.ends_with("env:")
                    && !before.ends_with("$env:"))
                || (after.starts_with('=') && !after.starts_with("=="))
                || ["||=", "??=", "&&=", "+="]
                    .iter()
                    .any(|op| after.starts_with(op))
        })
    })
}

// Drop Rust string literals used as data (including offline fixture programs).
// Keep command and environment arguments which can themselves opt into a run.
fn rust_code(source: &str) -> String {
    let source = source.replace("'\"'", "'_'");
    let mut text = source.as_str();
    let mut out = String::with_capacity(text.len());
    let mut arguments = false;
    while let Some((prefix, rest)) = text.split_once('"') {
        out.push_str(prefix);
        let raw = prefix.trim_end_matches('#');
        let hashes = &prefix[raw.len()..];
        let end = if raw.ends_with('r') {
            let delimiter = format!("\"{hashes}");
            rest.find(&delimiter).map(|i| (i, i + delimiter.len()))
        } else {
            let mut escaped = false;
            rest.bytes().enumerate().find_map(|(i, c)| {
                let end = c == b'"' && !escaped;
                escaped = c == b'\\' && !escaped;
                end.then_some((i, i + 1))
            })
        };
        let Some((i, next)) = end else { break };
        // Keep the entire literal argument array, including later options.
        arguments = raw.ends_with(".args([")
            || raw.ends_with(".args(&[")
            || (arguments && !raw.contains(']'));
        if arguments
            || [
                "set_var(",
                "::var(",
                "::var_os(",
                ".env(",
                "command::new(",
                ".arg(",
            ]
            .iter()
            .any(|s| raw.ends_with(s))
        {
            out.push('"');
            out.push_str(&rest[..i]);
            out.push('"');
        }
        text = &rest[next..];
    }
    out.push_str(text);
    out
}

fn unsafe_code(code: &str, entry: bool) -> bool {
    writes_opt_in(code)
        || code.starts_with("fit(")
        || any(
            code,
            &[
                ".only(",
                ".only.",
                "only:true",
                "fdescribe(",
                ";fit(",
                "{fit(",
                "--test-only",
                "--test-name-pattern",
                "--test-skip-pattern",
                "--grep",
                "--ignored",
                "--include-ignored",
                "--live",
                "--paid",
                "--network",
                "set_var(\"run_live",
            ],
        )
        || (entry
            && any(
                code,
                &[
                    "playwrightinstall",
                    "npx",
                    "npmexec",
                    "npminstall",
                    "\"curl",
                    "'curl",
                    "\"wget",
                    "'wget",
                    "curl-",
                    "wget-",
                    "invoke-webrequest",
                    "invoke-restmethod",
                    "https.get(",
                    "http.get(",
                    "https.request(",
                    "http.request(",
                    "https').get(",
                    "http').get(",
                    "https\").get(",
                    "http\").get(",
                    "ureq::get(",
                    "reqwest::get(",
                    "axios.get(",
                    "axios.post(",
                    "downloadfile(",
                    "downloadstring(",
                    "command::new(\"npx\"",
                    "command::new(\"npm\").arg(\"install\")",
                ],
            ))
        || (entry && (code.starts_with("curl") || code.starts_with("wget")))
        || (entry
            && code
                .match_indices("fetch(")
                .any(|(i, _)| !code[..i].ends_with('_')))
}

/// Apply the same classifier during discovery and fresh launch inspection.
/// Only explicit entry points and runner configuration are screened.
pub(super) fn unsafe_entry(path: &str, source: &str) -> bool {
    let rust = path.ends_with(".rs");
    let mut code = if rust {
        source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .flat_map(str::split_whitespace)
            .collect::<String>()
            .to_ascii_lowercase()
    } else {
        // A semicolon-free preceding statement must not hide a focused test
        // when whitespace is compacted for the other recognizers.
        if source.lines().any(|line| {
            line.trim_start()
                .strip_prefix("fit")
                .is_some_and(|tail| tail.trim_start().starts_with('('))
        }) {
            return true;
        }
        compact(source)
    };
    if rust {
        if !any(
            &code,
            &[
                "set_var(",
                ".env(",
                ".arg(",
                ".args(",
                "command::new(",
                "reqwest::get(",
                "ureq::get(",
                "fetch(",
            ],
        ) {
            return false;
        }
        code = rust_code(&code);
    }
    if super::runner_config(path).is_some() || path.ends_with("package.json") {
        // A declared suite is part of setup and reviewed when it changes.
        // A run narrowed by an active focus filter cannot be relied on.
        let config = code.replace(['\'', '"'], "");
        if any(
            &config,
            &[
                "grep:",
                "grepinvert:",
                "testnamepattern:",
                "testpathpattern:",
                "testpathpatterns:",
                "onlychanged:true",
                "onlyfailures:true",
                "shard:",
            ],
        ) {
            return true;
        }
    }
    unsafe_code(&code, true)
}

/// Apply to the complete base-to-target diff before starting any adapter.
/// This catches recognizable overrides, not arbitrary project code.
pub fn guard(snapshot: &Snapshot) -> crate::Result<()> {
    for f in &snapshot.files {
        let path = f.path.to_ascii_lowercase();
        if !f.omitted.is_empty() {
            return Err("Review requires a complete patch.".into());
        }
        if path.ends_with(".md") || path.ends_with(".txt") {
            continue;
        }
        let opt_in = any(&f.patch.to_ascii_lowercase(), &["live", "paid", "network"]);
        let entry = test_path(&path)
            || any(
                &path,
                &[
                    "package.json",
                    ".config.",
                    "setup",
                    "build.rs",
                    ".ps1",
                    ".sh",
                    "cargo.toml",
                ],
            )
            || any(
                &f.patch,
                &[
                    "#[test]",
                    "#[tokio::test]",
                    "node:test",
                    "test(",
                    "describe(",
                ],
            );
        for (old, new, line) in f.lines() {
            if old.is_some() == new.is_some() {
                continue;
            }
            let mut code = compact(&line[1..]);
            if old.is_none() && path.ends_with(".rs") {
                code = rust_code(&code);
            }
            let blocked = match (old, new) {
                (Some(_), None) => {
                    any(&code, OPT_IN_VARIABLES)
                        || code.contains("#[ignore")
                        || (code.contains("#[cfg_attr(") && code.contains("ignore"))
                        || (entry
                            && (code.contains("--offline")
                                || (opt_in && any(&code, &[".skip(", "skip:true"]))))
                }
                (None, Some(_)) => unsafe_code(&code, entry),
                _ => false,
            };
            if blocked {
                return Err(
                    "Review focused, live, network or ignored test overrides before running."
                        .into(),
                );
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Comparison {
    Unavailable,
    Matched,
    Missing(usize),
    Reviewed,
}
#[derive(Default)]
pub struct Inspection {
    pub changed_tests: BTreeMap<String, BTreeSet<String>>,
    pub required: Vec<Decision>,
    pub advisory: Vec<String>,
    pub comparison: BTreeMap<String, Comparison>,
    /// Tracked source references and opaque IDs only. Never store test names.
    pub missing: BTreeMap<String, Vec<String>>,
}

fn digest(value: &impl serde::Serialize) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap()))
}
fn test_path(path: &str) -> bool {
    any(
        &path.to_ascii_lowercase(),
        &[
            "test.",
            ".spec.",
            "test/",
            "tests/",
            "__tests__",
            "/tests.rs",
            "_test.rs",
        ],
    )
}

// Match only unambiguous single-line Node declarations. Dynamic names,
// escapes and nested reports must be reviewed independently.
fn literal_deletion(line: &str) -> Option<u64> {
    let line = line.strip_prefix('-')?.trim_start();
    let args = line
        .strip_prefix("test")
        .or_else(|| line.strip_prefix("it"))?
        .trim_start()
        .strip_prefix('(')?
        .trim_start();
    let quote = args.chars().next().filter(|q| matches!(q, '\'' | '"'))?;
    let (name, trailing) = args[1..].split_once(quote)?;
    (!name.is_empty()
        && name.len() <= 1024
        && !name.contains('\\')
        && trailing.trim_start().starts_with(','))
    .then(|| identity("", name))
}

#[cfg(test)]
pub fn inspect(
    profile: &Profile,
    rev: &Revision,
    record: &Record,
    snapshot: &Snapshot,
) -> Inspection {
    inspect_with_original(profile, rev, record, snapshot, None)
}

/// The caller supplies a freshly validated snapshot and passes required to gate.
/// Advisory paths and comparison context never substitute for a clean result.
pub fn inspect_with_original(
    profile: &Profile,
    rev: &Revision,
    record: &Record,
    snapshot: &Snapshot,
    original: Option<&super::Inventory>,
) -> Inspection {
    let mut result = Inspection::default();
    let mut changes = BTreeSet::new();
    let mut groups = BTreeSet::new();
    let mut removed = BTreeMap::<u64, Option<(&str, usize)>>::new();
    for f in &snapshot.files {
        let paths = || std::iter::once(&f.path).chain(f.renamed_from.iter());
        for (name, group) in &profile.protections {
            if paths().any(|path| group.paths.contains(path)) {
                groups.insert(name);
            }
        }
        let mut test = paths().any(|p| test_path(p));
        let runner = paths().find_map(|p| super::runner_config(p));
        let mut review = test && (f.renamed_from.is_some() || f.label.starts_with("Deleted"));
        if runner.is_some() || f.path.ends_with("package.json") {
            let config = compact(&f.patch).replace(['\'', '"'], "");
            review |= any(
                &config,
                &[
                    "testmatch:",
                    "testregex:",
                    "testignore:",
                    "testpathignorepatterns:",
                ],
            ) || (runner == Some(Kind::Vitest)
                && any(&config, &["include:", "exclude:"]));
        }
        for (old, new, line) in f.lines() {
            if old.is_some() == new.is_some() {
                continue;
            }
            let code = compact(line);
            if let Some(n) = old {
                if let Some(id) = literal_deletion(line) {
                    let path = f.renamed_from.as_deref().unwrap_or(&f.path);
                    removed
                        .entry(id)
                        .and_modify(|x| *x = None)
                        .or_insert(Some((path, n)));
                }
            }
            let assertion = code.starts_with("-it(")
                || code.starts_with("+it(")
                || (!f.path.ends_with(".rs") && code.contains("expect("))
                || any(
                    &code,
                    &[
                        "assert",
                        ".should(",
                        "#[test]",
                        "test(",
                        "describe(",
                        "#[tokio::test]",
                    ],
                );
            test |= assertion;
            review |= old.is_some() && assertion
                || new.is_some()
                    && ((code.contains("#[cfg_attr(") && any(&code, &["ignore", "should_panic"]))
                        || (test && any(&code, &["exclude:", "include:", "testnamepattern:"]))
                        || any(
                            &code,
                            &[
                                ".skip(",
                                ".todo(",
                                ".failing(",
                                ".fail(",
                                "grep:",
                                "grepinvert:",
                                ".fails(",
                                ".fixme(",
                                "#[ignore",
                                "skip:true",
                                "#[should_panic",
                                "testmatch",
                                "testignore",
                                "testpathignore",
                                "testregex",
                                "--filter",
                                "--test-name-pattern",
                            ],
                        ));
        }
        if review {
            let keys = result.changed_tests.entry(f.path.clone()).or_default();
            let mut scoped = false;
            for (key, selected) in &profile.checks {
                if matches!(
                    selected.check.kind,
                    Kind::CargoTest
                        | Kind::Node
                        | Kind::Jest
                        | Kind::Playwright
                        | Kind::Vitest
                        | Kind::Sampler
                ) && runner.is_none_or(|kind| kind == selected.check.kind)
                    && paths().any(|p| selected.check.applies(p))
                {
                    scoped = true;
                    keys.insert(key.clone());
                    changes.insert(key.as_str());
                }
            }
            if !scoped {
                keys.insert(String::new());
                changes.insert("");
            }
        } else if test {
            result.advisory.push(f.path.clone());
        }
    }
    let stamp = digest(&(&rev.patch, &snapshot.id));
    for name in groups {
        result
            .required
            .push(profile.decision(rev, Issue::Protection(name.clone()), &stamp));
    }
    for key in changes {
        result
            .required
            .push(profile.decision(rev, Issue::TestChange(key.into()), &stamp));
    }
    for (key, selected) in &profile.checks {
        if !matches!(
            selected.check.kind,
            Kind::Node
                | Kind::Jest
                | Kind::Vitest
                | Kind::Playwright
                | Kind::CargoTest
                | Kind::Sampler
        ) {
            continue;
        }
        let mut comparison = Comparison::Unavailable;
        if let (Some((a, base)), Some((b, current))) =
            (record.originals.get(key), record.current.get(key))
        {
            let named = |r: &ResultRow| {
                r.outcome.status == Status::Passed
                    && !r.outcome.identities.is_empty()
                    && r.outcome.identities.len() == r.outcome.passed as usize
            };
            let compatible = original.map_or_else(
                || base.proof == current.proof,
                |inventory| {
                    selected.comparison(inventory).is_some_and(|(check, _)| {
                        let mut approved = selected.clone();
                        approved.check = check;
                        base.proof == approved.proof(&current.proof.runtime)
                    })
                },
            );
            if a == rev
                && b == rev
                && compatible
                && current.proof == selected.proof(&current.proof.runtime)
                && !current.proof.runtime.is_empty()
                && named(base)
                && current.outcome.status == Status::Passed
            {
                if !named(current) {
                    let stamp = digest(&(
                        &stamp,
                        &base.proof,
                        &base.outcome.identities,
                        current.outcome.passed,
                        current.outcome.skipped,
                        &current.outcome.identities,
                        "missing identities",
                    ));
                    result.required.push(profile.decision(
                        rev,
                        Issue::TestChange(key.clone()),
                        &stamp,
                    ));
                    result
                        .comparison
                        .insert(key.clone(), Comparison::Unavailable);
                    continue;
                }
                let missing = base
                    .outcome
                    .identities
                    .iter()
                    .filter(|id| current.outcome.identities.binary_search(id).is_err())
                    .collect::<Vec<_>>();
                comparison = if missing.is_empty() {
                    Comparison::Matched
                } else {
                    let change = profile.decision(rev, Issue::TestChange(key.clone()), &stamp);
                    let mut uncertain = Vec::new();
                    let mut reviewed = true;
                    let locations = result.missing.entry(key.clone()).or_default();
                    for &id in &missing {
                        if let Some((path, line)) =
                            removed.get(id).copied().flatten().filter(|(path, _)| {
                                selected.check.node_entry(path) && result.required.contains(&change)
                            })
                        {
                            locations.push(format!("Original · {path}:{line}"));
                            reviewed &= record.decisions.contains(&change);
                        } else {
                            uncertain.push(id);
                            locations.push(format!("Unmatched original test · {id:016x}"));
                        }
                    }
                    if !uncertain.is_empty() {
                        let d = profile.decision(
                            rev,
                            Issue::TestChange(key.clone()),
                            &digest(&(&stamp, &base.proof, &uncertain)),
                        );
                        reviewed &= record.decisions.contains(&d);
                        result.required.push(d);
                    }
                    if reviewed {
                        Comparison::Reviewed
                    } else {
                        Comparison::Missing(missing.len())
                    }
                };
            }
        }
        result.comparison.insert(key.clone(), comparison);
    }
    result
}

#[cfg(test)]
mod verification_audit {
    use super::*;
    use crate::review::diff::File;

    fn read(kind: Kind, stdout: &str) -> Outcome {
        evaluate(
            kind,
            Output {
                success: true,
                stdout: stdout.as_bytes(),
                ..Default::default()
            },
            &BTreeSet::new(),
        )
        .0
    }
    const TAP:&str="TAP version 13\n# Subtest: a\nok 1 - a\n  ---\n  duration_ms: 1.43\n  ...\n1..1\n# tests 1\n# suites 0\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n# duration_ms 81.01\n";
    #[test]
    fn nested_node_suites_count_only_cases() {
        let text="TAP version 13\n# Subtest: s\n    # Subtest: a\n    ok 1 - a\n    # Subtest: skip\n    ok 2 - skip # SKIP\n    1..2\nok 1 - s\n  ---\n  duration_ms: 2.9564\n  type: 'suite'\n  ...\n1..1\n# tests 2\n# suites 1\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 1\n# todo 0\n# duration_ms 19.0396";
        let out = read(Kind::Node, text);
        assert_eq!(
            (out.status, out.passed, out.skipped),
            (Status::Passed, 1, 1)
        );
        assert!(out.identities.is_empty());
        assert_eq!(
            read(Kind::Node, &text.replace("1..2", "1..3")).status,
            Status::Incomplete
        );
        assert_eq!(
            read(Kind::Node, &TAP.replace("81.01", "")).status,
            Status::Incomplete
        );
    }
    const RUST:&str="running 2 tests\ntest a ... ok\ntest b ... ignored\n\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
    #[test]
    fn summaries_must_be_complete_and_unfiltered() {
        for (kind, text) in [
            (Kind::Node, TAP),
            (Kind::CargoTest, RUST),
            (Kind::Sampler, "Sampler checks passed.\r\n"),
        ] {
            let out = read(kind, text);
            assert_eq!((out.status, out.passed), (Status::Passed, 1));
            assert_eq!(read(kind, "").status, Status::Incomplete);
        }
        assert_eq!(read(Kind::CargoTest, RUST).skipped, 1);
        for invalid in [
            RUST.replace("0 filtered", "1 filtered"),
            RUST.replace("1 passed", "0 passed"),
            format!("{RUST}running 2 tests\n"),
        ] {
            assert_eq!(read(Kind::CargoTest, &invalid).status, Status::Incomplete);
        }
        for invalid in [
            TAP.replace("pass 1", "pass 0"),
            TAP.replace("todo 0", "todo 1"),
            TAP.replace("ok 1", "ok 2"),
            TAP.replace(" - a", " - a # SKIP"),
            TAP.replace(" - a", " - a # TODO"),
            TAP.replace(" - a", " - a # ONLY"),
            TAP.replace("1..1", "1..0"),
        ] {
            assert_eq!(read(Kind::Node, &invalid).status, Status::Incomplete);
        }
        for kind in [
            Kind::CargoFmt,
            Kind::CargoCheck,
            Kind::Blood,
            Kind::NativeBuild,
        ] {
            let out = read(kind, "");
            assert_eq!((out.status, out.passed), (Status::Passed, 0));
        }
    }
    #[test]
    fn ordinary_code_and_docs_do_not_block_checks() {
        for (path, lines) in [
            ("src/data.js", "+fetch(url)"),
            ("src/main.rs", "+benefit()"),
            ("README.md", "+npm install"),
            ("x.test.js", "-it.skip('basic',fn)\n+it('basic',fn)"),
        ] {
            assert!(guard(&patch(path, lines)).is_ok(), "{lines}");
        }
        assert!(guard(&patch("src/inline.rs", "-#[ignore]")).is_err());
    }
    #[test]
    fn browser_setup_requires_every_failure_to_be_known() {
        let missing = serde_json::json!({"status":"unexpected","results":[{"status":"failed","error":{"message":"browserType.launch: Executable doesn't exist at SECRET"}}]});
        for second in [
            serde_json::Value::Null,
            serde_json::json!({"status":"unexpected","results":[]}),
            serde_json::json!({"status":"unexpected","results":[{"status":"failed"}]}),
        ] {
            let mut tests = vec![missing.clone()];
            if !second.is_null() {
                tests.push(second);
            }
            let json = serde_json::json!({"errors":[],"stats":{"expected":0,"skipped":0,"unexpected":2,"flaky":0},"suites":[{"specs":[{"tests":tests}]}]});
            let (out, _) = evaluate(
                Kind::Playwright,
                Output {
                    stdout: json.to_string().as_bytes(),
                    ..Default::default()
                },
                &BTreeSet::new(),
            );
            assert_eq!(out.status, Status::Failed);
        }
    }
    #[test]
    fn persistent_diagnostic_codes_are_allowlisted() {
        for (kind, stdout, stderr, code) in [
            (Kind::CargoCheck, "", "error[E0308]: SECRET", "E0308"),
            (
                Kind::Node,
                "not ok 1\n  code: 'ERR_ASSERTION'\n  message: SECRET",
                "",
                "ERR_ASSERTION",
            ),
            (Kind::Node, "  code: 'ERR_SECRET'", "", ""),
        ] {
            let (out, _) = evaluate(
                kind,
                Output {
                    stdout: stdout.as_bytes(),
                    stderr: stderr.as_bytes(),
                    ..Default::default()
                },
                &BTreeSet::new(),
            );
            let saved = serde_json::to_value(out).unwrap();
            assert_eq!(saved["diagnostic_code"].as_str().unwrap_or_default(), code);
            assert!(!saved.to_string().contains("SECRET"));
        }
    }
    #[test]
    fn browser_setup_and_relative_diagnostics() {
        let json=br#"{"errors":[],"stats":{"expected":0,"skipped":0,"unexpected":1,"flaky":0},"suites":[{"specs":[{"tests":[{"status":"unexpected","results":[{"status":"failed","error":{"message":"browserType.launch: Executable doesn't exist at SECRET"}}]}]}]}]}"#;
        let (out, msg) = evaluate(
            Kind::Playwright,
            Output {
                stdout: json,
                ..Default::default()
            },
            &BTreeSet::new(),
        );
        assert_eq!((out.status, out.failed), (Status::Setup, 0));
        assert!(!msg.unwrap().contains("SECRET"));
        let tracked = BTreeSet::from(["crate/src/lib.rs".into()]);
        let (out, msg) = evaluate(
            Kind::CargoCheck,
            Output {
                stderr: b"error[E0308]: SECRET\n --> src/lib.rs:21:1",
                ..Default::default()
            },
            &tracked,
        );
        assert_eq!(out.location, Some(("crate/src/lib.rs".into(), 21)));
        assert!(msg.unwrap().contains("E0308"));
        assert_eq!(
            location("location: 'crate\\src\\lib.rs:21:1'", &tracked),
            out.location
        );
    }
    #[test]
    fn bounded_private_evidence_and_locations() {
        let tracked = BTreeSet::from(["src/lib.rs".into()]);
        let (out, msg) = evaluate(
            Kind::CargoTest,
            Output {
                stdout: RUST.as_bytes(),
                stderr:
                    b"SECRET at ../src/lib.rs:8:1\n --> src/lib.rs:12:9\nassertion failed SECRET",
                elapsed_ms: 42,
                ..Default::default()
            },
            &tracked,
        );
        assert_eq!(out.status, Status::Failed);
        assert_eq!(out.location, Some(("src/lib.rs".into(), 12)));
        assert_eq!(out.elapsed_ms, 42);
        assert!(!serde_json::to_string(&out).unwrap().contains("SECRET"));
        assert!(!msg.unwrap().contains("SECRET"));
        assert_eq!(
            evaluate(
                Kind::Node,
                Output {
                    success: true,
                    stdout: TAP.as_bytes(),
                    truncated: true,
                    ..Default::default()
                },
                &tracked
            )
            .0
            .status,
            Status::Incomplete
        );
        assert_eq!(
            evaluate(
                Kind::Node,
                Output {
                    stderr: b"Error: Cannot find module 'foo'",
                    ..Default::default()
                },
                &tracked
            )
            .0
            .status,
            Status::Setup
        );
        assert_eq!(
            read(Kind::Node, &"x".repeat(STREAM_LIMIT + 1)).status,
            Status::Incomplete
        );
    }
    #[test]
    fn closure_rejects_partial_framework_reports() {
        let jest = r#"{"success":true,"numPassedTests":1,"numFailedTests":0,"numPendingTests":0,"numTotalTests":1,"testResults":[{"name":"a.test.js","status":"passed","assertionResults":[{"fullName":"test","status":"passed"}]}]}"#;
        let pw = r#"{"errors":[],"stats":{"expected":1,"skipped":0,"unexpected":0,"flaky":0},"suites":[{"specs":[{"id":"s","tests":[{"projectId":"p","status":"expected","expectedStatus":"passed","results":[{"status":"passed"}]}]}]}]}"#;
        for (kind, report, config) in [
            (
                Kind::Playwright,
                pw,
                r#"{"projects":[{"grep":["only one"]}]}"#,
            ),
            (Kind::Playwright, pw, r#"{"grepInvert":"/skip these/"}"#),
            (Kind::Playwright, pw, r#"{"shard":{"current":1,"total":2}}"#),
            (Kind::Vitest, jest, r#"{"testNamePattern":"one"}"#),
            (Kind::Jest, jest, r#"{"testPathPatterns":["a"]}"#),
        ] {
            let text = format!(r#"{{"config":{config},{}"#, &report[1..]);
            assert_eq!(read(kind, &text).status, Status::Incomplete, "{config}");
        }
        let default = pw.replacen(
            "{",
            r#"{"config":{"projects":[{"grep":{},"grepInvert":null}],"shard":null},"#,
            1,
        );
        assert_eq!(read(Kind::Playwright, &default).status, Status::Passed);
    }

    #[test]
    fn closure_conditional_weakening_needs_review() {
        let (p, rev, _, _) = super::super::state::verification_state::fixture();
        for line in [
            "+#[cfg_attr(windows, ignore)]",
            "+#[cfg_attr(windows, should_panic)]",
            "+#[cfg_attr(feature = \"win\", ignore = \"issue\")]",
        ] {
            assert!(
                !inspect(&p, &rev, &Record::default(), &patch("src/lib.rs", line))
                    .required
                    .is_empty(),
                "{line}"
            );
        }
    }

    #[test]
    fn residual_deleted_rust_opt_in_guards_block_before_launch() {
        for removed in [
            r#"-if var_os("PRISM_PAID").is_none() { return; }"#,
            "-if std::env::var_os(\n-    \"PRISM_NETWORK\",\n-).is_none() { return; }",
        ] {
            assert!(
                guard(&patch("tests/live.rs", removed)).is_err(),
                "{removed}"
            );
        }
    }

    #[test]
    fn residual_scope_changes_require_only_the_affected_runner() {
        let (mut profile, rev, mut inv, _) = super::super::state::verification_state::fixture();
        inv.checks[0].kind = Kind::Jest;
        inv.checks[1].kind = Kind::Vitest;
        profile
            .apply(&inv, &["a", "b"], Default::default())
            .unwrap();
        for (path, line, key) in [
            ("jest.config.js", "-testMatch: ['all']", "a"),
            ("jest.config.js", "+testRegex: 'narrow'", "a"),
            ("vitest.config.ts", "+test: { include: ['unit/**'] }", "b"),
            (
                "vitest.config.ts",
                "-test: { exclude: ['integration/**'] }",
                "b",
            ),
        ] {
            let review = inspect(&profile, &rev, &Record::default(), &patch(path, line));
            assert_eq!(
                review
                    .required
                    .iter()
                    .map(|d| d.issue.clone())
                    .collect::<Vec<_>>(),
                [Issue::TestChange(key.into())],
                "{path} {line}"
            );
        }
        assert!(inspect(
            &profile,
            &rev,
            &Record::default(),
            &patch("eslint.config.js", "+include: ['src/**']")
        )
        .required
        .is_empty());
    }

    #[test]
    fn closure_rust_live_arguments_and_removed_guards_do_not_hide_in_literals() {
        let source = r#"fn probe(){std::process::Command::new("cargo").args(["test","--include-ignored"]).output();}"#;
        assert!(unsafe_entry("tests/case.rs", source));
        assert!(unsafe_entry("tests/case.rs", r#"cmd.arg("--live");"#));
        assert!(guard(&patch(
            "tests/case.rs",
            r#"-if std::env::var("PRISM_PAID").is_err(){ return; }"#
        ))
        .is_err());
        assert!(!unsafe_entry(
            "tests/case.rs",
            r#"// std::env::set_var("PRISM_PAID", "1");
            fn probe(){ if std::env::var("PRISM_PAID").is_err(){ return; } }"#
        ));
    }

    #[test]
    fn closure_non_tests_and_opt_in_reads_are_not_overrides() {
        let (p, rev, _, _) = super::super::state::verification_state::fixture();
        for (path, line) in [
            ("src/lib.rs", "-let a = read().expect(\"value\");"),
            ("src/ui.js", "+const options = { include: [] }"),
        ] {
            assert!(
                inspect(&p, &rev, &Record::default(), &patch(path, line))
                    .required
                    .is_empty(),
                "{line}"
            );
        }
        assert!(guard(&patch(
            "test.ps1",
            "+Set-Item Env:OTHER $env:PRISM_PANEL_LIVE"
        ))
        .is_ok());
    }

    #[test]
    fn closure_missing_test_survives_interrupted_comparison_and_restart() {
        let (p, rev, inv, runtimes) = super::super::state::verification_state::fixture();
        let mut rec = Record::default();
        for (original, outcome) in [
            (true, read(Kind::Node, TAP)),
            (false, read(Kind::Node, &TAP.replace(" - a", " - b"))),
            (
                true,
                Outcome {
                    status: Status::Interrupted,
                    ..Default::default()
                },
            ),
        ] {
            rec.record(Run {
                revision: rev.clone(),
                original,
                manual: true,
                at: 0,
                results: vec![ResultRow {
                    proof: p.checks["a"].proof("node22"),
                    outcome,
                }],
            });
        }
        let saved: Record = serde_json::from_slice(&serde_json::to_vec(&rec).unwrap()).unwrap();
        assert_eq!(
            saved.history[0].results[0].outcome.status,
            Status::Interrupted
        );
        let i = inspect(&p, &rev, &saved, &Snapshot::default());
        assert!(saved
            .gate(
                &p,
                &rev,
                super::super::Stage::Publication,
                &inv,
                &runtimes,
                &i.required
            )
            .contains(&Reason::Review(Issue::TestChange("a".into()))));
    }

    #[test]
    fn closure_literal_deletion_matches_only_the_reviewed_identity() {
        let (mut p, rev, _, _) = super::super::state::verification_state::fixture();
        p.checks
            .get_mut("a")
            .unwrap()
            .check
            .argv
            .push("case.test.js".into());
        let snap = patch("case.test.js", "-test('a', () => {});");
        let mut rec = Record::default();
        let row = |name: &str| {
            (
                rev.clone(),
                ResultRow {
                    proof: p.checks["a"].proof("node22"),
                    outcome: read(Kind::Node, &TAP.replace(" - a", &format!(" - {name}"))),
                },
            )
        };
        rec.current.insert("a".into(), row("b"));
        let changed = inspect(&p, &rev, &rec, &snap).required;
        assert_eq!(changed.len(), 1);
        rec.acknowledge(changed[0].clone());
        rec.originals.insert("a".into(), row("a"));
        let matched = inspect(&p, &rev, &rec, &snap);
        assert_eq!(matched.comparison["a"], Comparison::Reviewed);
        assert_eq!(matched.required, changed);
        let mut unrelated = patch("examples/demo.js", "-test('a', () => {});");
        unrelated.id = "different patch".into();
        let prior = inspect(&p, &rev, &Record::default(), &unrelated).required;
        rec.acknowledge(prior[0].clone());
        let missing = inspect(&p, &rev, &rec, &unrelated);
        assert_eq!(missing.comparison["a"], Comparison::Missing(1));
        assert_eq!(missing.required.len(), 2);
        assert!(!missing.missing["a"][0].contains("examples/demo.js"));
        rec.originals.insert("a".into(), row("unrelated"));
        let extra = inspect(&p, &rev, &rec, &snap);
        assert_eq!(extra.comparison["a"], Comparison::Missing(1));
        assert_eq!(extra.required.len(), 2);
    }

    #[test]
    fn frameworks_require_consistent_results() {
        let jest = r#"{"success":true,"numPassedTests":1,"numFailedTests":0,"numPendingTests":0,"numTotalTests":1,"testResults":[{"name":"a.test.js","status":"passed","assertionResults":[{"fullName":"test secret","status":"passed","invocations":1}]}]}"#;
        for kind in [Kind::Jest, Kind::Vitest] {
            let out = read(kind, jest);
            assert_eq!(out.status, Status::Passed);
            assert!(!serde_json::to_string(&out).unwrap().contains("secret"));
            assert_eq!(
                read(kind, &jest.replace("invocations\":1", "invocations\":2")).status,
                Status::Flaky
            );
            for bad in [
                jest.replace("TotalTests\":1", "TotalTests\":2"),
                jest.replace("invocations", "only"),
                jest.replace("invocations", "failing"),
                jest.replace("passed", "pending"),
            ] {
                assert_ne!(read(kind, &bad).status, Status::Passed);
            }
        }
        let pw = r#"{"errors":[],"stats":{"expected":1,"skipped":0,"unexpected":0,"flaky":0},"suites":[{"specs":[{"id":"s","title":"test","tests":[{"projectId":"p","status":"expected","expectedStatus":"passed","results":[{"status":"passed"}]}]}]}]}"#;
        assert_eq!(read(Kind::Playwright, pw).status, Status::Passed);
        assert_eq!(
            read(
                Kind::Playwright,
                &pw.replace("\"results\":[{", "\"results\":[{\"retry\":1,")
            )
            .status,
            Status::Flaky
        );
        assert_eq!(
            read(Kind::Playwright, &pw.replace("passed", "failed")).status,
            Status::Incomplete
        );
        assert_eq!(
            read(Kind::Playwright, &pw.replace("flaky\":0", "flaky\":1")).status,
            Status::Flaky
        );
        assert_eq!(
            read(
                Kind::Playwright,
                &pw.replace("expected\":1", "expected\":0")
            )
            .status,
            Status::Incomplete
        );
    }
    fn patch(path: &str, lines: &str) -> Snapshot {
        Snapshot {
            files: vec![File {
                path: path.into(),
                patch: format!("@@ -1 +1 @@\n{lines}"),
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn powershell_live_setter_blocks_named_paths_in_any_order() {
        for line in [
            "+Set-Item -Path Env:PRISM_PANEL_LIVE -Value 1",
            "+Set-Item -Value 1 -LiteralPath 'Env:PRISM_PANEL_LIVE'",
            "+Set-Item Env:PRISM_LIVE 1",
        ] {
            assert!(
                guard(&patch("tests/live/acceptance.ps1", line)).is_err(),
                "{line}"
            );
        }
        assert!(guard(&patch(
            "tests/live/acceptance.ps1",
            "+Get-Item -Path Env:PRISM_PANEL_LIVE"
        ))
        .is_ok());
    }
    #[test]
    fn opt_in_reads_and_comparisons_preserve_guards() {
        for line in [
            "+if (process.env.PRISM_LIVE !== '1') return",
            "+const mode = process.env.PRISM_PANEL_LIVE",
            "+if (process.env.PRISM_LIVE === '1') run()",
            "+if (process.env['PRISM_PANEL_LIVE'] == 'local') run()",
            "+let mode = std::env::var(\"PRISM_PANEL_LIVE\");",
        ] {
            assert!(guard(&patch("tests/live/test.js", line)).is_ok(), "{line}");
        }
        for line in [
            "+process.env.PRISM_LIVE ||= '1'",
            "+process.env['PRISM_PANEL_LIVE'] = '1'",
            "+$env:PRISM_PANEL_LIVE = 'local'",
        ] {
            assert!(guard(&patch("tests/live/test.js", line)).is_err(), "{line}");
        }
    }
    #[test]
    fn entry_overrides_block_before_launch() {
        for (path, line) in [
            (
                "tests/live/acceptance.ps1",
                "+$s.Environment['PRISM_PANEL_LIVE']=if($LocalBallot){'local'}else{'1'}",
            ),
            (
                "tests/test.rs",
                "+std::env::set_var(\"PRISM_PANEL_LIVE\", \"1\");",
            ),
            ("tests/test.js", "-if (!process.env.PRISM_LIVE) return"),
        ] {
            assert!(guard(&patch(path, line)).is_err(), "{line}");
        }
        for lines in [
            "-#[ignore = \"paid\"]",
            "+test.only ('a')",
            "+it.concurrent.only('x')",
            "+process.env.PRISM_LIVE = '1'",
            "+pwsh --paid",
            "+fetch('https://example.com')",
            "+cargo test --include-ignored",
            "+npx playwright install",
            "+node --test-name-pattern=x",
            "+test.only.each(rows)",
            "+std::env::set_var(\"PRISM_LIVE\",\"1\");",
            "+curl -L https://example.org",
            "+npx jest",
        ] {
            assert!(guard(&patch("tests/test.rs", lines)).is_err(), "{lines}");
        }
        assert!(guard(&patch(
            "tests/test.rs",
            "+#[ignore = \"paid\"]\n+fn opt_in() {}"
        ))
        .is_ok());
    }
    #[test]
    fn skipped_name_requires_review_and_history_excludes_names() {
        let (p, rev, _, _) = super::super::state::verification_state::fixture();
        let mut rec = Record::default();
        let two = TAP
            .replace("1..1", "ok 2 - b\n1..2")
            .replace("tests 1", "tests 2")
            .replace("pass 1", "pass 2");
        let skip = two
            .replace(" - a", " - a # SKIP")
            .replace("pass 2", "pass 1")
            .replace("skipped 0", "skipped 1");
        for (original, text) in [(true, two), (false, skip)] {
            rec.record(Run {
                revision: rev.clone(),
                original,
                manual: false,
                at: 0,
                results: vec![ResultRow {
                    proof: p.checks["a"].proof("node22"),
                    outcome: read(Kind::Node, &text),
                }],
            });
        }
        assert!(!serde_json::to_string(&rec.history)
            .unwrap()
            .contains("identities"));
        let snap = Snapshot::default();
        assert_eq!(
            inspect(&p, &rev, &rec, &snap).comparison["a"],
            Comparison::Missing(1)
        );
        rec.originals.get_mut("a").unwrap().1.proof.generation += 1;
        assert_eq!(
            inspect(&p, &rev, &rec, &snap).comparison["a"],
            Comparison::Unavailable
        );
    }
    #[test]
    fn changed_contracts_require_review_even_with_green_counts() {
        let (mut p, rev, _, _) = super::super::state::verification_state::fixture();
        p.protections = defaults();
        let rec = Record::default();
        for (path, lines) in [
            ("tests/live/report.mjs", "+limit = 100.01"),
            ("tests/live/sample.ps1", "+helper"),
            ("src-tauri/src/routing.rs", "+helper"),
            ("src-tauri/src/routing/tests.rs", "-assert!(x)"),
        ] {
            assert!(inspect(&p, &rev, &rec, &patch(path, lines))
                .required
                .iter()
                .any(|d| matches!(d.issue, Issue::Protection(_))));
        }
        for lines in [
            "-assert.equal(a,b)",
            "-test('gone')",
            "+test.skip('gone')",
            "+test.failing('x')",
            "+testMatch: ['just-this']",
            "+test.fail()",
            "+grep: /narrow/",
        ] {
            assert!(
                !inspect(&p, &rev, &rec, &patch("a.test.js", lines))
                    .required
                    .is_empty(),
                "{lines}"
            );
        }
        let mut snapshot = patch("other.js", "");
        snapshot.files[0].renamed_from = Some("tests/live/report.test.mjs".into());
        assert!(inspect(&p, &rev, &rec, &snapshot).required.len() >= 2);
        snapshot.files[0].omitted = "too large".into();
        assert!(guard(&snapshot).is_err());
        let advice = inspect(&p, &rev, &rec, &patch("a.test.js", "+helper()"));
        assert!(advice.required.is_empty() && !advice.advisory.is_empty());
        assert!(
            inspect(&p, &rev, &rec, &patch("src/lib.rs", "-let id = split(x);"))
                .required
                .is_empty()
        );
    }
    #[test]
    fn exact_named_discrepancy_reopens_only_on_change() {
        let (p, rev, _, _) = super::super::state::verification_state::fixture();
        let mut rec = Record::default();
        let row = |outcome| {
            (
                rev.clone(),
                ResultRow {
                    proof: p.checks["a"].proof("node22"),
                    outcome,
                },
            )
        };
        let snap = Snapshot::default();
        rec.originals.insert("a".into(), row(read(Kind::Node, TAP)));
        rec.current.insert(
            "a".into(),
            row(read(
                Kind::Node,
                &TAP.replace(" - a", " - b").replace(": a", ": b"),
            )),
        );
        let first = inspect(&p, &rev, &rec, &snap);
        assert_eq!(first.required.len(), 1);
        rec.acknowledge(first.required[0].clone());
        assert_eq!(
            inspect(&p, &rev, &rec, &snap).comparison["a"],
            Comparison::Reviewed
        );
        rec.current
            .get_mut("a")
            .unwrap()
            .1
            .outcome
            .identities
            .clear();
        assert_ne!(inspect(&p, &rev, &rec, &snap).required, first.required);
        assert!(!inspect(&p, &rev, &rec, &snap).required.is_empty());
        let uncertain = inspect(&p, &rev, &rec, &snap).required;
        rec.acknowledge(uncertain[0].clone());
        rec.current.get_mut("a").unwrap().1.outcome.skipped += 1;
        assert_ne!(inspect(&p, &rev, &rec, &snap).required, uncertain);
        assert_eq!(
            inspect(&p, &rev, &rec, &snap).comparison["a"],
            Comparison::Unavailable
        );
    }
}
