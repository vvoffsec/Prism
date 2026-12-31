use super::*;

const AUTOMATIC: &str = "Apply current model rules to start up to four independent low- or medium-risk fixes in separate checkouts, with no automatic merge. All reviewers must agree on the fix for each affected file. Risky or overlapping work needs approval.";

fn reviewer_name(db: &Db, route: &Route) -> String {
    if route.local {
        db.profiles
            .iter()
            .find(|p| p.route == *route)
            .map_or_else(|| "Profile unavailable".into(), |p| p.name.clone())
    } else {
        model_name(&route.model)
    }
}

fn destination(db: &Db, route: &Route) -> String {
    let provider = if route.local { "Local" } else { "Hosted" };
    format!("{provider} · {}", reviewer_name(db, route))
}

fn models(f: &mut Frame, db: &Db, settings: &panel::Settings, author: Option<&Job>) {
    f.text(
        "note",
        "Choose up to eight reviewers. Use one model per hosted provider and distinct local profiles.",
    );
    for (i, (key, route)) in panel::choices(db).into_iter().enumerate() {
        let name = destination(db, &route);
        if let Some(j) = author {
            if let Err(reason) = panel::eligible(db, j, &route) {
                f.text("note", format!("{name} · Skipped · {reason}"));
                continue;
            }
        }
        let action = if author.is_some() {
            "review-model"
        } else {
            "multi-model"
        };
        let selected = settings.models.contains(&key);
        f.link(
            &format!("{action}:{i}"),
            &name,
            if selected { "Included" } else { "Excluded" },
            selected,
        );
    }
}

impl Desk {
    pub(in crate::native) fn review_settings(&self, f: &mut Frame, db: &Db, p: &Project) {
        f.text("label", "Multi-model review");
        f.text("note", "Offer a review when a task finishes. You confirm the models and patch before anything is sent. Settings apply immediately.");
        if !p.reviews.enabled {
            f.button("multi-on", "Enable multi-model review");
            return;
        }
        f.button("multi-off", "Turn off multi-model review");
        if db
            .jobs
            .iter()
            .any(|j| j.project == p.id && panel::pending(j))
        {
            f.text(
                "warn",
                "Changing review settings invalidates pending reviews and fix plans.",
            );
        }
        models(f, db, &p.reviews, None);
        if p.reviews.auto_fixes {
            f.text("note", AUTOMATIC);
            f.button("multi-manual", "Turn off automatic fixes");
        } else if self.confirm == format!("fixes:{}", p.id) {
            f.text("warn", AUTOMATIC);
            f.text("note", "Review can begin before commit. Fixes wait for a commit matching the reviewed changes.");
            f.row(&[
                ("*multi-auto", "Enable automatic fixes"),
                ("dismiss", "Cancel"),
            ]);
        } else {
            f.button("multi-ask", "Set up automatic fixes…");
        }
        f.line();
    }

    pub(in crate::native) fn review_preferences(
        &mut self,
        core: &Host,
        db: &Db,
        op: &str,
        arg: &str,
        confirm: &str,
    ) -> Result<()> {
        let p = db.project(&self.project)?;
        if p.direct {
            return Err("Multi-model review requires a Git project.".into());
        }
        let mut settings = p.reviews.clone();
        match op {
            "multi-on" => settings.enabled = true,
            "multi-off" => {
                settings.enabled = false;
                settings.auto_fixes = false;
            }
            "multi-model" if settings.enabled => {
                toggle(db, &mut settings, arg.parse().map_err(err)?, None)?
            }
            "multi-ask" if settings.enabled => {
                self.confirm = format!("fixes:{}", p.id);
                return Ok(());
            }
            "multi-auto" if settings.enabled && confirm == format!("fixes:{}", p.id) => {
                settings.auto_fixes = true
            }
            "multi-manual" => settings.auto_fixes = false,
            _ => return Err("Check your review settings again.".into()),
        }
        settings.generation += 1;
        core.change(|d| {
            let project = d
                .projects
                .iter_mut()
                .find(|x| x.id == p.id && x.reviews == p.reviews)
                .ok_or("Review settings changed. Check again.")?;
            project.reviews = settings;
            Ok(())
        })?;
        if let Some(c) = &mut self.changes {
            if matches!(c.setup, Some(Setup::Multi(_))) {
                c.setup = None;
                c.batch = None;
            }
        }
        Ok(())
    }
}

