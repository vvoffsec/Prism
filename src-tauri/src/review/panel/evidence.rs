//! Keep review evidence tied to the reader job and the original path order.
use super::Round;

pub(super) fn request(paths: &[String]) -> String {
    let example = serde_json::to_string(&vec!["<decision>"; paths.len()]).unwrap();
    format!(
        "{}\nFirst line format (replace each placeholder with your own decision, one per path):\n\
         BALLOT {example}\n\
         Use exactly one space after BALLOT. Keep the entire array on that same line.\n\
         The review body starts on the next line, outside the ballot array. \
         Follow the exact format requested in the acceptance criteria. \
         Use plain text unless the criteria explicitly request JSON.",
        legacy_request(paths)
    )
}

pub(super) fn strip_request<'a>(packet: &'a str, paths: &[String]) -> &'a str {
    packet
        .strip_suffix(&request(paths))
        .or_else(|| packet.strip_suffix(&legacy_request(paths)))
        .unwrap_or(packet)
}

fn legacy_request(paths: &[String]) -> String {
    let paths = serde_json::to_string(paths).expect("string paths serialize as JSON");
    format!(
        "\n\nEnd of patch. On the first nonblank line write exactly BALLOT followed by one space \
         and a single JSON array of strings. Give one decision per path in this order {paths}.\n\
         Use \"keep\" for no change, \"hold\" whenever uncertain, or \"fix:<key>\" for one specific remedy. \
         Use the key named in the criteria if you agree with that remedy. Otherwise choose a key describing your proposed change. Use at most 48 characters, \
         lowercase ASCII letters and digits with single hyphens between words. Use identical keys only for the same remedy. \
         On the following lines give your normal review in the requested format. Do not repeat the marker. \
         Malformed or incomplete replies require manual approval."
    )
}

