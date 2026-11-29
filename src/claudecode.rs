//! Claude Code running in a pane, and how to bring it back after the
//! session was stopped (a reboot, a crash, `astrum kill`).
//!
//! Claude Code writes a small file for each instance that is running,
//! `~/.claude/sessions/<pid>.json`, with the conversation's id and whether
//! it is at work. Astrum finds the one whose process is in a pane's
//! foreground job, keeps it with the session, and after a restart types
//! `claude --resume <id>` there. That is the conversation of that tab, even
//! with several tabs in the same directory, where `claude --continue`
//! would give each of them the newest one.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What a conversation that was at work is told when it is resumed.
pub const CONTINUE: &str = "The system was interrupted. Please continue with the previous work.";

/// Claude Code as it was running in a pane.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Found {
    /// The conversation's id, for `--resume`.
    pub session: String,
    /// At work, rather than waiting for its user.
    #[serde(default)]
    pub busy: bool,
    /// The options it was started with, to start it with them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

#[derive(Deserialize)]
struct Instance {
    pid: i32,
    #[serde(rename = "sessionId")]
    session: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    kind: String,
}

fn sessions_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    Some(base.join("sessions"))
}

/// Claude Code running in process group `pgid` (a pane's foreground job),
/// if it is there.
pub fn in_group(pgid: i32) -> Option<Found> {
    let dir = sessions_dir()?;
    let mut found = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(inst) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Instance>(&b).ok()) else { continue };
        if inst.pid <= 0 || inst.session.is_empty() || (!inst.kind.is_empty() && inst.kind != "interactive") {
            continue;
        }
        // (A file left behind by one that has ended has no process, or one
        // of another group, now.)
        if unsafe { libc::getpgid(inst.pid) } != pgid {
            continue;
        }
        // (Nor is a file this process's own that was last written before
        // the process was started: the number of one that ended without
        // taking its file away, given to another since.)
        if !written_by(&path, inst.pid) {
            continue;
        }
        let leader = inst.pid == pgid;
        // (At work only when it says so: one that says anything else is not told to go on.)
        found = Some(Found { session: inst.session, busy: inst.status == "busy", args: args_of(inst.pid).unwrap_or_default() });
        if leader {
            break;
        }
    }
    found
}

/// Was `file` written since process `pid` was started? Claude Code writes
/// its file again whenever what it is doing changes.
fn written_by(file: &Path, pid: i32) -> bool {
    let written = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    match (written, crate::procinfo::started_at(pid)) {
        // (Each to the second, and not read from the clock at one moment.)
        (Some(written), Some(started)) => written.as_secs() + 2 >= started,
        _ => false,
    }
}

/// The arguments a process was started with, after the program's name.
#[cfg(target_os = "linux")]
fn args_of(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut argv: Vec<String> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    if argv.last().is_some_and(|a| a.is_empty()) {
        argv.pop();
    }
    // (`node …/cli.js args`, for a copy installed with npm.)
    let skip = if argv.first().is_some_and(|p| matches!(base(p), "node" | "bun" | "deno")) { 2 } else { 1 };
    Some(argv.into_iter().skip(skip).collect())
}

#[cfg(not(target_os = "linux"))]
fn args_of(_pid: i32) -> Option<Vec<String>> {
    None
}

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Is this command line one that starts Claude Code?
pub fn is_claude(cmd: &str) -> bool {
    words(cmd).iter().find(|w| !is_assignment(w)).is_some_and(|w| base(w) == "claude")
}

/// Is this command line one that starts a conversation with Claude Code in
/// this terminal? Not one of its other commands (`claude mcp list`,
/// `claude update`), and not one that answers and ends, or runs elsewhere.
pub fn talks(cmd: &str) -> bool {
    if !is_claude(cmd) {
        return false;
    }
    let args = args_in(cmd);
    // (A bare word first is taken for a command: a prompt of one such word is rare.)
    let command = args.first().is_some_and(|a| a.chars().all(|c| c.is_ascii_lowercase() || c == '-') && !a.starts_with('-'));
    !command && !args.iter().any(|a| ELSEWHERE.contains(&a.split('=').next().unwrap_or(a)))
}

/// The options of a command line that starts Claude Code, after its name.
pub fn args_in(cmd: &str) -> Vec<String> {
    words(cmd).into_iter().skip_while(|w| is_assignment(w)).skip(1).collect()
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()))
}

