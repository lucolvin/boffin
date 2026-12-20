//! The moving parts of the UI. Everything here is a function of the time since it started.

use std::env;

/// The glyph before a question.
pub const STAR: &str = "✦ ";

/// How long the prompt keeps moving with nobody typing.
pub const IDLE_SECS: f32 = 60.0;

/// The colours the terminal can show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Colors {
    None,
    Ansi256,
    True,
}

impl Colors {
    pub fn detect() -> Self {
        if env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return Self::None;
        }
        match env::var("COLORTERM").as_deref() {
            Ok("truecolor" | "24bit") => Self::True,
            _ => Self::Ansi256,
        }
    }

    /// The escape sequence for a point on a loop from cyan through violet and pink. 1 is a full
    /// turn.
    pub fn at(self, turn: f32) -> String {
        const STOPS: [[f32; 3]; 3] = [[70., 215., 255.], [160., 120., 255.], [255., 110., 190.]];
        let place = turn.rem_euclid(1.0) * STOPS.len() as f32;
        let (from, part) = (place as usize % STOPS.len(), place.fract());
        let to = STOPS[(from + 1) % STOPS.len()];
        let mix = |i: usize| STOPS[from][i] + (to[i] - STOPS[from][i]) * part;
        let [r, g, b] = [mix(0), mix(1), mix(2)];
        match self {
            Self::None => String::new(),
            Self::True => format!("\x1b[38;2;{};{};{}m", r as u8, g as u8, b as u8),
            Self::Ansi256 => {
                // The 6×6×6 cube has its levels at 0, 95, 135, 175, 215 and 255.
                let level = |c: f32| match c {
                    ..48.0 => 0,
                    _ => ((c - 55.0) / 40.0).round().clamp(1.0, 5.0) as u8,
                };
                format!(
                    "\x1b[38;5;{}m",
                    16 + 36 * level(r) + 6 * level(g) + level(b)
                )
            }
        }
    }

    /// Dim text with a band of light passing over it.
    pub fn shimmer(self, text: &str, t: f32) -> String {
        const PERIOD: f32 = 2.2;
        const HALF_BAND: f32 = 4.0;
        const DIM: &str = "\x1b[0;2m";
        if self == Self::None {
            return format!("{DIM}{text}");
        }
        let travel = text.chars().count() as f32 + 4.0 * HALF_BAND;
        let center = t.rem_euclid(PERIOD) / PERIOD * travel - 2.0 * HALF_BAND;
        let mut out = String::from(DIM);
        let mut lit = false;
        for (i, c) in text.chars().enumerate() {
            let now = (i as f32 - center).abs() < HALF_BAND;
            if now {
                out += "\x1b[0m";
                out += &self.at(t * 0.2 + i as f32 * 0.03);
            } else if lit {
                out += DIM;
            }
            lit = now;
            out.push(c);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shimmer_moves_and_keeps_the_text() {
        let plain = |s: &str| -> String {
            s.split('\x1b')
                .map(|p| p.split_once('m').map_or(p, |(_, rest)| rest))
                .collect()
        };
        for colors in [Colors::None, Colors::Ansi256, Colors::True] {
            for i in 0..50 {
                let s = colors.shimmer("ask · esc", i as f32 * 0.1);
                assert_eq!(plain(&s), "ask · esc", "{s:?}");
            }
        }
        assert_ne!(
            Colors::True.shimmer("hello", 0.8),
            Colors::True.shimmer("hello", 1.2)
        );
    }

    #[test]
    fn colours() {
        assert_eq!(Colors::True.at(0.0), "\x1b[38;2;70;215;255m");
        assert_eq!(Colors::True.at(1.0), Colors::True.at(0.0));
        assert_eq!(Colors::Ansi256.at(0.0), "\x1b[38;5;81m");
        assert_eq!(Colors::None.at(0.3), "");
    }
}
