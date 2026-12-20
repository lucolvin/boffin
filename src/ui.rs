//! The inline UI under the prompt. It draws on /dev/tty, since stdout goes to the shell widget.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use crossterm::{cursor, queue, terminal};
use unicode_width::UnicodeWidthChar;

use crate::agent::{self, Answer, Turn};
use crate::config::Config;
use crate::glow::{self, Colors};
use crate::log::{Action, Entry};

/// How long an animation waits between frames.
const FRAME: Duration = Duration::from_millis(50);

pub enum Outcome {
    Run(String),
    Edit(String),
    /// Nothing for the prompt, but an answer was left on screen.
    Keep,
    Cancel,
}

pub fn run(config: &Config) -> Result<Outcome, String> {
    let mut screen = Screen::open().map_err(|e| format!("no terminal: {e}"))?;
    let outcome = converse(config, &mut screen).map_err(|e| e.to_string());
    let closed = screen.close().map_err(|e| e.to_string());
    outcome.and_then(|o| closed.map(|()| o))
}

fn converse(config: &Config, screen: &mut Screen) -> io::Result<Outcome> {
    let mut history: Vec<Turn> = Vec::new();
    let mut input = Input::default();
    // The latest answer, to log once it's known what became of it.
    let mut pending: Option<Entry> = None;
    let mut touched = Instant::now();
    loop {
        // Ask for a question; with an answer on screen, also offer to use it.
        let last = history.last().map(|(_, reply)| reply.clone());
        let question = loop {
            let mut lines = transcript(&history);
            // The border moves while there's something to type, and not for ever.
            let moving = config.animations
                && last.is_none()
                && touched.elapsed().as_secs_f32() < glow::IDLE_SECS;
            let caret = (lines.len(), 2 + input.before_cursor());
            let lead = if last.is_some() { "↳ " } else { glow::STAR };
            lines.push(Line::new(Style::Plain, lead, &input.text()).glow());
            let hint = match &last {
                _ if !input.chars.is_empty() => "enter ask · esc cancel",
                None => "ask for a command · esc cancel",
                Some(r) if r.command.is_empty() => "enter done · type to ask more",
                Some(r) if r.risky => "enter/tab put on prompt · esc cancel · type to refine",
                Some(_) => "enter run · tab edit · esc cancel · type to refine",
            };
            let border = Border {
                hint,
                speed: if moving { 0.25 } else { 0.0 },
                risky: last.as_ref().is_some_and(|r| r.risky),
            };
            screen.draw(&lines, Some(caret), Some(&border))?;

            if moving && !event::poll(FRAME)? {
                continue;
            }
            touched = Instant::now();
            let key = match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => key,
                Event::Paste(text) => {
                    input.insert(&text);
                    continue;
                }
                _ => continue,
            };
            let use_reply = |run: bool| {
                let reply = last.as_ref()?;
                Some(match &reply.command {
                    c if c.is_empty() => Outcome::Keep,
                    c if run && !reply.risky => Outcome::Run(c.clone()),
                    c => Outcome::Edit(c.clone()),
                })
            };
            let outcome = match key.code {
                _ if is_cancel(&key) => Some(match &last {
                    Some(r) if r.command.is_empty() => Outcome::Keep,
                    _ => Outcome::Cancel,
                }),
                KeyCode::Backspace if input.chars.is_empty() && last.is_none() => {
                    Some(Outcome::Cancel)
                }
                KeyCode::Enter if input.text().trim().is_empty() => {
                    input.clear();
                    use_reply(true)
                }
                KeyCode::Enter => break input.take(),
                KeyCode::Tab if input.chars.is_empty() => use_reply(false),
                _ => {
                    input.key(&key);
                    None
                }
            };
            if let Some(outcome) = outcome {
                if let Some(entry) = pending.take() {
                    let action = match outcome {
                        Outcome::Run(_) => Action::Ran,
                        Outcome::Edit(_) => Action::Edited,
                        Outcome::Keep => Action::Read,
                        Outcome::Cancel => Action::Cancelled,
                    };
                    entry.with(action).save(config);
                }
                if let Outcome::Keep = outcome {
                    // In full, and without the input line.
                    screen.leave(&transcript(&history))?;
                }
                return Ok(outcome);
            }
        };

        if let Some(entry) = pending.take() {
            let read = entry.command.is_empty();
            let action = if read { Action::Read } else { Action::Refined };
            entry.with(action).save(config);
        }
        match wait(config, screen, &history, &question)? {
            Ok(answer) => {
                pending = Some(Entry::answered(&question, &answer));
                // Follow-ups show the latest answer only, with who gave it and who couldn't.
                let mut reply = answer.reply;
                if !answer.failed.is_empty() {
                    let failed: Vec<_> = answer
                        .failed
                        .iter()
                        .map(|(n, why)| format!("{n}: {why}"))
                        .collect();
                    screen.notice = Some(format!("{} → {}", failed.join("; "), answer.agent));
                }
                reply.note = reply.note.trim().to_owned();
                history.push((question, reply));
            }
            Err(agent::Error::Cancelled) => return Ok(Outcome::Cancel),
            Err(agent::Error::Failed(failed)) => {
                Entry::failed(&question, &failed).save(config);
                let mut lines = transcript(&history);
                lines.push(Line::new(Style::Plain, glow::STAR, &question).glow());
                lines.push(Line::new(Style::Warn, "  ", "no agent answered"));
                for (name, why) in failed {
                    lines.push(Line::new(Style::Dim, "  ", &format!("{name}: {why}")));
                }
                screen.leave(&lines)?;
                return Ok(Outcome::Keep);
            }
        }
    }
}

