//! Runs agent CLIs headlessly, falling back from one to the next.

use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs};

use crate::config::{self, AgentConfig, Config};
use crate::output::{self, Output};
use crate::reply::Reply;

pub use crate::output::Spend;

/// The agents boffin knows how to run, in the order setup suggests: command and product name.
///
/// To be here, a CLI needs a way to answer once without being able to change anything.
pub const BUILT_IN: [(&str, &str); 10] = [
    ("claude", "Claude Code"),
    ("agy", "Antigravity CLI"),
    ("codex", "Codex CLI"),
    ("gemini", "Gemini CLI"),
    ("copilot", "GitHub Copilot CLI"),
    ("cursor-agent", "Cursor CLI"),
    ("grok", "Grok Build"),
    ("qwen", "Qwen Code"),
    ("droid", "Factory Droid"),
    // Last: free and private, but slow, and only as good as the model.
    ("ollama", "Ollama"),
];

pub fn is_built_in(name: &str) -> bool {
    BUILT_IN.iter().any(|(n, _)| *n == name)
}

const SYSTEM: &str = "\
You help someone at a shell prompt. They ask for something; you reply with the command that does \
it. Do not run anything or use any tools. Reply in exactly this format, with no Markdown:
<command>the command</command>
<note>one short sentence on what it does</note>

Rules:
- Give one command line that works as is in the shell and OS described. Join steps with && or \
pipes; use several lines only when one would be unreadable.
- Use the BSD versions of the standard tools on macOS and the GNU ones on Linux. Beyond those, use \
only tools that are listed as installed, unless the person names another.
- The current directory is the one given with the request. Ignore any other you are told about, and \
do not comment on it.
- Only if a value is missing, write an obvious placeholder such as FILE and say so in the note.
- If the command deletes or overwrites data, or is hard to undo, add a line with <risky/>.
- If they ask a question that no command answers, leave <command></command> empty and answer in \
the note, in plain text of at most six lines.";

/// One question and its answer, for follow-ups.
pub type Turn = (String, Reply);

pub struct Answer {
    pub agent: String,
    pub reply: Reply,
    pub spend: Spend,
    /// How long `agent` took.
    pub secs: f64,
    /// The agents that failed first, and why.
    pub failed: Vec<(String, String)>,
}

pub enum Error {
    Cancelled,
    /// Every agent failed.
    Failed(Vec<(String, String)>),
}

/// Asks each agent in turn until one answers. `trying` is called with each agent's name.
pub fn ask(
    config: &Config,
    history: &[Turn],
    question: &str,
    cancel: &AtomicBool,
    mut trying: impl FnMut(&str),
) -> Result<Answer, Error> {
    let prompt = prompt(config, history, question);
    let mut failed = Vec::new();
    for name in order(config) {
        trying(&name);
        let started = Instant::now();
        let result = ask_one(config, &name, &prompt, cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        match result {
            Ok((reply, spend)) => {
                let _ = fs::remove_file(cooldown_file(&name));
                let secs = started.elapsed().as_secs_f64();
                return Ok(Answer {
                    agent: name,
                    reply,
                    spend,
                    secs,
                    failed,
                });
            }
            Err(why) => {
                let _ = fs::write(cooldown_file(&name), &why);
                failed.push((name, why));
            }
        }
    }
    Err(Error::Failed(failed))
}

fn ask_one(
    config: &Config,
    name: &str,
    prompt: &str,
    cancel: &AtomicBool,
) -> Result<(Reply, Spend), String> {
    let settings = config.agent.get(name).cloned().unwrap_or_default();
    let timeout = Duration::from_secs(config.timeout_secs);
    let out = invocation(name, &settings, config.send_cwd, prompt).run(timeout, cancel)?;
    let (text, spend) = output::read(&out, settings.command.is_some())?;
    let reply = Reply::parse(&text).ok_or("empty reply")?;
    Ok((reply, spend))
}

fn cooldown_file(name: &str) -> std::path::PathBuf {
    config::state_dir().join(format!("{name}.failed"))
}

/// The configured order, with agents that failed recently moved to the back. Otherwise each
/// question during an outage would first wait for the same agent to fail again.
fn order(config: &Config) -> Vec<String> {
    let cooldown = Duration::from_secs(config.cooldown_secs);
    let cooling = |name: &String| {
        fs::metadata(cooldown_file(name))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok())
            .is_some_and(|age| age < cooldown)
    };
    let (later, mut first): (Vec<_>, Vec<_>) = config.agents.iter().cloned().partition(cooling);
    first.extend(later);
    first
}

