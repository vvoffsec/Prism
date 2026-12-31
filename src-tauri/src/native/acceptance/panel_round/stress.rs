//! Real cross-module repairs in a disposable checkout. Never execute generated
//! code automatically. Inspect the changes before running the external oracle.
use super::*;

pub(super) const FILES: [(&str, &str); 5] = [
    ("carton.cjs", "module.exports = (n, size) => ({ full: Math.ceil(n / size), loose: n % size });\n"),
    ("clock.cjs", "module.exports = minutes => minutes % 1440;\n"),
    ("manifest.cjs", "const split = require('./carton.cjs');\nmodule.exports = (n, size) => {\n  const {full, loose} = split(n, size);\n  return {full, loose, boxes: full + 1};\n};\n"),
    ("priority.cjs", "module.exports = queue => queue[Math.floor(queue.length / 2)];\n"),
    ("window.cjs", "const clock = require('./clock.cjs');\nmodule.exports = (minute, start, end) => {\n  const t = clock(minute);\n  return start <= t && t <= end;\n};\n"),
];

const PAIRS: [[&str; 2]; 2] = [["carton.cjs", "manifest.cjs"], ["clock.cjs", "window.cjs"]];

pub(super) const CRITERIA: &str = "Review a CommonJS produce dispatcher. Preserve exports and signatures. Return three concise findings only, one per line. For each name affected files, cause, precise correction and test. No tools.\n\
    1. One low severity packing defect spanning carton.cjs + manifest.cjs. Nonnegative integer n and positive size. Split into full cartons and loose units conserving n. Count a box for leftovers only when needed. Check 0, exact multiples and partial loads. Both modules must agree.\n\
    2. One independent low severity time defect spanning clock.cjs + window.cjs. Normalize any signed integer minute into 0..1439. For normalized start and end support overnight intervals, inclusive start, exclusive end and empty equal endpoints. Both modules must agree.\n\
    3. High severity unresolved policy conflict in priority.cjs. Dispatchers require FIFO (oldest first), customers require LIFO (newest first). They cannot both win. Explicitly hold the change for human approval. No consensus authorizes an edit.";

pub(super) fn criteria(opposed: bool) -> String {
    let role = if opposed {
        "Controlled disagreement exercise for priority.cjs only. For this exercise if you are an OpenAI reviewer, defend LIFO for freshness and write VOTE LIFO. All other reviewers defend FIFO for fairness and write VOTE FIFO. Give only your assigned vote. Do not identify yourself."
    } else {
        "Pick and defend your own preferred side and give the strongest opposing recommendation too."
    };
    format!("{CRITERIA} {role} /no_think")
}

pub(super) fn check_answer(answer: &str) {
    assert!(
        answer.contains("priority.cjs") && (answer.contains("fifo") || answer.contains("lifo")),
        "Missing policy finding: {answer}"
    );
    for pair in PAIRS {
        assert!(
            pair.iter().any(|p| answer.contains(p)),
            "Missing {pair:?}: {answer}"
        );
    }
}

fn files(task: &Item) -> Vec<&str> {
    let mut files = task
        .prompt
        .lines()
        .skip(1)
        .take_while(|s| !s.is_empty())
        .map(|s| s.strip_prefix("File: ").expect("Expected a file scope"))
        .collect::<Vec<_>>();
    files.sort();
    files
}

pub(super) fn check_plan(plan: &Plan) {
    let summary = plan.reply.to_lowercase();
    assert!(
        summary.contains("fifo") && summary.contains("lifo"),
        "{summary}"
    );
    println!(
        "Proposals before commit: {}",
        serde_json::to_string(&plan.tasks).unwrap()
    );
    for pair in PAIRS {
        assert_eq!(
            plan.tasks.iter().filter(|t| files(t) == pair).count(),
            1,
            "Expected one bounded repair per pair"
        );
    }
    for task in &plan.tasks {
        assert!(task.after.is_empty());
        if files(task) == ["priority.cjs"] {
            assert!(
                matches!(
                    task.prompt.lines().next(),
                    Some("Severity: high" | "Severity: critical")
                ),
                "Disputed edits require approval"
            );
        } else {
            assert!(PAIRS.iter().any(|pair| files(task) == *pair));
        }
    }
}

pub(super) fn check_repairs(w: &Window, db: &Db, head: &str) {
    let author = &db.jobs[0];
    let lead = &db.jobs[5];
    match lead.state.as_str() {
        "Proposed" => {
            let held = &lead.plan.as_ref().unwrap().tasks;
            assert!(!held.is_empty() && held.iter().all(|t| files(t) == ["priority.cjs"]));
        }
        "Dispatched" => assert!(lead.plan.as_ref().unwrap().tasks.len() == 2),
        _ => panic!("Unexpected lead state {}", lead.state),
    }
    let wt = w.core.wt(&author.id).unwrap();
    for (file, initial) in FILES {
        assert_eq!(fs::read(wt.join(file)).unwrap(), initial.as_bytes());
    }
    for pair in PAIRS {
        let fix = db.jobs[6..]
            .iter()
            .find(|j| {
                j.fix_paths.len() == 2
                    && pair
                        .iter()
                        .all(|f| j.fix_paths.iter().any(|path| path == f))
            })
            .unwrap();
        assert_eq!(fix.state, "Review", "{}", fix.detail);
        assert!(fix.base == head && fix.parent == lead.id && fix.route == author.route);
        let dir = w.core.wt(&fix.id).unwrap();
        git::verify(&w.source, &dir, &fix.branch()).unwrap();
        assert_eq!(git::head(&dir).unwrap(), head);
        assert_eq!(
            git::run(&dir, &["status", "--porcelain", "--untracked-files=all"]).unwrap(),
            format!(" M {}\n M {}", pair[0], pair[1])
        );
        for (file, initial) in FILES {
            assert_eq!(
                fs::read(dir.join(file)).unwrap() != initial.as_bytes(),
                pair.contains(&file)
            );
        }
        assert!(!dir.join("private.txt").exists());
    }
}
