mod agent;
mod config;
mod output;
mod reply;
mod ui;

use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use config::Config;

const USAGE: &str = "\
shai: ask an AI agent CLI for a shell command

  shai init zsh          print the zsh integration: eval \"$(shai init zsh)\"
  shai ask QUESTION...   print a command on stdout and what it does on stderr
  shai doctor            check which agents answer

Settings are in ~/.config/shai/config.toml.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["init", "zsh"] => {
            print!("{}", include_str!("shai.zsh"));
            ExitCode::SUCCESS
        }
        ["init", ..] => fail("only zsh is supported: shai init zsh"),
        ["ask", "--hook"] => match Config::load().and_then(|c| ui::run(&c)) {
            Ok(outcome) => {
                match outcome {
                    ui::Outcome::Run(command) => println!("run\n{command}"),
                    ui::Outcome::Edit(command) => println!("edit\n{command}"),
                    ui::Outcome::Keep => println!("keep"),
                    ui::Outcome::Cancel => {}
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                // Below the prompt, with a new prompt after it.
                eprintln!("\r\nshai: {e}");
                println!("keep");
                ExitCode::FAILURE
            }
        },
        ["ask", first, ..] if !first.starts_with("--") => ask(&args[1..].join(" ")),
        ["doctor"] => match Config::load() {
            Ok(config) if doctor(&config) => ExitCode::SUCCESS,
            Ok(_) => fail("no agent answered"),
            Err(e) => fail(&e),
        },
        ["--version" | "-V"] => {
            println!("shai {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn doctor(config: &Config) -> bool {
    let mut any = false;
    agent::probe(config, |name, result| match result {
        Ok(took) => {
            any = true;
            println!("ok    {name:<13} {:.1}s", took.as_secs_f32());
        }
        Err(why) => println!("fail  {name:<13} {why}"),
    });
    any
}

fn fail(message: &str) -> ExitCode {
    eprintln!("shai: {message}");
    ExitCode::FAILURE
}

fn ask(question: &str) -> ExitCode {
    let config = match Config::load() {
        Ok(config) => config,
        Err(e) => return fail(&e),
    };
    match agent::ask(&config, &[], question, &AtomicBool::new(false), |_| {}) {
        Ok(answer) => {
            for (name, why) in &answer.failed {
                eprintln!("{name}: {why}");
            }
            let risk = if answer.reply.risky { "risky: " } else { "" };
            if !answer.reply.note.is_empty() {
                eprintln!("{risk}{}", answer.reply.note);
            }
            if !answer.reply.command.is_empty() {
                println!("{}", answer.reply.command);
            }
            ExitCode::SUCCESS
        }
        Err(agent::Error::Cancelled) => ExitCode::FAILURE,
        Err(agent::Error::Failed(failed)) => {
            for (name, why) in &failed {
                eprintln!("{name}: {why}");
            }
            fail("no agent answered")
        }
    }
}