pub(super) fn toggle(
    db: &Db,
    settings: &mut panel::Settings,
    index: usize,
    author: Option<&Job>,
) -> Result<()> {
    let choices = panel::choices(db);
    let (key, route) = choices.get(index).ok_or("Choose a reviewer.")?;
    if let Some(j) = author {
        panel::eligible(db, j, route)?;
    }
    settings.toggle(db, key)
}

pub(super) fn defaults(db: &Db, j: &Job) -> Result<panel::Settings> {
    let mut settings = db.project(&j.project)?.reviews.clone();
    if !settings.enabled {
        return Err("Enable multi-model review in Project settings.".into());
    }
    let choices = panel::choices(db);
    settings.models.retain(|key| {
        choices
            .iter()
            .any(|(k, route)| k == key && panel::eligible(db, j, route).is_ok())
    });
    Ok(settings)
}

pub(super) fn picker(f: &mut Frame, db: &Db, j: &Job, settings: &panel::Settings) {
    f.text("label", "Reviewers for this task");
    models(f, db, settings, Some(j));
    f.text(
        "note",
        "Reviews from the same publisher or an unknown publisher are advisory only.",
    );
    if settings.models.is_empty() {
        f.text("warn", "Choose a reviewer to continue.");
    } else {
        f.button("*review-combine", "Preview patch and recipients");
    }
}

pub(super) fn confirmation(f: &mut Frame, db: &Db, batch: &panel::Batch) -> Result<()> {
    f.text("head", "Confirm multi-model review");
    f.text("label", "Read-only reviewers");
    for job in &batch.readers {
        let r = job.review.as_ref().ok_or("Missing review packet.")?;
        f.text(
            "body",
            format!("{}    /    {}", destination(db, &job.route), category(r)),
        );
    }
    f.text(
        "label",
        format!("Planner    /    {}", destination(db, &batch.lead.route)),
    );
    f.text("note", "The planner receives this patch and the reviewers’ replies to combine duplicate findings and rank fixes by severity.");
    if !batch.lead.route.local && batch.readers.iter().any(|j| j.route.local) {
        f.text(
            "warn",
            "Local reviewers’ replies will be sent to the hosted planner.",
        );
    }
    if batch.lead.round.as_ref().is_some_and(|r| r.automatic) {
        f.text(
            "warn",
            "Automatic fixes are on. Fixes wait for a matching commit.",
        );
        f.text("note", AUTOMATIC);
    } else {
        f.text("note", "You approve fixes before they start.");
    }
    let first = batch.readers.first().ok_or("Choose a reviewer.")?;
    f.text("label", "Prompt sent to each reviewer");
    for path in &first.review.as_ref().ok_or("Missing review packet.")?.files {
        f.text("label", path);
    }
    f.text("mono", &first.prompt);
    f.row(&[
        ("review-back", "Edit selection"),
        ("*review-start-round", "Send for review"),
    ]);
    Ok(())
}

impl Frame {
    fn review_decisions(&mut self, round: &panel::Round, reviewers: &[String], page: usize) {
        const PAGE: usize = 8;
        let paths = round.paths();
        let start = page * PAGE;
        self.text("label", "Reviewer decisions by file");
        if round.conflicted() {
            self.text("warn", "Unresolved reviews · Check conflicting, held or missing decisions in the original replies.");
        }
        for (index, path) in paths.iter().enumerate().skip(start).take(PAGE) {
            if let Some(decision) = round.consensus(path) {
                self.text("body", format!("{path} · All reviewers · {decision}"));
                continue;
            }
            self.text("warn", format!("{path} · Unresolved"));
            for (id, name) in round.members.iter().zip(reviewers) {
                let decision = round
                    .ballots
                    .get(id)
                    .and_then(|votes| votes.get(index))
                    .map_or("Missing or invalid decision", String::as_str);
                self.text("note", format!("{name} · {}", clip(decision, 52)));
            }
        }
        if paths.len() > PAGE {
            self.text(
                "note",
                format!(
                    "Files {}–{} of {}",
                    start + 1,
                    (start + PAGE).min(paths.len()),
                    paths.len()
                ),
            );
            if start > 0 {
                self.button("newer", "Previous files");
            }
            if start + PAGE < paths.len() {
                self.button("older", "Next files");
            }
        }
    }

