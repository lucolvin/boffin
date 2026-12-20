//! A checklist whose order counts, for `boffin setup`.

use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::ui::{Line, Screen, Style, is_cancel};

pub struct Item {
    pub name: String,
    pub label: String,
    pub on: bool,
}

struct Picker {
    items: Vec<Item>,
    at: usize,
    /// Enter was pressed with nothing selected.
    empty: bool,
}

/// Lets someone choose and order items. `None` if they cancel.
pub fn pick(title: &str, items: Vec<Item>) -> io::Result<Option<Vec<String>>> {
    let mut picker = Picker {
        items,
        at: 0,
        empty: false,
    };
    let mut screen = Screen::open()?;
    let picked = picker.run(title, &mut screen);
    let closed = screen.close();
    picked.and_then(|p| closed.map(|()| p))
}

impl Picker {
    fn run(&mut self, title: &str, screen: &mut Screen) -> io::Result<Option<Vec<String>>> {
        loop {
            screen.draw(&self.lines(title), None, None)?;
            // Anything else, such as a resize, only needs drawing again.
            if let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
            {
                if is_cancel(&key) {
                    return Ok(None);
                }
                if key.code == KeyCode::Enter {
                    let picked = self.picked();
                    if !picked.is_empty() {
                        return Ok(Some(picked));
                    }
                    self.empty = true;
                } else {
                    self.key(&key);
                }
            }
        }
    }

    fn picked(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|i| i.on)
            .map(|i| i.name.clone())
            .collect()
    }

    fn key(&mut self, key: &KeyEvent) {
        self.empty = false;
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let last = self.items.len() - 1;
        let (up, down) = ((self.at + last) % (last + 1), (self.at + 1) % (last + 1));
        match key.code {
            // Moving an item stops at the ends; moving the cursor wraps around.
            KeyCode::Up if shift => self.carry(self.at.saturating_sub(1)),
            KeyCode::Down if shift => self.carry((self.at + 1).min(last)),
            KeyCode::Char('K') => self.carry(self.at.saturating_sub(1)),
            KeyCode::Char('J') => self.carry((self.at + 1).min(last)),
            KeyCode::Up | KeyCode::Char('k') => self.at = up,
            KeyCode::Down | KeyCode::Char('j') => self.at = down,
            KeyCode::Char(' ') => self.items[self.at].on ^= true,
            _ => {}
        }
    }

    fn carry(&mut self, to: usize) {
        self.items.swap(self.at, to);
        self.at = to;
    }

    fn lines(&self, title: &str) -> Vec<Line> {
        let mut lines = vec![
            Line::new(Style::Plain, "  ", title),
            Line::new(Style::Plain, "", ""),
        ];
        let width = self.items.iter().map(|i| i.name.len()).max().unwrap_or(0);
        let mut place = 0;
        for (i, item) in self.items.iter().enumerate() {
            let mark = if item.on {
                place += 1;
                format!("◉ {place}")
            } else {
                "◯  ".to_owned()
            };
            let (style, lead) = match (i == self.at, item.on) {
                (true, _) => (Style::Command, "❯ "),
                (false, true) => (Style::Plain, "  "),
                (false, false) => (Style::Dim, "  "),
            };
            let text = format!("{mark}  {:<width$}  {}", item.name, item.label);
            lines.push(Line::new(style, lead, text.trim_end()));
        }
        lines.push(Line::new(Style::Plain, "", ""));
        lines.push(if self.empty {
            Line::new(Style::Warn, "  ", "select at least one with space")
        } else {
            let keys = "↑↓ move · space select · shift+↑↓ or J/K reorder · enter save · esc cancel";
            Line::new(Style::Dim, "  ", keys)
        });
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(keys: &[(KeyCode, KeyModifiers)]) -> Picker {
        let item = |name: &str| Item {
            name: name.into(),
            label: String::new(),
            on: name != "c",
        };
        let items = ["a", "b", "c"].map(item).into();
        let mut picker = Picker {
            items,
            at: 0,
            empty: false,
        };
        for (code, modifiers) in keys {
            picker.key(&KeyEvent::new(*code, *modifiers));
        }
        picker
    }

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

    #[test]
    fn selects() {
        assert_eq!(after(&[]).picked(), ["a", "b"]);
        assert_eq!(after(&[(KeyCode::Char(' '), NONE)]).picked(), ["b"]);
        // Up from the top wraps to the bottom.
        let keys = [(KeyCode::Up, NONE), (KeyCode::Char(' '), NONE)];
        assert_eq!(after(&keys).picked(), ["a", "b", "c"]);
    }

    #[test]
    fn reorders_and_stops_at_the_ends() {
        let down = (KeyCode::Down, SHIFT);
        assert_eq!(after(&[down]).picked(), ["b", "a"]);
        let p = after(&[down, down, down, down]);
        assert_eq!((p.at, p.items[2].name.as_str()), (2, "a"));
        assert_eq!(
            after(&[(KeyCode::Char('J'), SHIFT), (KeyCode::Up, SHIFT)]).picked(),
            ["a", "b"]
        );
    }
}
