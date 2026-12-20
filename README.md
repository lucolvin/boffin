# Boffin

Press `?` at an empty prompt, say what you want, and get a command.

Boffin is a spiritual successor to [Atuin AI](https://github.com/atuinsh/atuin-ai). There's no server
to host and no API key to set: it asks the agent CLIs you're already signed in to. If the first one
can't answer, the next one does.

## Install

Needs zsh, on macOS or Linux, and at least one of the [agent CLIs](#agents) below.

```sh
curl -fsSL https://raw.githubusercontent.com/lucolvin/boffin/main/install.sh | sh
boffin setup
```

This puts the latest release in `~/.local/bin`; run it again to update. You can [read the
script](install.sh) first. With Rust, you can build
boffin yourself instead: `cargo install --locked --git https://github.com/lucolvin/boffin`.

`boffin setup` looks for agent CLIs, asks each one a test question, and lists the ones that answer. Pick
the ones you want with space, and reorder them with shift and the arrow keys: the first is asked first.
Then it offers to add boffin to your `.zshrc`. It belongs after `atuin init zsh`, which may bind `?`
too. Run setup again when you install another agent: it keeps your settings.

## Use

| Key | |
| --- | --- |
| `?` | ask, at an empty prompt; anywhere else it types a `?` |
| Enter | run the suggested command |
| Tab | put it on the prompt to edit |
| type, then Enter | refine it, or ask something else |
| Esc, Ctrl-C | cancel |

Enter doesn't run a command that looks destructive. It goes on the prompt, for you to check and run.
That check is a safety net and can miss things, so read commands before you run them.

| Command | |
| --- | --- |
| `boffin history` | what you asked, what you got, and what you did with it |
| `boffin history docker` | only what mentions docker; `-n 50` shows more, `--clear` forgets it all |
| `boffin usage` | questions, failures, time, tokens and cost per agent; `--days 7` for another period |
| `boffin doctor` | check that your agents still answer |
| `boffin ask how do I ...` | ask without the widget: the command goes to stdout, the rest to stderr |

Token counts and cost are what each CLI reports, and some report neither. Cost is at API prices, so
on a subscription it isn't what you pay.

## Agents

| Name | | Can't change files because |
| --- | --- | --- |
| `claude` | Claude Code, with Haiku | it gets no tools |
| `agy` | Antigravity CLI | plan mode, sandboxed |
| `codex` | Codex CLI | read-only sandbox |
| `gemini` | Gemini CLI | plan mode |
| `copilot` | GitHub Copilot CLI | it only gets a tool to find files |
| `cursor-agent` | Cursor CLI | ask mode |
| `grok` | Grok Build | it only gets a tool to list directories |
| `qwen` | Qwen Code | plan mode |
| `droid` | Factory Droid | `droid exec` is read-only by default |
| `ollama` | Ollama, with a local model | it's only a model |

The first three are tested against the real CLIs. The others follow their documentation.

If an agent is missing, fails, hits its limit or takes too long, the next one is asked, and boffin
shows why. An agent that failed is tried last for the next five minutes.

OpenCode, Amp and others aren't built in, for lack of a dependable read-only mode when run from a
script. You can still add them yourself, as below.

## Settings

`~/.config/boffin/config.toml`, which `boffin setup` writes:

```toml
agents = ["claude", "agy", "codex"]
timeout_secs = 30           # per agent
cooldown_secs = 300         # how long an agent that failed is tried last
send_cwd = true
send_last_command = false   # lets you ask "why did that fail?"; command lines can hold secrets
save_history = true         # in ~/.local/state/boffin, readable only by you
animations = true           # colours that flow round the border; NO_COLOR turns colours off
```

Agents also get your OS, and which of a few common tools are installed.

Choose a model, or add any other CLI. `{prompt}` is replaced by the prompt; without it, the prompt
goes to stdin:

```toml
agents = ["claude", "agy", "codex", "mine"]

[agent.claude]
model = "sonnet"

[agent.mine]
command = ["my-agent", "--read-only", "{prompt}"]
```

A custom agent runs with whatever permissions its command gives it, so use its read-only mode.

## Development

```sh
cargo test
cargo build --release
tests/cli.sh      # setup, history and usage, with fake agents
tests/install.sh  # the installer, with a release made up on the spot
tests/widget.sh   # a real zsh in tmux, with fake agents
```

To release, set `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and merge that. Then
push a tag with the same version, such as `v0.1.0`: GitHub Actions builds, tests and publishes it.

## Licence

[MIT](LICENSE)