// Claude Code's options that take no value, those that take one, those
// that take one or more, and those that may take one. One that is in none
// of these is not kept when a word follows it (see `kept`).
const FLAGS: &[&str] = &[
    "--allow-dangerously-skip-permissions", "--ax-screen-reader", "--bare", "--bg", "--background", "--brief", "--chrome", "--continue", "-c", "--dangerously-skip-permissions", "--desktop",
    "--disable-slash-commands", "--exclude-dynamic-system-prompt-sections", "--fork-session", "--forward-subagent-text", "--help", "-h", "--ide", "--include-hook-events",
    "--include-partial-messages", "--no-chrome", "--no-session-persistence", "--print", "-p", "--replay-user-messages", "--restricted", "--safe-mode", "--strict-mcp-config", "--tmux", "--verbose",
    "--version", "-v",
];
const ONE: &[&str] = &[
    "--model", "--fallback-model", "--permission-mode", "--permission-prompt-tool", "--permission-prompts", "--system-prompt", "--system-prompt-file", "--system-prompt-snapshot",
    "--append-system-prompt", "--append-system-prompt-file", "--settings", "--setting-sources", "--agent", "--agents", "--output-format", "--input-format", "--max-turns", "--max-budget-usd",
    "--json-schema", "--name", "-n", "--session-id", "--effort", "--autocompact", "--debug-file", "--environment", "--plugin-dir", "--plugin-url", "--remote-control-session-name-prefix",
];
const MANY: &[&str] = &["--allowedTools", "--allowed-tools", "--disallowedTools", "--disallowed-tools", "--tools", "--add-dir", "--mcp-config", "--betas", "--file"];
const MAYBE: &[&str] = &["--resume", "-r", "--from-pr", "--debug", "-d", "--worktree", "-w", "--cloud", "--teleport", "--remote-control", "--prompt-suggestions"];
// What says which conversation to start, or that it is not one to talk to here.
const DROPPED: &[&str] = &[
    "--resume", "-r", "--continue", "-c", "--session-id", "--fork-session", "--from-pr", "--print", "-p", "--bg", "--background", "--cloud", "--teleport", "--desktop", "--environment",
];
// With one of these, what was started was not a conversation in this terminal.
const ELSEWHERE: &[&str] = &["--print", "-p", "--bg", "--background", "--cloud", "--teleport", "--desktop", "--environment", "--help", "-h", "--version", "-v"];

/// The options to start Claude Code with again: those it was started with,
/// less what chose its conversation and the prompt it was given. And were
/// they all understood? An option not known here with a word after it has
/// that word as its value, or is followed by the prompt: both are left
/// out, which leaves a command line that is right either way but may lack
/// something it was started with.
pub fn kept(args: &[String]) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut sure = true;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if arg == "--" {
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            // The prompt it was started with, or part of it.
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, _)) => (name, true),
            None => (arg.as_str(), false),
        };
        let mut taken = vec![arg.clone()];
        if !inline {
            let value = |at: usize| args.get(at).is_some_and(|a| !a.starts_with('-'));
            if ONE.contains(&name) {
                if i < args.len() {
                    taken.push(args[i].clone());
                    i += 1;
                }
            } else if MANY.contains(&name) {
                while value(i) {
                    taken.push(args[i].clone());
                    i += 1;
                }
            } else if MAYBE.contains(&name) {
                if value(i) {
                    taken.push(args[i].clone());
                    i += 1;
                }
            } else if !FLAGS.contains(&name) && value(i) {
                sure = false;
                i += 1;
                continue;
            }
        }
        if !DROPPED.contains(&name) {
            out.extend(taken);
        }
    }
    (out, sure)
}

/// The command line that brings Claude Code back in a pane: its own
/// conversation when that is known, otherwise the newest one of the
/// directory. One that was at work is told to go on. And is it sure to be
/// what was running, with all its options? (Typed unasked only if so.)
pub fn resume_line(args: &[String], session: Option<&str>, busy: bool) -> (String, bool) {
    let mut line = vec!["claude".to_string()];
    let (options, sure) = kept(args);
    line.extend(options.iter().map(|a| quote(a)));
    match session {
        Some(id) => line.extend(["--resume".to_string(), quote(id)]),
        None => line.push("--continue".to_string()),
    }
    if busy {
        line.push(quote(CONTINUE));
    }
    (line.join(" "), sure && session.is_some())
}

