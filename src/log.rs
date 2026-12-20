//! The log of questions and answers, and the `history` and `usage` commands that read it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::agent::{Answer, Spend};
use crate::config::{self, Config};
use crate::term::{Local, Paint};

/// What became of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Run straight away.
    Ran,
    /// Put on the prompt.
    Edited,
    /// Followed by another question.
    Refined,
    Cancelled,
    /// An answer in words.
    Read,
    /// Printed by `boffin ask`.
    Printed,
    /// No agent answered.
    Failed,
}

impl Action {
    fn shown(self, paint: Paint) -> String {
        match self {
            Self::Ran => paint.green("ran"),
            Self::Edited => paint.cyan("put on prompt"),
            Self::Refined => paint.dim("refined"),
            Self::Cancelled => paint.dim("cancelled"),
            Self::Read => paint.dim("answered"),
            Self::Printed => paint.dim("printed"),
            Self::Failed => paint.red("failed"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Unix time.
    pub at: i64,
    pub question: String,
    #[serde(default)]
    pub cwd: String,
    /// Who answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// How long the agent that answered took.
    #[serde(default)]
    pub secs: f64,
    #[serde(default)]
    pub spend: Spend,
    /// Agents that failed first, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<(String, String)>,
    pub action: Action,
}

impl Entry {
    /// An answer whose fate isn't known yet: cancelled, unless something else happens to it.
    pub fn answered(question: &str, answer: &Answer) -> Self {
        Self {
            agent: Some(answer.agent.clone()),
            command: answer.reply.command.clone(),
            note: answer.reply.note.clone(),
            secs: answer.secs,
            spend: answer.spend,
            failed: answer.failed.clone(),
            ..Self::failed(question, &[])
        }
        .with(Action::Cancelled)
    }

    pub fn failed(question: &str, failed: &[(String, String)]) -> Self {
        Self {
            at: now(),
            question: question.to_owned(),
            cwd: std::env::current_dir()
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
            agent: None,
            command: String::new(),
            note: String::new(),
            secs: 0.0,
            spend: Spend::default(),
            failed: failed.to_vec(),
            action: Action::Failed,
        }
    }

    pub fn with(mut self, action: Action) -> Self {
        self.action = action;
        self
    }

    /// Adds this to the log. Failing to isn't worth interrupting anyone for.
    pub fn save(&self, config: &Config) {
        if config.save_history {
            let _ = self.append();
        }
    }

    fn append(&self) -> io::Result<()> {
        fs::create_dir_all(config::state_dir())?;
        let mut line = serde_json::to_string(self)?;
        line.push('\n');
        // One write in append mode, so shells that finish together don't mix their lines.
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path())?
            .write_all(line.as_bytes())
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn path() -> PathBuf {
    config::state_dir().join("history.jsonl")
}

fn load() -> Result<Vec<Entry>, String> {
    match fs::read_to_string(path()) {
        // Lines from another version that can't be read are skipped.
        Ok(text) => Ok(text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path().display())),
    }
}

pub fn clear() -> Result<(), String> {
    match fs::remove_file(path()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", path().display())),
        _ => Ok(()),
    }
}

/// `boffin history`
pub fn history(limit: usize, search: &str) -> Result<String, String> {
    Ok(render_history(
        &load()?,
        limit,
        search,
        now(),
        Paint::stdout(),
    ))
}

fn render_history(entries: &[Entry], limit: usize, search: &str, now: i64, paint: Paint) -> String {
    let search = search.to_lowercase();
    let found: Vec<_> = entries
        .iter()
        .filter(|e| {
            [&e.question, &e.command, &e.note]
                .iter()
                .any(|s| s.to_lowercase().contains(&search))
        })
        .collect();
    if found.is_empty() {
        return match search.is_empty() {
            true => "Nothing asked yet. Press ? at an empty prompt.\n".into(),
            false => format!("Nothing about {search:?}.\n"),
        };
    }
    let shown = &found[found.len().saturating_sub(limit)..];
    let today = Local::at(now);
    let mut out = String::new();
    let mut day = None;
    for entry in shown {
        let at = Local::at(entry.at);
        if day != Some(at.day_number()) {
            day = Some(at.day_number());
            let _ = writeln!(out, "\n{}", paint.bold(at.day_name(today)));
        }
        let mut details = vec![entry.action.shown(paint)];
        if let Some(agent) = &entry.agent {
            details.push(paint.dim(format!("{agent} {:.1}s", entry.secs)));
        }
        let _ = writeln!(
            out,
            "  {}  {}  {}",
            paint.dim(format!("{:02}:{:02}", at.hour, at.minute)),
            entry.question,
            details.join(&paint.dim(" · "))
        );
        for (i, line) in entry.command.lines().enumerate() {
            let lead = if i == 0 { "❯" } else { " " };
            let _ = writeln!(out, "         {} {}", paint.green(lead), paint.green(line));
        }
        if entry.command.is_empty() {
            for line in entry.note.lines() {
                let _ = writeln!(out, "         {}", paint.dim(line));
            }
            if entry.action == Action::Failed {
                for (name, why) in &entry.failed {
                    let _ = writeln!(out, "         {}", paint.dim(format!("{name}: {why}")));
                }
            }
        }
    }
    if found.len() > shown.len() {
        let more = format!(
            "{} of {}. See more with: boffin history -n {}",
            shown.len(),
            found.len(),
            found.len()
        );
        let _ = writeln!(out, "\n{}", paint.dim(more));
    }
    out
}

/// `boffin usage`
pub fn usage(days: i64) -> Result<String, String> {
    Ok(render_usage(&load()?, days, now(), Paint::stdout()))
}

#[derive(Default)]
struct Tally {
    answers: usize,
    failures: usize,
    secs: f64,
    spend: Spend,
}

fn render_usage(entries: &[Entry], days: i64, now: i64, paint: Paint) -> String {
    let today = Local::at(now).day_number();
    let age = |e: &Entry| today - Local::at(e.at).day_number();
    let entries: Vec<_> = entries
        .iter()
        .filter(|e| (0..days).contains(&age(e)))
        .collect();
    let period = if days == 1 {
        "today".to_owned()
    } else {
        format!("last {days} days")
    };
    if entries.is_empty() {
        return format!("Nothing asked: {period}.\n");
    }

    let mut tallies: HashMap<&str, Tally> = HashMap::new();
    for entry in &entries {
        if let Some(agent) = &entry.agent {
            let t = tallies.entry(agent).or_default();
            t.answers += 1;
            t.secs += entry.secs;
            t.spend.add(entry.spend);
        }
        for (name, _) in &entry.failed {
            tallies.entry(name).or_default().failures += 1;
        }
    }
    let mut rows: Vec<_> = tallies.into_iter().collect();
    rows.sort_by(|(a, x), (b, y)| y.answers.cmp(&x.answers).then(a.cmp(b)));

    let mut out = format!(
        "\n{}  {}\n\n",
        paint.bold("boffin usage"),
        paint.dim(period)
    );
    let count = |action| entries.iter().filter(|e| e.action == action).count();
    let mut summary = vec![paint.bold(plural(entries.len(), "question"))];
    for (action, label) in [
        (Action::Ran, "run"),
        (Action::Edited, "put on prompt"),
        (Action::Refined, "refined"),
        (Action::Read, "answered"),
        (Action::Printed, "printed"),
        (Action::Cancelled, "cancelled"),
        (Action::Failed, "failed"),
    ] {
        if count(action) > 0 {
            summary.push(format!("{} {label}", count(action)));
        }
    }
    let _ = writeln!(out, "  {}\n", summary.join(&paint.dim(" · ")));

    const BAR: usize = 16;
    let most = rows
        .iter()
        .map(|(_, t)| t.answers)
        .max()
        .unwrap_or(0)
        .max(1);
    let width = rows
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(0)
        .max("agent".len());
    let header = format!(
        "{:<width$}  {:<BAR$}  {:>7}  {:>6}  {:>8}  {:>7}  {:>7}  {:>7}",
        "agent", "", "answers", "failed", "avg time", "in", "out", "cost"
    );
    let _ = writeln!(out, "  {}", paint.dim(header));
    for (name, t) in &rows {
        // At least one block for any answer at all.
        let filled = (t.answers * BAR).div_ceil(most);
        let time = match t.answers {
            0 => "–".to_owned(),
            n => format!("{:.1}s", t.secs / n as f64),
        };
        let failures = format!("{:>6}", t.failures);
        let _ = writeln!(
            out,
            "  {name:<width$}  {}{}  {:>7}  {}  {time:>8}  {:>7}  {:>7}  {:>7}",
            paint.cyan("█".repeat(filled)),
            paint.dim("░".repeat(BAR - filled)),
            t.answers,
            if t.failures > 0 {
                paint.yellow(failures)
            } else {
                paint.dim(failures)
            },
            tokens(t.spend.input),
            tokens(t.spend.output),
            t.spend.cost.map_or("–".to_owned(), money),
        );
    }

    if days > 1 {
        let shown = days.min(30) as usize;
        let mut per_day = vec![0usize; shown];
        for entry in &entries {
            if let Some(n) = per_day.iter_mut().rev().nth(age(entry) as usize) {
                *n += 1;
            }
        }
        let most = per_day.iter().copied().max().unwrap_or(0).max(1);
        let spark: String = per_day
            .iter()
            .map(|&n| match n {
                0 => '·',
                n => ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(n * 8).div_ceil(most) - 1],
            })
            .collect();
        let _ = writeln!(
            out,
            "\n  {}  {}  {}",
            paint.dim("per day"),
            paint.cyan(spark),
            paint.dim(format!("{shown} days, up to {most} a day"))
        );
    }

    if rows.iter().any(|(_, t)| t.spend.cost.is_some()) {
        let note = "cost is the API price the CLI reports; on a subscription you aren't billed it";
        let _ = writeln!(out, "\n  {}", paint.dim(note));
    }
    out
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn tokens(n: Option<u64>) -> String {
    match n {
        None => "–".into(),
        Some(n @ 0..1000) => n.to_string(),
        Some(n @ 1000..999_950) => format!("{:.1}k", n as f64 / 1e3),
        Some(n) => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn money(usd: f64) -> String {
    if usd > 0.0 && usd < 0.01 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: i64 = 1_797_700_000;

    fn entry(question: &str, agent: &str, days_ago: i64, action: Action) -> Entry {
        Entry {
            at: NOON - days_ago * 86_400,
            question: question.into(),
            cwd: "/".into(),
            agent: Some(agent.into()),
            command: "ls -la".into(),
            note: "Lists files.".into(),
            secs: 2.0,
            spend: Spend {
                input: Some(1200),
                output: Some(30),
                cost: Some(0.02),
            },
            failed: Vec::new(),
            action,
        }
    }

    #[test]
    fn entries_round_trip() {
        let e = entry("q", "claude", 0, Action::Ran);
        let back: Entry = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(
            (back.question, back.spend.input, back.action),
            ("q".into(), Some(1200), Action::Ran)
        );
    }

    #[test]
    fn history_groups_limits_and_searches() {
        let log = [
            entry("first", "claude", 1, Action::Ran),
            entry("second", "claude", 0, Action::Edited),
            entry("third", "codex", 0, Action::Cancelled),
        ];
        let all = render_history(&log, 20, "", NOON, Paint::off());
        assert_eq!(all.matches("Yesterday").count(), 1);
        assert_eq!(all.matches("Today").count(), 1);
        assert!(all.find("first") < all.find("third"));
        let two = render_history(&log, 2, "", NOON, Paint::off());
        assert!(!two.contains("first") && two.contains("2 of 3"), "{two}");
        let found = render_history(&log, 20, "SECOND", NOON, Paint::off());
        assert!(found.contains("second") && !found.contains("third"));
        assert!(render_history(&log, 20, "zzz", NOON, Paint::off()).starts_with("Nothing about"));
    }

    #[test]
    fn usage_adds_up() {
        let mut fallback = entry("c", "codex", 0, Action::Ran);
        fallback.spend = Spend {
            input: Some(9000),
            output: Some(5),
            cost: None,
        };
        fallback.failed = vec![("claude".into(), "limit".into())];
        let log = [
            entry("a", "claude", 0, Action::Ran),
            entry("b", "claude", 3, Action::Cancelled),
            fallback,
            entry("old", "claude", 40, Action::Ran),
        ];
        let out = render_usage(&log, 30, NOON, Paint::off());
        assert!(out.contains("3 questions · 2 run · 1 cancelled"), "{out}");
        let row = |name: &str| -> Vec<String> {
            let line = out
                .lines()
                .find(|l| l.trim_start().starts_with(name))
                .unwrap();
            line.split_whitespace().map(String::from).collect()
        };
        assert_eq!(
            row("claude")[2..],
            ["2", "1", "2.0s", "2.4k", "60", "$0.04"]
        );
        assert_eq!(row("codex")[2..], ["1", "0", "2.0s", "9.0k", "5", "–"]);
        assert!(out.contains("█") && out.contains("per day"));
        assert!(render_usage(&log[3..], 30, NOON, Paint::off()).starts_with("Nothing asked"));
    }
}