fn transcript(history: &[Turn]) -> Vec<Line> {
    let mut lines = Vec::new();
    for (i, (question, reply)) in history.iter().enumerate() {
        let lead = if i == 0 { glow::STAR } else { "↳ " };
        lines.push(Line::new(Style::Plain, lead, question).glow());
        // Superseded answers are gone; only the latest can be used.
        if i + 1 < history.len() {
            continue;
        }
        for (n, line) in reply.command.lines().enumerate() {
            lines.push(Line::new(
                Style::Command,
                if n == 0 { "❯ " } else { "  " },
                line,
            ));
        }
        let (style, lead) = if reply.risky {
            (Style::Warn, "⚠ ")
        } else {
            (Style::Dim, "  ")
        };
        let style = if reply.command.is_empty() {
            Style::Plain
        } else {
            style
        };
        if reply.note.is_empty() && reply.risky {
            lines.push(Line::new(style, lead, "check this before running it"));
        }
        for (n, line) in reply.note.lines().enumerate() {
            lines.push(Line::new(style, if n == 0 { lead } else { "  " }, line));
        }
    }
    lines
}

/// Asks in the background, with a spinner.
fn wait(
    config: &Config,
    screen: &mut Screen,
    history: &[Turn],
    question: &str,
) -> io::Result<Result<Answer, agent::Error>> {
    const FRAMES: [&str; 10] = ["⠋ ", "⠙ ", "⠹ ", "⠸ ", "⠼ ", "⠴ ", "⠦ ", "⠧ ", "⠇ ", "⠏ "];
    screen.notice = None;
    let cancel = AtomicBool::new(false);
    let (names, name) = mpsc::channel();
    thread::scope(|s| {
        let asking = s.spawn(|| {
            agent::ask(config, history, question, &cancel, |n| {
                drop(names.send(n.to_owned()))
            })
        });
        let mut poll = || -> io::Result<()> {
            let (mut current, mut started) = (String::new(), Instant::now());
            let began = started;
            while !asking.is_finished() {
                if let Some(next) = name.try_iter().last() {
                    (current, started) = (next, Instant::now());
                }
                let mut lines = transcript(history);
                let lead = if history.is_empty() {
                    glow::STAR
                } else {
                    "↳ "
                };
                lines.push(Line::new(Style::Plain, lead, question).glow());
                let status = format!("{current} {:.1}s", started.elapsed().as_secs_f32());
                let t = began.elapsed().as_secs_f32();
                // The spinner stays without animations: it says that something is happening.
                let spinner = FRAMES[(t / 0.08) as usize % FRAMES.len()];
                lines.push(if config.animations {
                    Line::new(Style::Shimmer(t), spinner, &status).glow()
                } else {
                    Line::new(Style::Dim, spinner, &status)
                });
                let border = Border {
                    hint: "esc cancel",
                    speed: if config.animations { 0.7 } else { 0.0 },
                    risky: false,
                };
                screen.draw(&lines, None, Some(&border))?;
                if event::poll(FRAME)?
                    && let Event::Key(key) = event::read()?
                    && is_cancel(&key)
                {
                    return Ok(());
                }
            }
            Ok(())
        };
        let polled = poll();
        // Stops the agent if it was cancelled or the terminal failed; otherwise it's done already.
        if !asking.is_finished() {
            cancel.store(true, Ordering::Relaxed);
        }
        let answer = asking.join().expect("agent thread panicked");
        polled.map(|()| answer)
    })
}

