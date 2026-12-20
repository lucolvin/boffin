//! Settings, from `$XDG_CONFIG_HOME/boffin/config.toml` (default `~/.config/boffin/config.toml`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::{env, fs, io};

use serde::Deserialize;

/// The error before the first `boffin setup`.
pub const NOT_SET_UP: &str = "not set up yet. Run `boffin setup`";

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Agents to try, in order.
    pub agents: Vec<String>,
    /// How long one agent may take before the next is tried.
    pub timeout_secs: u64,
    /// How long an agent that failed is tried last instead of in its usual place.
    pub cooldown_secs: u64,
    pub send_cwd: bool,
    /// Off by default: a command line can contain secrets.
    pub send_last_command: bool,
    /// Keep the log behind `boffin history` and `boffin usage`.
    pub save_history: bool,
    /// Let the prompt move.
    pub animations: bool,
    /// Per-agent settings, by name.
    pub agent: HashMap<String, AgentConfig>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub model: Option<String>,
    /// A command line to run instead of the built-in one. `{prompt}` is replaced by the prompt;
    /// without it the prompt goes to stdin.
    pub command: Option<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            agents: ["claude", "agy", "codex"].map(String::from).to_vec(),
            timeout_secs: 30,
            cooldown_secs: 300,
            send_cwd: true,
            send_last_command: false,
            save_history: true,
            animations: true,
            agent: HashMap::new(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let path = path();
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(NOT_SET_UP.into()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.agents.is_empty() {
            return Err("`agents` is empty".into());
        }
        for name in &config.agents {
            // Names become file names in the state directory.
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            {
                return Err(format!(
                    "agent name {name:?} may only use letters, digits, - and _"
                ));
            }
            let custom = config.agent.get(name).and_then(|a| a.command.as_ref());
            match custom {
                Some(argv) if argv.is_empty() => {
                    return Err(format!("agent {name:?} has an empty `command`"));
                }
                None if !crate::agent::is_built_in(name) => {
                    return Err(format!(
                        "agent {name:?} isn't built in ({}); give it a `command` under [agent.{name}]",
                        crate::agent::BUILT_IN.map(|(n, _)| n).join(", ")
                    ));
                }
                None if name == "ollama"
                    && config.agent.get(name).is_none_or(|a| a.model.is_none()) =>
                {
                    return Err("ollama needs a `model` under [agent.ollama]".into());
                }
                _ => {}
            }
        }
        Ok(config)
    }
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(fallback))
        .join("boffin")
}

pub fn path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("config.toml")
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_agent_parses() {
        let c = Config::parse(
            "agents = ['claude', 'local']\n[agent.local]\ncommand = ['ollama', 'run', 'x']",
        )
        .unwrap();
        assert_eq!(c.agents, ["claude", "local"]);
        assert_eq!(c.timeout_secs, 30);
    }

    #[test]
    fn bad_configs_are_rejected() {
        for text in [
            "agents = []",
            "agents = ['nope']",
            "agents = ['../x']",
            "agents = ['x']\n[agent.x]\ncommand = []",
            "tiemout_secs = 3",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }
}
