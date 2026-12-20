//! `boffin setup`: finds agent CLIs, checks that they answer, and writes the config.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use toml_edit::{Array, DocumentMut, Item, Table, value};

use crate::agent::{self, find_in_path};
use crate::config::{self, Config};
use crate::picker;
use crate::term::Paint;

/// CLIs people may wonder about, which have no mode boffin could trust not to change files.
const UNSUPPORTED: [&str; 4] = ["opencode", "amp", "aider", "goose"];

const INIT_LINE: &str = "eval \"$(boffin init zsh)\"";

const TEMPLATE: &str = "\
# Agents to ask, in order. If one can't answer, the next is tried.
agents = []

# How long one agent may take.
timeout_secs = 30
# An agent that failed is tried last for this long.
cooldown_secs = 300

# Tell agents which directory you're in.
send_cwd = true
# Tell agents your last command and its exit status, so you can ask \"why did that fail?\". Command
# lines can hold secrets.
send_last_command = false

# Keep the log behind `boffin history` and `boffin usage`. It stays on this computer.
save_history = true

# Colours that move: round the border, and over the timer while an agent thinks.
animations = true
";

/// `yes` takes every default without asking.
pub fn run(yes: bool) -> Result<(), String> {
    let paint = Paint::stdout();
    let asking = !yes && io::stdin().is_terminal();
    let path = config::path();
    let existing = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    // What's configured comes first, in its order, and new finds after.
    let mut config = match &existing {
        Some(text) => Config::parse(text).map_err(|e| format!("{}: {e}", path.display()))?,
        None => Config {
            agents: Vec::new(),
            ..Config::default()
        },
    };
    let before = config.agents.clone();
    let mut missing = Vec::new();
    for (name, label) in agent::BUILT_IN {
        if config.agents.iter().any(|a| a == name) {
            continue;
        }
        if find_in_path(name).is_some() {
            config.agents.push(name.to_owned());
        } else {
            missing.push(label);
        }
    }

    println!("\n{}\n", paint.bold("Setting up boffin"));
    if config.agents.is_empty() {
        return Err(none_found());
    }
    println!("  Asking each agent CLI on this computer a test question…\n");

    // Ollama is only as good as the models it has.
    let mut ollama_model = None;
    let uses_ollama = config.agents.iter().any(|a| a == "ollama");
    let ollama = config.agent.entry("ollama".into()).or_default();
    if uses_ollama && ollama.model.is_none() && ollama.command.is_none() {
        ollama_model = agent::ollama_model();
        ollama.model.clone_from(&ollama_model);
    }

    let mut working = Vec::new();
    agent::probe(&config, |name, result| match result {
        Ok(took) => {
            working.push(name.to_owned());
            println!(
                "  {} {} {}",
                paint.green("✓"),
                title(name),
                paint.dim(seconds(took))
            );
        }
        Err(why) => println!("  {} {} {}", paint.red("✗"), title(name), paint.dim(why)),
    });
    if !missing.is_empty() {
        println!(
            "  {}",
            paint.dim(format!("– not installed: {}", missing.join(", ")))
        );
    }
    let unsupported: Vec<_> = UNSUPPORTED
        .into_iter()
        .filter(|n| find_in_path(n).is_some())
        .collect();
    if !unsupported.is_empty() {
        let note = format!(
            "– not used, for lack of a dependable read-only mode: {}",
            unsupported.join(", ")
        );
        println!("  {}", paint.dim(note));
    }
    println!();
    if working.is_empty() {
        return Err("no agent answered. Sign in to one, then run `boffin setup` again".into());
    }

    // An agent that was configured and is only down for now keeps its place.
    let mut agents: Vec<String> = config
        .agents
        .iter()
        .filter(|a| working.contains(a) || before.contains(a))
        .cloned()
        .collect();
    if asking && agents.len() > 1 {
        // Setup may have been run to add something, or skipped it on purpose last time: leave new
        // finds for the person to select.
        let checked = |a: &String| existing.is_none() || before.contains(a);
        agents = choose(&agents, checked, &working)?;
    }

    let text = updated(
        existing.as_deref().unwrap_or(TEMPLATE),
        &agents,
        ollama_model.as_deref(),
    )?;
    // Never leave a config behind that boffin can't read.
    Config::parse(&text)?;
    let dir = path.parent().expect("the config is in a directory");
    fs::create_dir_all(dir)
        .and_then(|()| fs::write(&path, text))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    println!(
        "  {} {} → {}",
        paint.green("✓"),
        agents.join(" → "),
        paint.dim(tilde(&path))
    );

    hook(yes, asking, paint)?;
    let again = "Run `boffin setup` again any time to change your choices or add new agents.";
    println!("  {}\n", paint.dim(again));
    Ok(())
}

fn title(name: &str) -> String {
    format!("{name:<13} {:<20}", label(name))
}

fn label(name: &str) -> &str {
    agent::BUILT_IN
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("custom", |(_, label)| *label)
}

fn seconds(took: Duration) -> String {
    format!("{:.1}s", took.as_secs_f32())
}

fn none_found() -> String {
    let names: Vec<_> = agent::BUILT_IN.iter().map(|(_, label)| *label).collect();
    format!(
        "no agent CLI found. Install and sign in to one of these, then run `boffin setup` again:\n  {}",
        names.join(", ")
    )
}

