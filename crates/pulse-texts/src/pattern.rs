//! The date and time patterns of.NET (`dddd, MMMM d, yyyy`), which the format keys of `texts/` hold for each language.
//! Only the letters that the 14 patterns use are known: d, M, y, H, h, m and tt, and text in single quotes.

use crate::Language;

/// A day and a minute of the day, in the words the pattern needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub year: i64,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 is Sunday.
    pub weekday: usize,
    pub hour: u32,
    pub minute: u32,
}

pub fn apply(lang: &Language, pattern: &str, d: &Parts) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            // A text in quotes goes out as it stands.
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                out.push(chars[i]);
                i += 1;
            }
            i += 1;
            continue;
        }
        let mut run = 1;
        while i + run < chars.len() && chars[i + run] == c {
            run += 1;
        }
        i += run;
        match c {
            'd' => match run {
                1 => out.push_str(&d.day.to_string()),
                2 => out.push_str(&format!("{:02}", d.day)),
                3 => out.push_str(&lang.names("Format_DayNamesShort", 7).get(d.weekday).cloned().unwrap_or_default()),
                _ => out.push_str(&lang.names("Format_DayNames", 7).get(d.weekday).cloned().unwrap_or_default()),
            },
            'M' => match run {
                1 => out.push_str(&d.month.to_string()),
                2 => out.push_str(&format!("{:02}", d.month)),
                _ => out.push_str(&lang.names("Format_MonthNames", 12).get(d.month as usize - 1).cloned().unwrap_or_default()),
            },
            'y' => {
                if run <= 2 {
                    out.push_str(&format!("{:02}", d.year.rem_euclid(100)));
                } else {
                    out.push_str(&format!("{:04}", d.year));
                }
            }
            'H' => out.push_str(&if run == 1 { d.hour.to_string() } else { format!("{:02}", d.hour) }),
            'h' => {
                let h = if d.hour % 12 == 0 { 12 } else { d.hour % 12 };
                out.push_str(&if run == 1 { h.to_string() } else { format!("{h:02}") });
            }
            'm' => out.push_str(&if run == 1 { d.minute.to_string() } else { format!("{:02}", d.minute) }),
            't' => {
                let names = lang.names("Format_AmPm", 2);
                let name = names.get(usize::from(d.hour >= 12)).cloned().unwrap_or_default();
                out.push_str(&if run == 1 { name.chars().take(1).collect() } else { name });
            }
            other => out.extend(std::iter::repeat_n(other, run)),
        }
    }
    out
}