pub fn is_cancel(key: &KeyEvent) -> bool {
    key.code == KeyCode::Esc
        || key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c' | 'd' | 'g'))
}

/// A one-line editor.
#[derive(Default)]
struct Input {
    chars: Vec<char>,
    cursor: usize,
}

impl Input {
    fn text(&self) -> String {
        self.chars.iter().collect()
    }

    fn take(&mut self) -> String {
        let text = self.text().trim().to_owned();
        self.clear();
        text
    }

    fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    /// Characters before the cursor.
    fn before_cursor(&self) -> usize {
        self.cursor
    }

    fn insert(&mut self, text: &str) {
        for c in text.trim_end_matches(['\r', '\n']).chars() {
            let c = if matches!(c, '\r' | '\n' | '\t') {
                ' '
            } else {
                c
            };
            if !c.is_control() {
                self.chars.insert(self.cursor, c);
                self.cursor += 1;
            }
        }
    }

    fn word_start(&self) -> usize {
        let before = &self.chars[..self.cursor];
        let end = before
            .iter()
            .rposition(|c| !c.is_whitespace())
            .map_or(0, |i| i + 1);
        before[..end]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |i| i + 1)
    }

    fn word_end(&self) -> usize {
        let after = &self.chars[self.cursor..];
        let start = after
            .iter()
            .position(|c| !c.is_whitespace())
            .unwrap_or(after.len());
        let len = after[start..].iter().position(|c| c.is_whitespace());
        self.cursor + start + len.unwrap_or(after.len() - start)
    }

    fn delete_to(&mut self, start: usize) {
        self.chars.drain(start..self.cursor);
        self.cursor = start;
    }

    fn key(&mut self, key: &KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Left if ctrl || alt => self.cursor = self.word_start(),
            KeyCode::Right if ctrl || alt => self.cursor = self.word_end(),
            KeyCode::Char('b') if alt => self.cursor = self.word_start(),
            KeyCode::Char('f') if alt => self.cursor = self.word_end(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.chars.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.chars.len(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.chars.len(),
            KeyCode::Char('u') if ctrl => self.delete_to(0),
            KeyCode::Char('w') if ctrl => self.delete_to(self.word_start()),
            KeyCode::Char('k') if ctrl => self.chars.truncate(self.cursor),
            KeyCode::Backspace if alt => self.delete_to(self.word_start()),
            KeyCode::Backspace => self.delete_to(self.cursor.saturating_sub(1)),
            KeyCode::Delete if self.cursor < self.chars.len() => {
                self.chars.remove(self.cursor);
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert(&c.to_string()),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Plain,
    Command,
    Dim,
    Warn,
    /// Dim, with light passing over it. Has the time since it started.
    Shimmer(f32),
}

/// A line before wrapping: a two-column lead, then text.
#[derive(Debug)]
pub struct Line {
    style: Style,
    lead: &'static str,
    text: String,
    /// Gives the lead the colour the border starts with.
    glow: bool,
}

impl Line {
    pub fn new(style: Style, lead: &'static str, text: &str) -> Self {
        Self {
            style,
            lead,
            text: text.replace('\t', "    "),
            glow: false,
        }
    }

    fn glow(mut self) -> Self {
        self.glow = true;
        self
    }

    /// The rows of text at `width` columns, lead excluded, and the row and column of each
    /// character, plus where the next one would go.
    fn wrap(&self, width: usize) -> (Vec<String>, Vec<(usize, usize)>) {
        // One column stays free: a full row would leave the cursor in an undefined place.
        let room = width.saturating_sub(3).max(2);
        let (mut rows, mut places) = (vec![String::new()], Vec::new());
        let (mut col, mut row_start) = (0, 0);
        let chars: Vec<char> = self.text.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let w = c.width().unwrap_or(0);
            if col + w > room {
                // Take the word this is in along to the next row, unless it fills the whole row.
                let space = chars[row_start..i].iter().rposition(|c| *c == ' ');
                row_start = match space {
                    Some(at) if c != ' ' => row_start + at + 1,
                    _ => i,
                };
                let word = &chars[row_start..i];
                let row = rows.last_mut().expect("never empty");
                row.truncate(row.len() - word.iter().map(|c| c.len_utf8()).sum::<usize>());
                rows.push(word.iter().collect());
                col = 0;
                for (place, c) in places[row_start..].iter_mut().zip(word) {
                    *place = (rows.len() - 1, col);
                    col += c.width().unwrap_or(0);
                }
            }
            places.push((rows.len() - 1, col));
            rows.last_mut().expect("never empty").push(c);
            col += w;
        }
        places.push((rows.len() - 1, col));
        (rows, places)
    }
}

/// A box around the UI, with a hint under it.
pub struct Border<'a> {
    hint: &'a str,
    /// How fast the colours go round, in turns per second.
    speed: f32,
    /// A warning colour, which doesn't move.
    risky: bool,
}

/// What a frame is laid out for.
struct View {
    width: usize,
    height: usize,
    colors: Colors,
    /// How far round the colours have gone, in turns.
    phase: f32,
}

impl View {
    /// The rows to print, and the row and column of the caret.
    fn compose(
        &self,
        lines: &[&Line],
        caret: Option<(usize, usize)>,
        border: Option<&Border>,
    ) -> (Vec<String>, Option<(usize, usize)>) {
        // Too narrow a box would leave no room for text. One column stays free, as in `wrap`.
        let boxed = border.filter(|_| self.width >= 24);
        let outer = (self.width - 1).min(80);
        let width = if boxed.is_some() {
            outer - 3
        } else {
            self.width
        };

        let mut rows: Vec<(String, usize)> = Vec::new();
        let mut at = None;
        for (i, line) in lines.iter().enumerate() {
            let (wrapped, places) = line.wrap(width);
            let caret = caret.filter(|c| c.0 == i);
            if let Some((_, index)) = caret {
                let (row, col) = places[(index - 2).min(places.len() - 1)];
                at = Some((rows.len() + row, col + 2));
            }
            for (n, row) in wrapped.iter().enumerate() {
                // A space that just missed the previous row; in a command or the input it counts.
                let prose = n > 0 && caret.is_none() && line.style != Style::Command;
                let text = if prose { row.trim_start() } else { row };
                let lead = if n == 0 { line.lead } else { "  " };
                rows.push((self.paint(line, lead, text), columns(lead) + columns(text)));
            }
        }
        if let Some(border) = border.filter(|_| boxed.is_none()) {
            rows.push((format!("\x1b[2m  {}", cut(border.hint, self.width - 3)), 0));
        }

        // Rows that scrolled off the top couldn't be erased again, so show the end of a UI that
        // doesn't fit.
        let room = self
            .height
            .saturating_sub(if boxed.is_some() { 3 } else { 0 })
            .max(1);
        let skip = rows.len().saturating_sub(room);
        let rows = &rows[skip..];
        let at = at.map(|(row, col)| (row.saturating_sub(skip), col));
        let Some(border) = boxed else {
            return (rows.iter().map(|(row, _)| row.clone()).collect(), at);
        };

        // Clockwise from the top left corner.
        let around = (2 * (outer + rows.len())) as f32;
        let edge = |place: usize, c: char| {
            let color = if border.risky {
                "\x1b[33m".to_owned()
            } else {
                self.colors.at(place as f32 / around - self.phase)
            };
            format!("{color}{c}")
        };
        let corner = |x: usize, left: char, right: char| match x {
            0 => left,
            x if x == outer - 1 => right,
            _ => '─',
        };
        let mut out = vec![
            (0..outer)
                .map(|x| edge(x, corner(x, '╭', '╮')))
                .collect::<String>(),
        ];
        for (y, (row, columns)) in rows.iter().enumerate() {
            let left = edge(2 * outer + 2 * rows.len() - 1 - y, '│');
            let right = edge(outer + y, '│');
            let pad = " ".repeat((outer - 4).saturating_sub(*columns));
            out.push(format!("{left}\x1b[0m {row}\x1b[0m{pad} {right}"));
        }
        let bottom = 2 * outer + rows.len() - 1;
        out.push(
            (0..outer)
                .map(|x| edge(bottom - x, corner(x, '╰', '╯')))
                .collect(),
        );
        out.push(format!("\x1b[0;2m  {}", cut(border.hint, outer - 2)));
        (out, at.map(|(row, col)| (row + 1, col + 2)))
    }

    fn paint(&self, line: &Line, lead: &str, text: &str) -> String {
        let color = match line.style {
            Style::Plain => "",
            Style::Command => "\x1b[1;32m",
            Style::Dim | Style::Shimmer(_) => "\x1b[2m",
            Style::Warn => "\x1b[33m",
        };
        let lead = if line.glow {
            format!("{}{lead}\x1b[0m{color}", self.colors.at(-self.phase))
        } else {
            format!("{color}{lead}")
        };
        match line.style {
            Style::Shimmer(t) => lead + &self.colors.shimmer(text, t),
            _ => lead + text,
        }
    }
}

fn columns(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(0)).sum()
}