    fn retry_review(&mut self, db: &Db, job: &Job, desk: &Desk) {
        let name = reviewer_name(db, &job.route);
        let role = if job.planner { "Planner" } else { "Reviewer" };
        self.text("warn", format!("{role} · {name} · No verified reply"));
        let request = format!("review-retry:{}", job.id);
        let label = format!("Retry {} once", clip(&name, 32));
        if desk.confirm == request {
            self.text("warn", "The first request may have already used your allowance. Sending this request again may use more. Saved replies will be kept.");
            self.row(&[
                ("dismiss", "Keep paused"),
                (&format!("*review-retry-now:{}", job.id), &label),
            ]);
        } else {
            self.button(&request, &format!("{label}…"));
        }
    }

    pub(in crate::native) fn combined_review(
        &mut self,
        db: &Db,
        j: &Job,
        round: &panel::Round,
        desk: &Desk,
    ) {
        self.integration_entry(db, j);
        let mut reviewers = Vec::new();
        let mut answered = 0;
        for (index, member) in round.members.iter().enumerate() {
            let number = index + 1;
            if let Ok(reader) = db.job(member) {
                if j.state == "Collecting" && panel::recovery::uncertain(reader) {
                    self.retry_review(db, reader, desk);
                }
                answered += usize::from(reader.state == "Answered");
                reviewers.push(format!("{number} · {}", destination(db, &reader.route)));
            } else {
                let name = format!("{number} · Reviewer unavailable");
                self.text("warn", &name);
                reviewers.push(name);
            }
        }
        let uncertain = panel::recovery::uncertain(j);
        if uncertain {
            self.retry_review(db, j, desk);
        }
        if j.state != "Collecting" && (j.plan.is_some() || !round.ballots.is_empty()) {
            self.review_decisions(round, &reviewers, desk.page);
        }
        match j.state.as_str() {
            _ if j.state == "Collecting" || uncertain => {
                self.button("review-cancel", "Cancel combined review")
            }
            "Awaiting commit" => {
                self.text("note", if round.automatic {
                    "Commit the reviewed changes in the original checkout. Eligible fixes start when Prism finds a match. After a restart, choose Check commit."
                } else {
                    "Commit the reviewed changes in the original checkout, then check the commit to review proposed fixes."
                });
                self.row(&[
                    ("review-check-commit", "Check commit"),
                    ("review-cancel", "Cancel pending fixes"),
                ]);
            }
            _ => {}
        }
        let open = desk.expanded.contains("reviewers");
        let verb = if open { "Hide" } else { "Show" };
        self.row(&[
            (
                "expand:reviewers",
                &format!(
                    "{verb} reviewers · {answered} of {} replied",
                    reviewers.len()
                ),
            ),
            (&format!("thread:{}", j.parent), "Original task"),
        ]);
        if open {
            self.text("label", "Open original replies");
            for (id, name) in round.members.iter().zip(reviewers) {
                if let Ok(reader) = db.job(id) {
                    self.link(&format!("thread:{id}"), &name, &reader.state, false);
                }
            }
        }
    }

    pub(in crate::native) fn review_rounds(&mut self, db: &Db, j: &Job, p: &Project) {
        if !j.planner && j.review.is_none() {
            let mut pending = false;
            for lead in db
                .jobs
                .iter()
                .filter(|lead| lead.parent == j.id && lead.round.is_some())
            {
                pending |= panel::pending(lead);
                self.link(
                    &format!("thread:{}", lead.id),
                    "Combined review",
                    &format!("{} · {}", destination(db, &lead.route), lead.state),
                    false,
                );
            }
            if j.state == "Review" && !j.removed && !j.archived && j.followup.is_none() && !pending
            {
                if p.reviews.enabled {
                    self.button("review-multi", "Multi-model review…");
                } else {
                    self.button("panel:settings", "Set up multi-model review…");
                }
            }
        }
    }
}