/// `checked` says which start out selected, and `working` which ones answered.
fn choose(
    found: &[String],
    checked: impl Fn(&String) -> bool,
    working: &[String],
) -> Result<Vec<String>, String> {
    let items = found
        .iter()
        .map(|name| {
            let label = label(name);
            let down = if working.contains(name) {
                ""
            } else {
                " (not answering)"
            };
            picker::Item {
                name: name.clone(),
                label: format!("{label}{down}"),
                on: checked(name),
            }
        })
        .collect();
    picker::pick(
        "Which should boffin ask? If the first can't answer, the next one is tried.",
        items,
    )
    .map_err(|e| format!("no terminal: {e}"))?
    .ok_or_else(|| "cancelled. Nothing was changed".into())
}

fn prompt(text: &str) -> Result<String, String> {
    print!("{text}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    // Ctrl-D isn't a yes to anything.
    if io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?
        == 0
    {
        println!();
        return Err("stopped".into());
    }
    Ok(line.trim().to_owned())
}

/// The config with these agents, and everything else as it was.
fn updated(text: &str, agents: &[String], ollama: Option<&str>) -> Result<String, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let list: Array = agents.iter().map(String::as_str).collect();
    match doc.get_mut("agents").and_then(Item::as_value_mut) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = list.into();
            *old.decor_mut() = decor;
        }
        None => doc["agents"] = value(list),
    }
    if let Some(model) = ollama.filter(|_| agents.iter().any(|a| a == "ollama")) {
        let implicit = || {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        };
        doc.entry("agent").or_insert_with(implicit)["ollama"]["model"] = value(model);
        if let Some(table) = doc["agent"]["ollama"].as_inline_table().cloned() {
            doc["agent"]["ollama"] = Item::Table(table.into_table());
        }
    }
    Ok(doc.to_string())
}

/// Loads the widget from .zshrc, if it isn't yet.
fn hook(yes: bool, asking: bool, paint: Paint) -> Result<(), String> {
    let zshrc = std::env::var_os("ZDOTDIR")
        .filter(|d| !d.is_empty())
        .or_else(|| std::env::var_os("HOME"))
        .map(|dir| PathBuf::from(dir).join(".zshrc"))
        .ok_or("HOME isn't set")?;
    let text = fs::read_to_string(&zshrc).unwrap_or_default();
    let shown = tilde(&zshrc);
    if has_hook(&text) {
        println!(
            "  {} {}",
            paint.green("✓"),
            paint.dim(format!("{shown} loads boffin"))
        );
        println!("\n  Press {} at an empty prompt to ask.\n", paint.bold("?"));
        return Ok(());
    }
    let add = yes
        || asking && {
            let answer = prompt(&format!("\n  Add boffin to {shown}? [Y/n] "))?.to_lowercase();
            matches!(answer.as_str(), "" | "y" | "yes")
        };
    if add {
        append(&zshrc, &text).map_err(|e| format!("{shown}: {e}"))?;
        println!("  {} added to {shown}", paint.green("✓"));
        println!(
            "\n  Open a new terminal, then press {} at an empty prompt to ask.\n",
            paint.bold("?")
        );
    } else {
        println!("\n  To use boffin, add this at the end of {shown}:\n\n    {INIT_LINE}\n");
    }
    Ok(())
}

/// A path as people write it, with ~ for the home directory.
fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn has_hook(zshrc: &str) -> bool {
    zshrc
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.contains("boffin init zsh"))
}

fn append(zshrc: &Path, text: &str) -> io::Result<()> {
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let lines =
        format!("{gap}\n# boffin: press ? at an empty prompt to ask for a command\n{INIT_LINE}\n");
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(zshrc)?
        .write_all(lines.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn template_is_the_defaults() {
        let text = updated(TEMPLATE, &names(&["claude", "ollama"]), Some("qwen4:8b")).unwrap();
        let config = Config::parse(&text).unwrap();
        assert_eq!(config.agents, ["claude", "ollama"]);
        assert_eq!(config.agent["ollama"].model.as_deref(), Some("qwen4:8b"));
        assert!(
            text.contains("[agent.ollama]") && !text.contains("[agent]"),
            "{text}"
        );
        let d = Config::default();
        assert_eq!(
            (config.timeout_secs, config.cooldown_secs, config.send_cwd),
            (d.timeout_secs, d.cooldown_secs, d.send_cwd)
        );
        assert_eq!(
            (
                config.send_last_command,
                config.save_history,
                config.animations
            ),
            (d.send_last_command, d.save_history, d.animations)
        );
    }

    #[test]
    fn updating_keeps_settings_and_comments() {
        let old = "# mine\nagents = ['codex'] # order\ntimeout_secs = 9\n[agent.claude]\nmodel = 'sonnet'\n";
        let new = updated(old, &names(&["claude", "codex"]), None).unwrap();
        assert_eq!(new, old.replace("['codex']", "[\"claude\", \"codex\"]"));
    }

    #[test]
    fn hook_detection() {
        assert!(has_hook("x\n  eval \"$(boffin init zsh)\"\n"));
        assert!(!has_hook("# eval \"$(boffin init zsh)\"\n"));
    }
}
