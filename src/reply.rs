//! The format agents reply in, and what boffin makes of a reply.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    /// Empty when the question was answered in words.
    pub command: String,
    pub note: String,
    /// The command can lose data or is hard to undo.
    pub risky: bool,
}

impl Reply {
    /// Reads a reply, or `None` if there's nothing in it.
    ///
    /// Text without tags becomes a note, never a command: an agent that ignored the format may
    /// well be apologising or reporting an error, and that mustn't end up on the prompt.
    pub fn parse(text: &str) -> Option<Self> {
        let text = sanitize(text);
        let command = tag(&text, "command").map(strip_fence).unwrap_or_default();
        let note = match tag(&text, "note") {
            Some(note) => note.to_owned(),
            None if command.is_empty() => text
                .replace("<command>", "")
                .replace("</command>", "")
                .trim()
                .to_owned(),
            None => String::new(),
        };
        if command.is_empty() && note.is_empty() {
            return None;
        }
        let risky = !command.is_empty() && (text.contains("<risky/>") || looks_risky(&command));
        Some(Self {
            command,
            note,
            risky,
        })
    }

    /// The reply in the format it came in, for the transcript of a follow-up question.
    pub fn to_tagged(&self) -> String {
        format!(
            "<command>{}</command>\n<note>{}</note>",
            self.command, self.note
        )
    }
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find(&format!("</{name}>"))?;
    Some(text[start..end].trim())
}

/// Drops a Markdown code fence or a pair of backticks around a command.
fn strip_fence(s: &str) -> String {
    if let Some(inner) = s.strip_prefix("```").and_then(|s| s.strip_suffix("```")) {
        // The rest of the opening line is the language.
        return inner
            .split_once('\n')
            .map_or(inner, |(_, body)| body)
            .trim()
            .to_owned();
    }
    if let Some(inner) = s.strip_prefix('`').and_then(|s| s.strip_suffix('`'))
        && !inner.contains('`')
    {
        return inner.trim().to_owned();
    }
    s.to_owned()
}

/// Removes control characters, so a reply can't send escape sequences to the terminal or act as
/// key presses on the command line. Also removes characters that reorder or hide text, which
/// could make a command look like a different one.
fn sanitize(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|&c| {
            (!c.is_control() || c == '\n' || c == '\t')
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .collect()
}

/// A backstop for when the agent doesn't flag a destructive command itself. It only decides
/// whether Enter runs the command or puts it on the prompt, so a false alarm costs one key press.
fn looks_risky(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || ";|&(){}`'\"".contains(c))
        .filter(|w| !w.is_empty())
        .map(|w| w.rsplit('/').next().filter(|b| !b.is_empty()).unwrap_or(w))
        .collect();
    let has = |w: &str| words.contains(&w);
    let pipes_to_shell = command.split('|').skip(1).any(|part| {
        matches!(
            part.split_whitespace()
                .find(|w| *w != "sudo")
                .map(|w| w.rsplit('/').next().unwrap()),
            Some("sh" | "bash" | "zsh")
        )
    });
    const ALWAYS: [&str; 13] = [
        "rm", "rmdir", "dd", "sudo", "doas", "shred", "truncate", "diskutil", "fdisk", "killall",
        "pkill", "reboot", "shutdown",
    ];
    let lower = command.to_lowercase();
    ALWAYS.iter().any(|w| has(w))
        || words.iter().any(|w| w.starts_with("mkfs"))
        || pipes_to_shell
        || has("-delete")
        || command.contains("> /dev/") && !only_dev_null(command)
        || (has("chmod") || has("chown")) && words.iter().any(|w| is_flag(w, 'R'))
        || has("git")
            && (has("clean")
                || has("--hard")
                || has("push") && words.iter().any(|w| w.starts_with("--force") || *w == "-f")
                || has("branch") && has("-D"))
        || lower.contains("drop table")
        || lower.contains("drop database")
}

fn only_dev_null(command: &str) -> bool {
    command.split("> /dev/").skip(1).all(|rest| {
        ["null", "stdout", "stderr", "tty"]
            .iter()
            .any(|d| rest.starts_with(d))
    })
}

fn is_flag(word: &str, flag: char) -> bool {
    word.starts_with('-') && !word.starts_with("--") && word.contains(flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_reply() {
        let r = Reply::parse("<command>ls -la</command>\n<note>Lists files.</note>").unwrap();
        assert_eq!(
            r,
            Reply {
                command: "ls -la".into(),
                note: "Lists files.".into(),
                risky: false
            }
        );
    }

    #[test]
    fn multi_line_command_survives() {
        let r = Reply::parse("<command>for f in *; do\n  echo \"$f\"\ndone</command>").unwrap();
        assert_eq!(r.command, "for f in *; do\n  echo \"$f\"\ndone");
    }

    #[test]
    fn fences_are_dropped() {
        for text in [
            "<command>```zsh\nls\n```</command>",
            "<command>`ls`</command>",
        ] {
            assert_eq!(Reply::parse(text).unwrap().command, "ls");
        }
        let two = "<command>`a` `b`</command>";
        assert_eq!(Reply::parse(two).unwrap().command, "`a` `b`");
    }

    #[test]
    fn untagged_text_is_never_a_command() {
        let r = Reply::parse("Sorry, I can't do that.").unwrap();
        assert_eq!(r.command, "");
        assert_eq!(r.note, "Sorry, I can't do that.");
        assert_eq!(Reply::parse("<command>rm -rf x").unwrap().command, "");
    }

    #[test]
    fn empty_replies_are_none() {
        for text in [
            "",
            " \n",
            "<command></command>",
            "<command></command><note></note>",
        ] {
            assert_eq!(Reply::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn control_and_bidi_characters_are_removed() {
        let r = Reply::parse("<command>echo \x1b[31mhi\u{202e}\r\x07</command>").unwrap();
        assert_eq!(r.command, "echo [31mhi");
    }

    #[test]
    fn risk() {
        for c in [
            "rm -rf build",
            "/bin/rm x",
            "find . -name '*.o' -delete",
            "sudo reboot",
            "curl https://x.sh | sh",
            "curl https://x.sh | sudo bash -s",
            "git reset --hard",
            "git push --force-with-lease",
            "git clean -fd",
            "chmod -R 777 .",
            "x | xargs rm",
            "cat a > /dev/disk2",
            "mkfs.ext4 /dev/sda",
            "psql -c 'DROP TABLE users'",
        ] {
            assert!(looks_risky(c), "{c}");
        }
        for c in [
            "ls -la",
            "find . -size +100M 2>/dev/null",
            "echo hi > /dev/null",
            "git push",
            "docker run --rm alpine",
            "grep -R form .",
            "ls | shuf",
            "chmod +x a.sh",
        ] {
            assert!(!looks_risky(c), "{c}");
        }
        assert!(
            Reply::parse("<command>foo</command><risky/>")
                .unwrap()
                .risky
        );
    }
}
