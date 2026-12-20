//! Colours and local time for what's printed on stdout.

use std::io::{self, IsTerminal};

#[derive(Clone, Copy)]
pub struct Paint(bool);

impl Paint {
    pub fn stdout() -> Self {
        Self(
            io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        )
    }

    #[cfg(test)]
    pub fn off() -> Self {
        Self(false)
    }

    fn wrap(self, code: &str, text: impl AsRef<str>) -> String {
        let text = text.as_ref();
        if self.0 && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn bold(self, text: impl AsRef<str>) -> String {
        self.wrap("1", text)
    }
    pub fn dim(self, text: impl AsRef<str>) -> String {
        self.wrap("2", text)
    }
    pub fn red(self, text: impl AsRef<str>) -> String {
        self.wrap("31", text)
    }
    pub fn green(self, text: impl AsRef<str>) -> String {
        self.wrap("32", text)
    }
    pub fn yellow(self, text: impl AsRef<str>) -> String {
        self.wrap("33", text)
    }
    pub fn cyan(self, text: impl AsRef<str>) -> String {
        self.wrap("36", text)
    }
}

/// A moment in the local time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    pub year: i32,
    /// From 1.
    pub month: i32,
    pub day: i32,
    /// From 0, Sunday.
    pub weekday: i32,
    pub hour: i32,
    pub minute: i32,
}

impl Local {
    pub fn at(unix_secs: i64) -> Self {
        let secs = unix_secs as libc::time_t;
        // SAFETY: tm is plain data for which zeroes are valid, and localtime_r only writes to it.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&secs, &mut tm);
            tm
        };
        Self {
            year: tm.tm_year + 1900,
            month: tm.tm_mon + 1,
            day: tm.tm_mday,
            weekday: tm.tm_wday,
            hour: tm.tm_hour,
            minute: tm.tm_min,
        }
    }

    /// Days since the epoch, to tell dates apart and count between them.
    pub fn day_number(self) -> i64 {
        // Howard Hinnant's days_from_civil.
        let (m, d) = (i64::from(self.month), i64::from(self.day));
        let y = i64::from(self.year) - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    }

    /// `Today`, `Yesterday` or a date.
    pub fn day_name(self, today: Self) -> String {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        match today.day_number() - self.day_number() {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            _ => {
                let year = if self.year == today.year {
                    String::new()
                } else {
                    format!(" {}", self.year)
                };
                format!(
                    "{} {} {}{year}",
                    DAYS[self.weekday as usize % 7],
                    MONTHS[(self.month - 1) as usize % 12],
                    self.day
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers() {
        let day = |year, month, day| Local {
            year,
            month,
            day,
            weekday: 0,
            hour: 0,
            minute: 0,
        };
        assert_eq!(day(1970, 1, 1).day_number(), 0);
        assert_eq!(day(2000, 3, 1).day_number(), 11_017);
        assert_eq!(
            day(2027, 1, 1).day_number() - day(2026, 12, 31).day_number(),
            1
        );
        assert_eq!(
            day(2028, 3, 1).day_number() - day(2028, 2, 28).day_number(),
            2
        );
        assert_eq!(day(2026, 12, 31).day_name(day(2027, 1, 1)), "Yesterday");
        assert_eq!(
            day(2026, 12, 20).day_name(day(2027, 1, 1)),
            "Sun Dec 20 2026"
        );
    }
}