fn cut(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

pub struct Screen {
    tty: File,
    /// The cursor's row, from the first row of the UI.
    row: usize,
    /// Which agents failed before the one that answered.
    notice: Option<String>,
    left: bool,
    colors: Colors,
    /// How far round the border's colours have gone, in turns.
    phase: f32,
    drawn: Instant,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        terminal::enable_raw_mode()?;
        // The UI starts on the row below the prompt; `close` goes back up to it.
        let opened = write!(tty, "\r\n").and_then(|()| queue!(tty, EnableBracketedPaste));
        if let Err(e) = opened.and_then(|()| tty.flush()) {
            let _ = terminal::disable_raw_mode();
            return Err(e);
        }
        Ok(Self {
            tty,
            row: 0,
            notice: None,
            left: false,
            colors: Colors::detect(),
            phase: 0.0,
            drawn: Instant::now(),
        })
    }

    /// Replaces the UI with `lines`. `caret` is a line and a character in it, lead included.
    pub fn draw(
        &mut self,
        lines: &[Line],
        caret: Option<(usize, usize)>,
        border: Option<&Border>,
    ) -> io::Result<()> {
        // Adding up what each frame moved, rather than going by the clock, lets the speed change
        // without a jump.
        let passed = self.drawn.elapsed().as_secs_f32().min(0.2);
        self.drawn = Instant::now();
        self.phase += passed * border.map_or(0.0, |b| b.speed);
        let (width, height) = terminal::size()?;
        let height = usize::from(height).saturating_sub(2).max(3);
        self.paint(lines, caret, border, width.into(), height)
    }

    /// Replaces the UI with `lines` in full, to stay in the scrollback.
    fn leave(&mut self, lines: &[Line]) -> io::Result<()> {
        self.paint(lines, None, None, terminal::size()?.0.into(), usize::MAX)?;
        write!(self.tty, "\r\n")?;
        self.left = true;
        Ok(())
    }

    fn paint(
        &mut self,
        lines: &[Line],
        caret: Option<(usize, usize)>,
        border: Option<&Border>,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let notice = self.notice.as_ref().map(|n| Line::new(Style::Dim, "  ", n));
        let lines: Vec<_> = lines.iter().chain(&notice).collect();
        let view = View {
            width,
            height,
            colors: self.colors,
            phase: self.phase,
        };
        let (rows, caret) = view.compose(&lines, caret, border);

        // Drawn over the last frame and sent in one go, so animations don't flicker in terminals
        // without synchronized updates.
        let mut out = Vec::new();
        queue!(out, terminal::BeginSynchronizedUpdate, cursor::Hide)?;
        up(&mut out, self.row)?;
        write!(out, "\r")?;
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                write!(out, "\r\n")?;
            }
            write!(out, "{row}\x1b[0m")?;
            queue!(out, terminal::Clear(terminal::ClearType::UntilNewLine))?;
        }
        // What's left of a taller frame.
        queue!(out, terminal::Clear(terminal::ClearType::FromCursorDown))?;
        self.row = rows.len().saturating_sub(1);
        if let Some((row, col)) = caret {
            up(&mut out, self.row - row)?;
            write!(out, "\r")?;
            queue!(out, cursor::MoveRight(col as u16), cursor::Show)?;
            self.row = row;
        }
        queue!(out, terminal::EndSynchronizedUpdate)?;
        self.tty.write_all(&out)
    }

    fn erase(&mut self) -> io::Result<()> {
        up(&mut self.tty, self.row)?;
        self.row = 0;
        write!(self.tty, "\r")?;
        queue!(
            self.tty,
            terminal::Clear(terminal::ClearType::FromCursorDown)
        )
    }

    /// Gives the terminal back, with the cursor on the prompt's row unless something was left
    /// below it.
    pub fn close(&mut self) -> io::Result<()> {
        if !self.left {
            self.erase()?;
            up(&mut self.tty, 1)?;
        }
        queue!(self.tty, DisableBracketedPaste, cursor::Show)?;
        self.tty.flush()?;
        terminal::disable_raw_mode()
    }
}