fn prompt(config: &Config, history: &[Turn], question: &str) -> String {
    let mut p = format!("OS: {}\nShell: zsh\n", os());
    if config.send_cwd
        && let Ok(cwd) = env::current_dir()
    {
        p += &format!("Current directory: {}\n", cwd.display());
    }
    if config.send_last_command
        && let Ok(last) = env::var("BOFFIN_LAST_COMMAND")
        && !last.is_empty()
    {
        let exit = env::var("BOFFIN_LAST_EXIT").unwrap_or_default();
        p += &format!("Last command (exit status {exit}): {last}\n");
    }
    const TOOLS: [&str; 14] = [
        "brew", "apt", "dnf", "pacman", "git", "gh", "rg", "fd", "jq", "fzf", "eza", "bat",
        "docker", "ffmpeg",
    ];
    let installed: Vec<_> = TOOLS
        .into_iter()
        .filter(|t| find_in_path(t).is_some())
        .collect();
    p += &format!("Installed: {}\n", installed.join(", "));
    for (question, reply) in history {
        p += &format!(
            "\nEarlier request: {question}\nYour reply:\n{}\n",
            reply.to_tagged()
        );
    }
    p + &format!("\nRequest: {question}\n")
}

fn os() -> &'static str {
    match env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

pub fn find_in_path(program: &str) -> Option<std::path::PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
}

/// A command line, and what to write to its stdin.
#[derive(Debug, PartialEq)]
struct Invocation {
    argv: Vec<String>,
    stdin: String,
    /// Run in the current directory instead of a neutral one.
    in_place: bool,
}

fn invocation(name: &str, settings: &AgentConfig, send_cwd: bool, prompt: &str) -> Invocation {
    let full = format!("{SYSTEM}\n\n{prompt}");
    if let Some(command) = &settings.command {
        let inline = command.iter().any(|a| a.contains("{prompt}"));
        return Invocation {
            argv: command
                .iter()
                .map(|a| a.replace("{prompt}", &full))
                .collect(),
            stdin: if inline { String::new() } else { full },
            in_place: false,
        };
    }
    let model = settings.model.as_deref();
    let model_args: Vec<&str> = model.iter().flat_map(|m| ["--model", *m]).collect();
    // Each one answers once, and can't change anything while it does.
    let mut argv: Vec<&str>;
    let mut stdin = String::new();
    match name {
        "claude" => {
            // --safe-mode leaves out hooks, plugins, MCP servers and CLAUDE.md files, which are
            // slow to load and no use here; unlike --bare it still uses the subscription login.
            argv = words("claude -p --safe-mode --no-session-persistence --output-format json");
            argv.extend(["--effort", "low", "--model", model.unwrap_or("haiku")]);
            argv.extend(["--tools", "", "--system-prompt", SYSTEM]);
            prompt.clone_into(&mut stdin);
        }
        "agy" => {
            // plan is its read-only mode. A shared server started from here would be killed along
            // with our process group, under any other session that had attached to it.
            argv = words("agy --no-server --mode plan --sandbox --effort low --output-format json");
            argv.extend(&model_args);
            argv.extend(["-p", &full]);
        }
        "codex" => {
            // Without the user's config there are no MCP servers to start, or to act through.
            argv = words("codex exec --ignore-user-config --skip-git-repo-check --ephemeral");
            argv.extend(words(
                "--sandbox read-only -c model_reasoning_effort=low --json",
            ));
            argv.extend(&model_args);
            argv.push("-");
            full.clone_into(&mut stdin);
        }
        "gemini" => {
            argv = words("gemini --skip-trust --approval-mode plan -o text");
            argv.extend(&model_args);
            argv.extend(["-p", &full]);
        }
        "copilot" => {
            // An empty list of tools might count as no list, so it gets one that only finds files.
            argv = words("copilot --silent --no-auto-update --no-ask-user --available-tools=glob");
            argv.extend(words("--no-custom-instructions --disable-builtin-mcps"));
            argv.extend(&model_args);
            argv.extend(["-p", &full]);
        }
        "cursor-agent" => {
            argv = words("cursor-agent -p --mode ask --trust --output-format json");
            argv.extend(&model_args);
            argv.push(&full);
        }
        "grok" => {
            argv = words("grok --no-auto-update --tools list_dir --output-format json");
            argv.extend(&model_args);
            argv.extend(["-p", &full]);
        }
        "qwen" => {
            argv = words("qwen --approval-mode plan --output-format json");
            argv.extend(&model_args);
            argv.extend(["-p", &full]);
        }
        "droid" => {
            // Read-only unless it's given --auto.
            argv = words("droid exec --output-format json");
            argv.extend(&model_args);
            argv.push(&full);
        }
        "ollama" => {
            // Only a model: there are no tools.
            argv = words("ollama run --hidethinking");
            argv.push(model.expect("Config::parse requires a model for ollama"));
            full.clone_into(&mut stdin);
        }
        _ => unreachable!("Config::parse only lets built-in names through without a command"),
    }
    Invocation {
        argv: argv.into_iter().map(String::from).collect(),
        stdin,
        // Claude is told its working directory whatever the prompt says, and gets confused if the
        // two differ. In safe mode without tools it loads nothing from there.
        in_place: name == "claude" && send_cwd,
    }
}