fn valid(decision: &str) -> bool {
    matches!(decision, "keep" | "hold")
        || decision.strip_prefix("fix:").is_some_and(|key| {
            key.len() <= 48
                && key.split('-').all(|word| {
                    !word.is_empty()
                        && word
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
        })
}

pub(super) fn parse(reply: &str, count: usize) -> Option<Vec<String>> {
    let mut lines = reply.lines().filter(|line| !line.trim().is_empty());
    let array = lines.next()?.strip_prefix("BALLOT ")?;
    if !array.starts_with('[') || lines.next().is_none() || reply.matches("BALLOT").count() != 1 {
        return None;
    }
    let ballot: Vec<String> = serde_json::from_str(array).ok()?;
    (ballot.len() == count && ballot.iter().all(|d| valid(d))).then_some(ballot)
}

impl Round {
    pub(crate) fn snapshot_id(&self) -> &str {
        &self.snapshot
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    pub fn record(&mut self, id: &str, reply: &str) {
        if self.members.iter().any(|member| member == id) {
            self.ballots.insert(
                id.to_owned(),
                parse(reply, self.paths.len()).unwrap_or_default(),
            );
        }
    }

    // Recheck persisted evidence too. Older rounds have no ballots.
    pub(crate) fn complete(&self) -> bool {
        !self.members.is_empty()
            && self.ballots.len() == self.members.len()
            && self.members.iter().enumerate().all(|(i, id)| {
                !self.members[..i].contains(id)
                    && self.ballots.get(id).is_some_and(|votes| {
                        votes.len() == self.paths.len() && votes.iter().all(|d| valid(d))
                    })
            })
    }

    pub(crate) fn vote(&self, member: &str, index: usize) -> Option<&str> {
        let votes = self.ballots.get(member)?;
        let vote = votes.get(index)?;
        (votes.len() == self.paths.len() && valid(vote)).then_some(vote)
    }

    // Only the structured fields describe scope. Free text cannot prove
    // that an undispatched proposal is independent of the selected repairs.
    pub(crate) fn proposal<'a>(&self, prompt: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
        let (_, paths) = super::scope(prompt)?;
        let keys = super::remedies(prompt)?;
        (keys.len() == paths.len()
            && keys.iter().all(|key| valid(key))
            && paths
                .iter()
                .all(|path| self.paths.iter().any(|p| p == path)))
        .then(|| paths.into_iter().zip(keys).collect())
    }

    fn unanimous(&self, index: usize) -> Option<&str> {
        let mut ballots = self.ballots.values();
        let first = &ballots.next()?[index];
        (first != "hold" && ballots.all(|b| b[index] == *first)).then_some(first)
    }

    pub fn consensus(&self, path: &str) -> Option<&str> {
        let index = self.paths.iter().position(|p| p == path)?;
        if !self.complete() {
            return None;
        }
        self.unanimous(index)
    }

    pub fn conflicted(&self) -> bool {
        self.paths.is_empty()
            || !self.complete()
            || (0..self.paths.len()).any(|i| self.unanimous(i).is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy_round() -> Round {
        serde_json::from_value(serde_json::json!({
            "members": ["one", "two"], "paths": ["z", "a"],
            "automatic": true, "ai": false, "snapshot": "patch", "content": "content",
            "revision": 1, "settings": {}
        }))
        .unwrap()
    }

    #[test]
    fn request_preserves_path_order_and_escapes_names() {
        let prompt = request(&["z,\"".into(), "a".into()]);
        assert!(prompt.contains(r#"["z,\"","a"]"#));
        assert!(prompt.contains("\nBALLOT [\"<decision>\",\"<decision>\"]\n"));
        assert!(request(&["a".into()]).contains("\nBALLOT [\"<decision>\"]\n"));
        assert!(prompt.contains("outside the ballot array"));
        assert!(prompt.contains("exact format requested in the acceptance criteria"));
        assert!(prompt.contains("plain text unless the criteria explicitly request JSON"));
    }

    #[test]
    fn strip_only_complete_current_or_saved_reader_instructions() {
        let paths = ["a".into()];
        for suffix in [request(&paths), legacy_request(&paths)] {
            let packet = format!("patch{suffix}");
            assert_eq!(strip_request(&packet, &paths), "patch");
            assert_eq!(strip_request(&packet, &["b".into()]), packet);
        }
    }

    #[test]
    fn only_distinct_members_can_agree_on_the_original_paths() {
        let mut round = legacy_round();
        let reply = "\r\nBALLOT [\"fix:check-utf8\", \"keep\"]\r\nCheck decoding.";
        assert!(round.conflicted());
        round.record("one", reply);
        round.record("unknown", reply);
        assert_eq!(round.ballots.len(), 1);
        assert_eq!(round.consensus("z"), None);
        round.record("two", reply);
        assert!(!round.conflicted());
        assert_eq!(round.consensus("z"), Some("fix:check-utf8"));
        assert_eq!(round.consensus("a"), Some("keep"));
        assert_eq!(round.consensus("Z"), None);
        round.members[1] = "one".into();
        assert_eq!(round.consensus("z"), None);
        round.members.clear();
        round.ballots.clear();
        assert!(round.conflicted());
        assert_eq!(round.consensus("z"), None);
    }

    #[test]
    fn disagreement_or_hold_prevents_consensus_on_that_path() {
        let mut round = legacy_round();
        round.record("one", "BALLOT [\"fix:trim\",\"keep\"]\nTrim whitespace.");
        for other in ["fix:preserve", "hold", "keep"] {
            round.record("two", &format!("BALLOT [\"{other}\",\"keep\"]\nReview."));
            assert!(round.conflicted());
            assert_eq!(round.consensus("z"), None);
            assert_eq!(round.consensus("a"), Some("keep"));
        }
        round.record("one", "BALLOT [\"hold\",\"keep\"]\nUnsure.");
        round.record("two", "BALLOT [\"hold\",\"keep\"]\nUnsure.");
        assert_eq!(round.consensus("z"), None);
        round.record("two", "Prose only.");
        assert!(round.ballots["two"].is_empty());
        assert_eq!(round.consensus("a"), None);
    }

    #[test]
    fn require_one_complete_marker_then_a_review() {
        for reply in [
            "BALLOT\n[\"keep\"]\nOk.",
            "BALLOT\r\n[\"keep\"]\r\nOk.",
            "BALLOT [\n\"keep\"]\nOk.",
            "BALLOT  [\"keep\"]\nOk.",
            "BALLOT [\"<decision>\"]\nOk.",
            "Intro\nBALLOT [\"keep\"]\nOk.",
            "BALLOT [\"keep\"]\n \n",
            "BALLOT [\"keep\"]\nOk.\n BALLOT [\"hold\"]",
            "BALLOT [\"keep\"]\nBALLOT  [\"hold\"]",
            "BALLOT [\"keep\"] more\nOk.",
            "BALLOT [\"keep\", \"keep\"]\nOk.",
            "BALLOT []\nOk.",
            "BALLOT [null]\nOk.",
            "BALLOT [\"Keep\"]\nOk.",
        ] {
            assert_eq!(parse(reply, 1), None, "{reply}");
        }
        for key in [
            "",
            "-bad",
            "bad-",
            "two--words",
            "space here",
            "Bad",
            "résumé",
            "a_b",
        ] {
            assert!(!valid(&format!("fix:{key}")), "{key}");
        }
        assert!(valid(&format!("fix:{}", "a".repeat(48))));
        assert!(!valid(&format!("fix:{}", "a".repeat(49))));
    }
}
