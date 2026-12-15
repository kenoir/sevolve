//! Loading repository history into a flat, time-ordered list of commits.
//!
//! Two sources are supported:
//! * a git repository (we shell out to `git log`, so no libgit2 is needed);
//! * a plain-text log in gource's "custom" format: `timestamp|user|A|M|D|path`.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::report::progress_done;
use crate::{info, progress};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Add,
    Modify,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub action: Action,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct Commit {
    /// Unix timestamp (seconds).
    pub time: i64,
    pub author: String,
    pub changes: Vec<Change>,
}

/// Load history from `path`: a git work tree (or any directory inside one), or a custom log file.
pub fn load(path: &Path) -> Result<Vec<Commit>, String> {
    let mut commits = if path.is_file() {
        load_custom(path)?
    } else {
        load_git(path)?
    };
    // git log --reverse is already ordered, but author dates can go backwards (rebases,
    // cherry-picks), and custom logs may be unsorted. A stable sort keeps commit order for ties.
    commits.sort_by_key(|c| c.time);
    commits.retain(|c| !c.changes.is_empty());
    if commits.is_empty() {
        return Err(format!("no file changes found in {}", path.display()));
    }
    Ok(commits)
}

/// Load several repositories into one timeline. With more than one, every path is prefixed
/// with its repository's name (made unique), so each repository becomes a top-level cluster.
/// Returns the commits and the repository names.
pub fn load_many(paths: &[PathBuf]) -> Result<(Vec<Commit>, Vec<String>), String> {
    let mut names: Vec<String> = Vec::new();
    for path in paths {
        let base = repo_name(path);
        let mut name = base.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        names.push(name);
    }
    if paths.len() == 1 {
        return Ok((load(&paths[0])?, names));
    }
    let mut all = Vec::new();
    for (path, name) in paths.iter().zip(&names) {
        info!("repository {name}: {}", path.display());
        let mut commits = load(path)?;
        for c in &mut commits {
            for ch in &mut c.changes {
                ch.path = format!("{name}/{}", ch.path);
            }
        }
        all.append(&mut commits);
    }
    all.sort_by_key(|c| c.time);
    Ok((all, names))
}

/// A display name for a repository: its folder name (or a log file's name without extension).
pub fn repo_name(path: &Path) -> String {
    let path = if path.is_file() { path.with_extension("") } else { path.to_path_buf() };
    fs::canonicalize(&path)
        .unwrap_or(path)
        .file_name()
        .map(|n| n.to_string_lossy().replace('/', "_"))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "repo".to_string())
}

const COMMIT_MARKER: &str = "\u{1}sevolve\u{1}";

fn load_git(repo: &Path) -> Result<Vec<Commit>, String> {
    // Counting commits is fast, and lets us show a percentage while reading.
    let total = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-list", "--count", "HEAD"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("failed to run git (is it installed?): {e}"))?;
    if !total.status.success() {
        return Err(format!("{} is not a git repository with any commits", repo.display()));
    }
    let total: usize = String::from_utf8_lossy(&total.stdout).trim().parse().unwrap_or(0);
    info!("reading {total} commits with git log...");

    // Not --reverse: git would then buffer the entire history before printing anything.
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "core.quotepath=off", "log", "--no-renames", "--name-status", "--no-color"])
        .arg(format!("--pretty=format:{COMMIT_MARKER}%at|%aN"))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("failed to run git: {e}"))?;

    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut commits = Vec::with_capacity(total);
    let mut line = Vec::new();
    let mut last_report = Instant::now();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("reading git output: {e}")),
        }
        let text = String::from_utf8_lossy(&line);
        parse_git_line(&mut commits, text.trim_end_matches(['\n', '\r']));
        if last_report.elapsed() > Duration::from_millis(250) {
            last_report = Instant::now();
            let pct = if total > 0 { commits.len() as f32 * 100.0 / total as f32 } else { 0.0 };
            progress!("reading history: {} / {total} commits ({pct:.0}%)", commits.len());
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    progress_done();
    if !status.success() {
        return Err(format!("git log failed in {} ({status})", repo.display()));
    }
    commits.reverse(); // oldest first
    Ok(commits)
}

#[cfg(test)]
fn parse_git_log(text: &str) -> Vec<Commit> {
    let mut commits = Vec::new();
    for line in text.lines() {
        parse_git_line(&mut commits, line);
    }
    commits
}

fn parse_git_line(commits: &mut Vec<Commit>, line: &str) {
    if let Some(header) = line.strip_prefix(COMMIT_MARKER) {
        let (time, author) = header.split_once('|').unwrap_or((header, "unknown"));
        commits.push(Commit {
            time: time.trim().parse().unwrap_or(0),
            author: author.to_string(),
            changes: Vec::new(),
        });
        return;
    }
    let Some(commit) = commits.last_mut() else { return };
    let Some((status, path)) = line.split_once('\t') else { return };
    let action = match status.chars().next() {
        Some('A') => Action::Add,
        Some('D') => Action::Delete,
        Some('M' | 'T') => Action::Modify,
        _ => return,
    };
    commit.changes.push(Change { action, path: unquote(path) });
}

/// git quotes paths containing unusual characters (`"a\tb"`); undo the common escapes.
fn unquote(path: &str) -> String {
    let Some(inner) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return path.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn load_custom(file: &Path) -> Result<Vec<Commit>, String> {
    info!("reading custom log {}...", file.display());
    let text = fs::read_to_string(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let mut commits: Vec<Commit> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, '|').collect();
        let [time, user, action, path] = parts[..] else {
            return Err(format!("{}:{}: expected timestamp|user|A/M/D|path", file.display(), n + 1));
        };
        let time: i64 = time
            .trim()
            .parse()
            .map_err(|_| format!("{}:{}: bad timestamp {time:?}", file.display(), n + 1))?;
        let action = match action.trim() {
            "A" => Action::Add,
            "D" => Action::Delete,
            _ => Action::Modify,
        };
        let change = Change { action, path: path.trim().to_string() };
        // Consecutive lines with the same time and user form one commit.
        match commits.last_mut() {
            Some(c) if c.time == time && c.author == user => c.changes.push(change),
            _ => commits.push(Commit { time, author: user.to_string(), changes: vec![change] }),
        }
    }
    Ok(commits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_output() {
        let text = format!(
            "{m}100|Ada\nA\tsrc/main.rs\nM\tREADME.md\n\n{m}200|Bob Smith\nD\tsrc/main.rs\nT\t\"we\\tird\"\n",
            m = COMMIT_MARKER
        );
        let commits = parse_git_log(&text);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].author, "Ada");
        assert_eq!(commits[0].changes.len(), 2);
        assert_eq!(commits[0].changes[0].action, Action::Add);
        assert_eq!(commits[1].time, 200);
        assert_eq!(commits[1].author, "Bob Smith");
        assert_eq!(commits[1].changes[0].action, Action::Delete);
        assert_eq!(commits[1].changes[1].path, "we\tird");
    }
}