/// A word as the shells (sh, bash, zsh, fish) all read it back.
fn quote(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// A command line split into words, as a shell would: quotes and
/// backslashes, no expansions.
fn words(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => out.extend(word.take()),
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                w.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => w.extend(chars.next()),
                        c => w.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_with(String::new).extend(chars.next()),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    out.extend(word);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_command_line_that_starts_claude_is_told_apart() {
        assert!(is_claude("claude"));
        assert!(is_claude("~/.local/bin/claude --model opus"));
        assert!(is_claude("FOO=1 claude -c"));
        assert!(!is_claude("claudette"));
        assert!(!is_claude("vim claude.md"));
        assert_eq!(args_in("FOO=1 claude --model 'a b' \"fix it\""), strings(&["--model", "a b", "fix it"]));
        // One that talks in this terminal, not another of its commands and not one that runs elsewhere.
        assert!(talks("claude") && talks("claude --model opus 'fix the build'") && talks("FOO=1 claude -c"));
        assert!(!talks("claude mcp list") && !talks("claude update") && !talks("claude -p 'say hi'") && !talks("claude --bg 'fix it'") && !talks("vim claude.md"));
    }

    #[test]
    fn its_options_are_kept_and_its_conversation_and_prompt_are_not() {
        let args = strings(&["--model", "opus", "--allowedTools", "Read", "Bash(ls *)", "--dangerously-skip-permissions", "-r", "abc", "--permission-mode=plan", "fix the build"]);
        assert_eq!(kept(&args), (strings(&["--model", "opus", "--allowedTools", "Read", "Bash(ls *)", "--dangerously-skip-permissions", "--permission-mode=plan"]), true));
        assert_eq!(kept(&strings(&["-c", "--verbose", "--", "-not-an-option"])), (strings(&["--verbose"]), true));
        assert_eq!(kept(&strings(&["-p", "say hi", "--output-format", "json"])), (strings(&["--output-format", "json"]), true));
        assert_eq!(kept(&strings(&["--effort", "high", "--verbose", "fix it"])), (strings(&["--effort", "high", "--verbose"]), true));
    }

    #[test]
    fn an_option_not_known_here_is_left_out_with_the_word_after_it() {
        // Its value, or the prompt: without both, the line is right either way, and is not typed unasked.
        assert_eq!(kept(&strings(&["--model", "opus", "--newer-option", "something", "--verbose"])), (strings(&["--model", "opus", "--verbose"]), false));
        assert_eq!(resume_line(&strings(&["--newer-option", "something"]), Some("s-1"), true), (format!("claude --resume s-1 '{CONTINUE}'"), false));
        // With nothing after it, or its value in it, there is nothing to be unsure of.
        assert_eq!(kept(&strings(&["--newer-flag", "--newer-option=7"])), (strings(&["--newer-flag", "--newer-option=7"]), true));
    }

    #[test]
    fn a_conversation_at_work_is_resumed_and_told_to_go_on() {
        // (A word after the tools is one more of them, to Claude Code as here.)
        let args = strings(&["--allowedTools", "Bash(git *)", "--model", "opus", "old prompt"]);
        assert_eq!(resume_line(&args, Some("1234-ab"), true), (format!("claude --allowedTools 'Bash(git *)' --model opus --resume 1234-ab '{CONTINUE}'"), true));
        assert_eq!(resume_line(&[], Some("1234-ab"), false), ("claude --resume 1234-ab".to_string(), true));
        // (The newest conversation of the directory is a guess at which it was.)
        assert_eq!(resume_line(&[], None, false), ("claude --continue".to_string(), false));
        assert_eq!(quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn the_instance_in_a_process_group_is_found() {
        let dir = std::env::temp_dir().join(format!("astrum-claudecode-{}", std::process::id()));
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let me = std::process::id() as i32;
        let group = unsafe { libc::getpgid(0) };
        std::fs::write(sessions.join(format!("{me}.json")), format!(r#"{{"pid":{me},"sessionId":"s-1","status":"busy","kind":"interactive"}}"#)).unwrap();
        // (One whose process has gone.)
        std::fs::write(sessions.join("1.json"), r#"{"pid":999999999,"sessionId":"s-2","status":"idle"}"#).unwrap();
        // SAFETY: tests that read CLAUDE_CONFIG_DIR are only in this module.
        unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", &dir) };
        let found = in_group(group);
        let other = in_group(group + 1);
        // One that says neither that it is at work nor that it waits is not told to go on.
        std::fs::write(sessions.join(format!("{me}.json")), format!(r#"{{"pid":{me},"sessionId":"s-1","status":"new"}}"#)).unwrap();
        let unsaid = in_group(group);
        // A file from before this process was started is not this process's:
        // one that ended left it, and its number has been given out again.
        let file = std::fs::File::options().write(true).open(sessions.join(format!("{me}.json"))).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(86_400)).unwrap();
        let stale = in_group(group);
        unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") };
        let _ = std::fs::remove_dir_all(&dir);
        let found = found.expect("found");
        assert_eq!((found.session.as_str(), found.busy), ("s-1", true));
        assert!(other.is_none());
        assert_eq!(unsaid.map(|f| f.busy), Some(false));
        assert!(stale.is_none());
    }
}