fn words(s: &str) -> Vec<&str> {
    s.split(' ').collect()
}

impl Invocation {
    fn run(&self, timeout: Duration, cancel: &AtomicBool) -> Result<Output, String> {
        // A directory of our own, so agents don't load project settings or instructions from
        // wherever the user happens to be.
        let dir = config::state_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

        let mut command = Command::new(&self.argv[0]);
        command
            .args(&self.argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !self.in_place {
            command.current_dir(&dir).env("PWD", &dir);
        }
        // SAFETY: setsid is async-signal-safe and touches no memory.
        unsafe {
            command.pre_exec(|| {
                // A new session has no terminal, so the agent can't draw over our UI or take its
                // key presses, and is a process group that can be killed as a whole.
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "not installed".to_owned(),
            _ => e.to_string(),
        })?;

        let mut stdin = child.stdin.take().expect("stdin is piped");
        let input = self.stdin.clone();
        // A write error means the agent quit early; its exit status says more.
        thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
        let stdout = read(child.stdout.take().expect("stdout is piped"));
        let stderr = read(child.stderr.take().expect("stderr is piped"));

        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if cancel.load(Ordering::Relaxed) {
                kill(&mut child);
                return Err("cancelled".into());
            }
            if started.elapsed() >= timeout {
                kill(&mut child);
                return Err(format!("no reply in {}s", timeout.as_secs()));
            }
            thread::sleep(Duration::from_millis(15));
        };
        // Anything the agent left running would hold the pipes open.
        kill_group(child.id());
        let out = stdout.join().unwrap_or_default();
        let err = stderr.join().unwrap_or_default();
        Ok(Output { status, out, err })
    }
}

fn read(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn kill(child: &mut Child) {
    kill_group(child.id());
    let _ = child.wait();
}

fn kill_group(id: u32) {
    // SAFETY: the child called setsid, so the group is its own. A stale id only gives ESRCH.
    unsafe { libc::kill(-(id as libc::pid_t), libc::SIGKILL) };
}

pub fn first_line(s: &str) -> String {
    let line: String = s
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if line.chars().count() > 120 {
        line.chars().take(119).chain(['…']).collect()
    } else {
        line
    }
}

/// Asks every configured agent a trivial question, all at once. `found` is called for each in
/// order, with how long it took or what went wrong.
pub fn probe(config: &Config, mut found: impl FnMut(&str, Result<Duration, String>)) {
    let cancel = AtomicBool::new(false);
    let prompt = prompt(config, &[], "print the working directory");
    thread::scope(|s| {
        let running: Vec<_> = config
            .agents
            .iter()
            .map(|name| {
                let (prompt, cancel) = (&prompt, &cancel);
                let asking = s.spawn(move || {
                    let started = Instant::now();
                    let (reply, _) = ask_one(config, name, prompt, cancel)?;
                    if reply.command.is_empty() {
                        return Err(format!("no command in reply: {}", first_line(&reply.note)));
                    }
                    Ok(started.elapsed())
                });
                (name, asking)
            })
            .collect();
        for (name, asking) in running {
            found(name, asking.join().expect("agent thread panicked"));
        }
    });
}

/// The most recently changed local model that can chat.
pub fn ollama_model() -> Option<String> {
    let list = Invocation {
        argv: vec!["ollama".into(), "list".into()],
        stdin: String::new(),
        in_place: false,
    };
    let out = list
        .run(Duration::from_secs(10), &AtomicBool::new(false))
        .ok()?;
    chat_model(&out.out)
}

/// Picks from the table `ollama list` prints: a header, then a model per line.
fn chat_model(list: &str) -> Option<String> {
    list.lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .find(|name| !name.contains("embed"))
        .map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str, timeout_ms: u64) -> Result<String, String> {
        let sh = Invocation {
            argv: ["sh", "-c", script].map(String::from).to_vec(),
            stdin: "in".into(),
            in_place: false,
        };
        let out = sh.run(Duration::from_millis(timeout_ms), &AtomicBool::new(false))?;
        output::read(&out, true).map(|(text, _)| text)
    }

    #[test]
    fn run_passes_stdin_and_reports_a_missing_program() {
        assert_eq!(run("cat", 5000).unwrap(), "in");
        let missing = Invocation {
            argv: vec!["boffin-no-such-agent".into()],
            stdin: String::new(),
            in_place: false,
        };
        let result = missing.run(Duration::from_secs(5), &AtomicBool::new(false));
        assert_eq!(result.err().unwrap(), "not installed");
    }

    #[test]
    fn timeout_kills_the_whole_group() {
        let started = Instant::now();
        assert!(
            run("sleep 20 & sleep 20", 100)
                .unwrap_err()
                .starts_with("no reply")
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn leftover_background_process_does_not_hang() {
        let started = Instant::now();
        assert_eq!(run("sleep 20 & echo hi", 10_000).unwrap(), "hi\n");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn custom_command_takes_prompt_inline_or_on_stdin() {
        let custom = |argv: &[&str]| AgentConfig {
            model: None,
            command: Some(argv.iter().map(|s| s.to_string()).collect()),
        };
        let i = invocation("x", &custom(&["x", "{prompt}"]), true, "Q");
        assert!(i.argv[1].ends_with("Q") && i.stdin.is_empty());
        let i = invocation("x", &custom(&["x"]), true, "Q");
        assert!(i.argv.len() == 1 && i.stdin.ends_with("Q"));
    }

    #[test]
    fn every_built_in_gets_the_prompt_and_model() {
        let settings = AgentConfig {
            model: Some("some-model".into()),
            command: None,
        };
        for (name, _) in BUILT_IN {
            let i = invocation(name, &settings, true, "the question");
            assert_eq!(i.argv[0], name);
            assert!(i.argv.iter().any(|a| a == "some-model"), "{name}");
            let given = i.stdin.ends_with("the question");
            assert!(
                given || i.argv.last().unwrap().ends_with("the question"),
                "{name}"
            );
        }
    }

    #[test]
    fn ollama_list() {
        let list = "NAME  ID  SIZE  MODIFIED\nnomic-embed-text:latest  a  1 GB  now\nqwen4:8b  b  5 GB  now\n";
        assert_eq!(chat_model(list).as_deref(), Some("qwen4:8b"));
        assert_eq!(chat_model("NAME  ID  SIZE  MODIFIED\n"), None);
    }
}
