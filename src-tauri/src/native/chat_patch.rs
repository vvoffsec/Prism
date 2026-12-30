//! One bounded, transient preview per open worker. Only Changes builds a review packet.
use super::*;
use crate::review::diff;
use std::{cell::RefCell, sync::OnceLock};

const FILES: usize = 6;
const ROWS: usize = 5;
struct Row {
    path: String,
    status: String,
    plus: usize,
    minus: usize,
    lines: Vec<(&'static str, String, String)>,
    note: String,
}
impl Row {
    fn from_file(file: diff::File) -> Self {
        let mut plus = 0;
        let mut minus = 0;
        let mut lines = vec![];
        let mut started = false;
        let mut finished = false;
        let mut truncated = false;
        for (a, b, s) in file.lines() {
            let kind = match (a, b) {
                (Some(_), None) => {
                    minus += 1;
                    "minus"
                }
                (None, Some(_)) => {
                    plus += 1;
                    "plus"
                }
                (Some(_), Some(_)) if started => "same",
                _ => {
                    if started {
                        finished = true
                    }
                    continue;
                }
            };
            started = true;
            if finished || lines.len() >= ROWS {
                continue;
            }
            let line = s.get(1..).unwrap_or("").replace('\t', "    ");
            truncated |= line.chars().count() > 110;
            lines.push((kind, b.or(a).unwrap().to_string(), view::clip(&line, 110)));
        }
        // Keep at most one trailing line of context.
        while lines.len() > 1
            && lines[lines.len() - 1].0 == "same"
            && lines[lines.len() - 2].0 == "same"
        {
            lines.pop();
        }
        let shown = lines.iter().filter(|l| l.0 != "same").count();
        let note = if !file.omitted.is_empty() {
            file.omitted
        } else if plus + minus > shown || truncated {
            "Excerpt".to_owned()
        } else if lines.is_empty() {
            if file.new {
                "Empty file"
            } else {
                "No text changes"
            }
            .to_owned()
        } else {
            String::new()
        };
        Self {
            status: file.label.split(" · ").next().unwrap_or("Changed").into(),
            path: file.path,
            plus,
            minus,
            lines,
            note,
        }
    }
}
struct Summary {
    total: usize,
    files: Vec<Row>,
}
struct Load {
    id: String,
    event: u64,
    result: Arc<OnceLock<Result<Summary>>>,
    selected: Option<usize>,
}
#[derive(Default)]
pub(super) struct Cache(RefCell<Option<Load>>);
impl Cache {
    pub(super) fn pick(&mut self, arg: &str) -> Result<()> {
        let load = self.0.get_mut().as_mut().ok_or("Reopen the thread.")?;
        let i = arg.parse::<usize>().map_err(err)?;
        if !matches!(load.result.get(),Some(Ok(s)) if i<s.files.len()) {
            return Err("File list changed.".into());
        }
        load.selected = if load.selected == Some(i) {
            None
        } else {
            Some(i)
        };
        Ok(())
    }
    pub(super) fn selected_path(&self) -> Option<String> {
        let cache = self.0.borrow();
        let load = cache.as_ref()?;
        Some(
            load.result
                .get()?
                .as_ref()
                .ok()?
                .files
                .get(load.selected?)?
                .path
                .clone(),
        )
    }
    pub(super) fn render(&self, f: &mut Frame, j: &Job, core: &Host) {
        let mut cache = self.0.borrow_mut();
        if cache
            .as_ref()
            .is_none_or(|c| c.id != j.id || c.event != j.event)
        {
            let result = Arc::new(OnceLock::new());
            *cache = Some(Load {
                id: j.id.clone(),
                event: j.event,
                result: result.clone(),
                selected: Some(0),
            });
            let dest = Arc::downgrade(&result);
            let id = j.id.clone();
            let core = core.clone();
            thread::spawn(move || {
                if dest.strong_count() == 0 {
                    return;
                }
                let summary = diff::preview(&core, &id, FILES).map(|(files, total)| Summary {
                    total,
                    files: files.into_iter().map(Row::from_file).collect(),
                });
                if let Some(slot) = dest.upgrade() {
                    let _ = slot.set(summary);
                    core.app.dirty.store(true, Ordering::Release);
                }
            });
        }
        let load = cache.as_ref().unwrap();
        f.buttons.insert("review-open".into());
        let summary = match load.result.get() {
            None => {
                f.emit("patch-head", "review-open", "Reading changes…");
                return;
            }
            Some(Err(_)) => {
                f.emit("patch-head", "review-open", "Preview unavailable");
                return;
            }
            Some(Ok(s)) => s,
        };
        let name = match summary.total {
            0 => "No file changes".into(),
            1 => "1 file changed".into(),
            n => format!("{n} files changed"),
        };
        f.emit("patch-head", "review-open", &name);
        for (i, file) in summary.files.iter().enumerate() {
            let selected = load.selected == Some(i);
            let key = format!("patch:{i}");
            f.buttons.insert(key.clone());
            let (path, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            let value = [
                view::clip(&name.replace('\x1f', "�"), 28),
                view::clip(&path.replace('\x1f', "�"), 20),
                file.status.clone(),
                format!("+{}", file.plus),
                format!("−{}", file.minus),
                file.note.clone(),
            ]
            .join("\x1f");
            f.emit(
                if selected {
                    "patch-picked"
                } else {
                    "patch-file"
                },
                &key,
                &value,
            );
            if selected {
                for (kind, num, text) in &file.lines {
                    f.emit(kind, num, text)
                }
            }
        }
        if summary.total > FILES {
            f.button("review-open", &format!("View all {} files", summary.total))
        }
        f.line()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caps_the_excerpt_and_keeps_omissions_explicit() {
        let row = Row::from_file(diff::File {
            patch: format!("@@ -0,0 +1,8 @@\n{}", "+hello\n".repeat(8)),
            ..Default::default()
        });
        assert_eq!(row.plus, 8);
        assert_eq!(row.lines.len(), ROWS);
        assert_eq!(row.note, "Excerpt");
        let row = Row::from_file(diff::File {
            omitted: "Binary or non-UTF-8".into(),
            ..Default::default()
        });
        assert!(row.lines.is_empty());
        assert_eq!(row.note, "Binary or non-UTF-8");
    }
    #[test]
    fn counts_all_hunks_while_only_previewing_the_first() {
        let row = Row::from_file(diff::File {
            path: "src/list.rs".into(),
            label: "Modified · src/list.rs".into(),
            patch: concat!(
                "--- a/list\n+++ b/list\n@@ -1,2 +1,3 @@\n before\n-old\n+replacement\n",
                "+new\n@@ -20 +21 @@\n-later\n+hidden\n"
            )
            .into(),
            ..Default::default()
        });
        assert_eq!((row.plus, row.minus), (3, 2));
        assert_eq!(row.lines.len(), 3);
        assert_eq!(&row.lines[0], &("minus", "2".into(), "old".into()));
        assert_eq!(row.lines[2].1, "3");
        assert_eq!(row.note, "Excerpt");
    }
}
