mod agent;
mod config;
mod glow;
mod log;
mod output;
mod picker;
mod reply;
mod setup;
mod term;
mod ui;

use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use config::Config;
use log::{Action, Entry};
use term::Paint;

const USAGE: &str = "\
boffin: press ? at an empty prompt to ask an AI agent CLI for a command

  boffin setup [--yes]           find your agent CLIs and turn boffin on; start here
  boffin doctor                  check that they still answer

  boffin history [-n N] [WORDS]  what you asked, the latest last
  boffin history --clear         forget it all
  boffin usage [--days N]        questions, time and tokens per agent

  boffin ask QUESTION...         print a command on stdout and what it does on stderr
  boffin init zsh                print the zsh integration, for eval in .zshrc

Settings are in ~/.config/boffin/config.toml.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["setup"] => done(setup::run(false)),
        ["setup", "--yes" | "-y"] => done(setup::run(true)),
        ["init", "zsh"] => print(include_str!("boffin.zsh")),
        ["init", ..] => fail("only zsh is supported: boffin init zsh"),
        ["ask", "--hook"] => hook(),
        ["ask", first, ..] if !first.starts_with("--") => ask(&args[1..].join(" ")),
        ["doctor"] => done(doctor()),
        ["history", "--clear"] => done(log::clear()),
        ["history", ref rest @ ..] => match history_args(rest) {
            Some((limit, search)) => show(log::history(limit, &search)),
            None => usage_error(),
        },
        ["usage"] => show(log::usage(30)),
        ["usage", "--days" | "-d", days] => match days.parse() {
            Ok(days @ 1..) => show(log::usage(days)),
            _ => usage_error(),
        },
        ["--version" | "-V"] => print(concat!("boffin ", env!("CARGO_PKG_VERSION"), "\n")),
        ["--help" | "-h" | "help"] => print(&format!("{USAGE}\n")),
        _ => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(message: &str) -> ExitCode {
    eprintln!("boffin: {message}");
    ExitCode::FAILURE
}

/// Unlike `print!`, doesn't panic when the reader has gone, as with `| head`.
fn print(text: &str) -> ExitCode {
    let _ = std::io::stdout().write_all(text.as_bytes());
    ExitCode::SUCCESS
}

fn done(result: Result<(), String>) -> ExitCode {
    result.map_or_else(|e| fail(&e), |()| ExitCode::SUCCESS)
}

fn show(result: Result<String, String>) -> ExitCode {
    result.map_or_else(|e| fail(&e), |text| print(&text))
}

/// How many to show, and what to look for.
fn history_args(args: &[&str]) -> Option<(usize, String)> {
    let (limit, words) = match args {
        ["-n", n, words @ ..] => (n.parse().ok().filter(|n| *n > 0)?, words),
        words => (20, words),
    };
    if words.iter().any(|w| w.starts_with('-')) {
        return None;
    }
    Some((limit, words.join(" ")))
}

fn doctor() -> Result<(), String> {
    let config = Config::load()?;
    let paint = Paint::stdout();
    let mut working = 0;
    agent::probe(&config, |name, result| match result {
        Ok(took) => {
            working += 1;
            println!(
                "{} {name:<13} {}",
                paint.green("✓"),
                paint.dim(format!("{:.1}s", took.as_secs_f32()))
            );
        }
        Err(why) => println!("{} {name:<13} {}", paint.red("✗"), paint.dim(why)),
    });
    if working == 0 {
        Err("no agent answered".into())
    } else {
        Ok(())
    }
}

/// Tells the zsh widget what to do: an action on the first line of stdout, then a command.
fn hook() -> ExitCode {
    let outcome = Config::load().and_then(|c| ui::run(&c));
    let (action, failed) = match &outcome {
        Ok(ui::Outcome::Run(command)) => (format!("run\n{command}"), false),
        Ok(ui::Outcome::Edit(command)) => (format!("edit\n{command}"), false),
        Ok(ui::Outcome::Keep) => ("keep".into(), false),
        Ok(ui::Outcome::Cancel) => return ExitCode::SUCCESS,
        Err(e) => {
            // Below the prompt, with a new prompt after it.
            eprintln!("\r\nboffin: {e}");
            let next = if e == config::NOT_SET_UP {
                "keep\nboffin setup"
            } else {
                "keep"
            };
            (next.into(), true)
        }
    };
    println!("{action}");
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn ask(question: &str) -> ExitCode {
    let config = match Config::load() {
        Ok(config) => config,
        Err(e) => return fail(&e),
    };
    let explain = |failed: &[(String, String)]| {
        for (name, why) in failed {
            eprintln!("{name}: {why}");
        }
    };
    match agent::ask(&config, &[], question, &AtomicBool::new(false), |_| {}) {
        Ok(answer) => {
            Entry::answered(question, &answer)
                .with(Action::Printed)
                .save(&config);
            explain(&answer.failed);
            let risk = if answer.reply.risky { "risky: " } else { "" };
            if !answer.reply.note.is_empty() {
                eprintln!("{risk}{}", answer.reply.note);
            }
            if !answer.reply.command.is_empty() {
                return print(&format!("{}\n", answer.reply.command));
            }
            ExitCode::SUCCESS
        }
        Err(agent::Error::Cancelled) => ExitCode::FAILURE,
        Err(agent::Error::Failed(failed)) => {
            Entry::failed(question, &failed).save(&config);
            explain(&failed);
            fail("no agent answered")
        }
    }
}