/// `MoveUp(0)` moves up by one on most terminals.
fn up(out: &mut impl Write, rows: usize) -> io::Result<()> {
    if rows > 0 {
        queue!(out, cursor::MoveUp(rows as u16))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows without escape sequences, and the caret.
    fn composed(width: usize, lines: &[Line], risky: bool) -> (Vec<String>, (usize, usize)) {
        let view = View {
            width,
            height: 12,
            colors: Colors::True,
            phase: 0.3,
        };
        let border = Border {
            hint: "enter ask · esc cancel",
            speed: 0.0,
            risky,
        };
        let lines: Vec<_> = lines.iter().collect();
        let caret = (lines.len() - 1, 3);
        let (rows, caret) = view.compose(&lines, Some(caret), Some(&border));
        let plain = |row: &String| {
            let parts = row.split('\x1b');
            parts
                .map(|p| p.split_once('m').map_or(p, |(_, rest)| rest))
                .collect()
        };
        (rows.iter().map(plain).collect(), caret.unwrap())
    }

    #[test]
    fn the_box_lines_up() {
        let long = "words that go on ".repeat(60);
        for width in [24, 25, 60, 80, 200] {
            for text in [
                "",
                "hi",
                "日本語のファイルを探してください、お願いします",
                &long,
            ] {
                let lines = [
                    Line::new(Style::Command, "❯ ", text),
                    Line::new(Style::Shimmer(0.7), "⠋ ", text).glow(),
                    Line::new(Style::Plain, "✦ ", "ab"),
                ];
                let (rows, _) = composed(width, &lines, false);
                let outer = (width - 1).min(80);
                let (hint, rows) = rows.split_last().unwrap();
                assert!(columns(hint) < width && rows.len() <= 11, "{rows:#?}");
                for row in rows {
                    assert_eq!(columns(row), outer, "{width} {row}");
                }
                assert!(rows[0].starts_with('╭') && rows.last().unwrap().ends_with('╯'));
            }
        }
    }

    #[test]
    fn the_caret_is_in_the_box() {
        let (rows, (row, col)) = composed(40, &[Line::new(Style::Plain, "✦ ", "xyz")], true);
        assert_eq!(rows[row].chars().nth(col), Some('y'), "{rows:#?}");
        // Without room for a box there's still a prompt and a hint.
        let (rows, caret) = composed(20, &[Line::new(Style::Plain, "✦ ", "xyz")], false);
        assert_eq!((rows[0].as_str(), rows.len(), caret), ("✦ xyz", 2, (0, 3)));
    }

    #[test]
    fn wrapping_places_every_character() {
        let (rows, places) = Line::new(Style::Plain, "? ", "abcdef").wrap(7);
        assert_eq!(rows, ["abcd", "ef"]);
        assert_eq!(places[4], (1, 0));
        assert_eq!(places[6], (1, 2));
        // Words stay whole, and the places follow them.
        let (rows, places) = Line::new(Style::Plain, "", "ab cdef").wrap(8);
        assert_eq!(rows, ["ab ", "cdef"]);
        assert_eq!(
            places[2..],
            [(0, 2), (1, 0), (1, 1), (1, 2), (1, 3), (1, 4)]
        );
        // Wide characters don't straddle the edge.
        assert_eq!(
            Line::new(Style::Plain, "", "abc日本").wrap(7).0,
            ["abc", "日本"]
        );
    }

    #[test]
    fn editing() {
        let mut input = Input::default();
        input.insert("find big\nfiles\n");
        assert_eq!(input.text(), "find big files");
        input.key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(input.text(), "find big ");
        input.key(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        input.key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(input.text(), "find xbig ");
        input.key(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        input.key(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(input.take(), "find");
        input.key(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(input.text(), "");
    }
}
