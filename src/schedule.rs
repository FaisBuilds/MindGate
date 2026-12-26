use crate::ui::UserError;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ];

    pub fn index(self) -> u8 {
        match self {
            Weekday::Mon => 0,
            Weekday::Tue => 1,
            Weekday::Wed => 2,
            Weekday::Thu => 3,
            Weekday::Fri => 4,
            Weekday::Sat => 5,
            Weekday::Sun => 6,
        }
    }

    pub fn from_index(idx: u8) -> Self {
        Self::ALL[(idx % 7) as usize]
    }

    pub fn from_chrono(wd: chrono::Weekday) -> Self {
        match wd {
            chrono::Weekday::Mon => Weekday::Mon,
            chrono::Weekday::Tue => Weekday::Tue,
            chrono::Weekday::Wed => Weekday::Wed,
            chrono::Weekday::Thu => Weekday::Thu,
            chrono::Weekday::Fri => Weekday::Fri,
            chrono::Weekday::Sat => Weekday::Sat,
            chrono::Weekday::Sun => Weekday::Sun,
        }
    }

    pub fn prev(self) -> Self {
        Self::from_index((self.index() + 6) % 7)
    }

    pub fn short(self) -> &'static str {
        match self {
            Weekday::Mon => "mon",
            Weekday::Tue => "tue",
            Weekday::Wed => "wed",
            Weekday::Thu => "thu",
            Weekday::Fri => "fri",
            Weekday::Sat => "sat",
            Weekday::Sun => "sun",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        }
    }

    pub fn parse_single(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mon" | "monday" => Some(Weekday::Mon),
            "tue" | "tues" | "tuesday" => Some(Weekday::Tue),
            "wed" | "wednesday" => Some(Weekday::Wed),
            "thu" | "thur" | "thurs" | "thursday" => Some(Weekday::Thu),
            "fri" | "friday" => Some(Weekday::Fri),
            "sat" | "saturday" => Some(Weekday::Sat),
            "sun" | "sunday" => Some(Weekday::Sun),
            _ => None,
        }
    }
}

impl fmt::Display for Weekday {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short())
    }
}

/// Minutes since midnight: 0..=1440 (1440 represents `24:00`, end of day).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime {
    minutes: u16,
}

impl ClockTime {
    pub fn from_hm(hour: u8, minute: u8, allow_2400: bool) -> Result<Self, UserError> {
        if allow_2400 && hour == 24 && minute == 0 {
            return Ok(Self { minutes: 1440 });
        }
        if hour > 23 || minute > 59 {
            return Err(UserError::new(
                format!("Invalid time `{hour:02}:{minute:02}`."),
                "Times use 24-hour HH:MM format from 00:00 to 23:59 (or 24:00 as an end time).",
                "Try a valid range such as `09:00-17:00` or `22:00-06:00`.",
            ));
        }
        Ok(Self {
            minutes: u16::from(hour) * 60 + u16::from(minute),
        })
    }

    pub fn parse(raw: &str, allow_2400: bool) -> Result<Self, UserError> {
        let trimmed = raw.trim();
        let Some((h_str, m_str)) = trimmed.split_once(':') else {
            return Err(UserError::new(
                format!("Invalid time `{trimmed}`."),
                "Times must use HH:MM format in 24-hour time.",
                "Try a valid range such as `09:00-17:00`.",
            ));
        };
        if h_str.len() != 2 || m_str.len() != 2 {
            return Err(UserError::new(
                format!("Invalid time `{trimmed}`."),
                "Hours and minutes must each be two digits (HH:MM).",
                "Try `09:00-17:00` instead of single-digit hours.",
            ));
        }
        let hour = h_str.parse::<u8>().map_err(|_| {
            UserError::new(
                format!("Invalid time `{trimmed}`."),
                "Hours must be numeric digits between 00 and 23.",
                "Try a valid range such as `09:00-17:00`.",
            )
        })?;
        let minute = m_str.parse::<u8>().map_err(|_| {
            UserError::new(
                format!("Invalid time `{trimmed}`."),
                "Minutes must be numeric digits between 00 and 59.",
                "Try a valid range such as `09:00-17:00`.",
            )
        })?;
        Self::from_hm(hour, minute, allow_2400)
    }

    pub fn total_minutes(self) -> u16 {
        self.minutes
    }

    pub fn hour(self) -> u8 {
        (self.minutes / 60) as u8
    }

    pub fn minute(self) -> u8 {
        (self.minutes % 60) as u8
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour(), self.minute())
    }
}

impl Serialize for ClockTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        ClockTime::parse(&s, true).map_err(|e| serde::de::Error::custom(e.what))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleWindow {
    pub days: Vec<Weekday>,
    pub start: ClockTime,
    pub end: ClockTime,
}

impl ScheduleWindow {
    pub fn parse(days_str: &str, time_range: &str) -> Result<Self, UserError> {
        let days = parse_days(days_str)?;
        let (start, end) = parse_time_range(time_range)?;
        Ok(Self { days, start, end })
    }

    pub fn is_overnight(&self) -> bool {
        self.end.total_minutes() < self.start.total_minutes()
    }

    pub fn is_active_at(&self, dt: DateTime<Local>) -> bool {
        let wd = Weekday::from_chrono(dt.weekday());
        let minute_of_day = (dt.hour() as u16) * 60 + (dt.minute() as u16);

        if !self.is_overnight() {
            self.days.contains(&wd)
                && minute_of_day >= self.start.total_minutes()
                && minute_of_day < self.end.total_minutes()
        } else {
            let started_today =
                self.days.contains(&wd) && minute_of_day >= self.start.total_minutes();
            let started_yesterday =
                self.days.contains(&wd.prev()) && minute_of_day < self.end.total_minutes();
            started_today || started_yesterday
        }
    }

    pub fn canonical_string(&self) -> String {
        format!("{} {}-{}", format_days(&self.days), self.start, self.end)
    }

    fn candidate_boundaries_for_date(&self, date: NaiveDate) -> Vec<DateTime<Local>> {
        let mut out = Vec::new();
        let wd = Weekday::from_chrono(date.weekday());
        if !self.days.contains(&wd) {
            return out;
        }

        if let Some(start_dt) = resolve_local_hm(date, self.start) {
            out.push(start_dt);
        }

        let end_date = if self.is_overnight() {
            date + Duration::days(1)
        } else {
            date
        };
        if let Some(end_dt) = resolve_local_hm(end_date, self.end) {
            out.push(end_dt);
        }

        out
    }
}

impl fmt::Display for ScheduleWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical_string())
    }
}

fn resolve_local_hm(date: NaiveDate, time: ClockTime) -> Option<DateTime<Local>> {
    let (target_date, naive_time) = if time.total_minutes() == 1440 {
        (date + Duration::days(1), NaiveTime::from_hms_opt(0, 0, 0)?)
    } else {
        (
            date,
            NaiveTime::from_hms_opt(u32::from(time.hour()), u32::from(time.minute()), 0)?,
        )
    };
    let naive_dt = target_date.and_time(naive_time);
    Local.from_local_datetime(&naive_dt).earliest()
}

pub fn parse_days(input: &str) -> Result<Vec<Weekday>, UserError> {
    let trimmed = input.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err(UserError::new(
            "Cannot parse schedule: days cannot be empty.",
            "A schedule requires one or more days of the week.",
            "Use days like `mon-fri`, `sat,sun`, `daily`, or `mon`.",
        ));
    }

    let mut mask = [false; 7];
    for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return Err(UserError::new(
                format!("Invalid day list `{input}`."),
                "Day lists cannot contain empty entries.",
                "Use a list like `mon,wed,fri` or a range like `mon-fri`.",
            ));
        }

        match token {
            "daily" | "everyday" | "all" => {
                mask.fill(true);
                continue;
            }
            "weekdays" => {
                mask[..5].fill(true);
                continue;
            }
            "weekends" => {
                mask[5] = true;
                mask[6] = true;
                continue;
            }
            _ => {}
        }

        if let Some((start_raw, end_raw)) = token.split_once('-') {
            let start = Weekday::parse_single(start_raw).ok_or_else(|| {
                UserError::new(
                    format!("Invalid day `{start_raw}` in `{input}`."),
                    "Days must be weekday names such as mon, tue, wed, thu, fri, sat, sun.",
                    "Try `mon-fri` or `sat,sun`.",
                )
            })?;
            let end = Weekday::parse_single(end_raw).ok_or_else(|| {
                UserError::new(
                    format!("Invalid day `{end_raw}` in `{input}`."),
                    "Days must be weekday names such as mon, tue, wed, thu, fri, sat, sun.",
                    "Try `mon-fri` or `sat,sun`.",
                )
            })?;
            let mut cur = start.index();
            loop {
                mask[cur as usize] = true;
                if cur == end.index() {
                    break;
                }
                cur = (cur + 1) % 7;
            }
        } else {
            let day = Weekday::parse_single(token).ok_or_else(|| {
                UserError::new(
                    format!("Invalid day `{token}`."),
                    "Days must be weekday names (mon..sun), ranges (mon-fri), or aliases (daily, weekdays, weekends).",
                    "Try `gauntlet schedule set mon-fri 09:00-17:00`.",
                )
            })?;
            mask[day.index() as usize] = true;
        }
    }

    let days: Vec<Weekday> = Weekday::ALL
        .iter()
        .copied()
        .filter(|d| mask[d.index() as usize])
        .collect();
    if days.is_empty() {
        return Err(UserError::new(
            format!("Invalid day specification `{input}`."),
            "No valid days were matched.",
            "Try `mon-fri` or `daily`.",
        ));
    }
    Ok(days)
}

pub fn parse_time_range(input: &str) -> Result<(ClockTime, ClockTime), UserError> {
    let trimmed = input.trim();
    let Some((start_raw, end_raw)) = trimmed.split_once('-') else {
        return Err(UserError::new(
            format!("Invalid time range `{trimmed}`."),
            "A time range must have a start and end separated by `-` (HH:MM-HH:MM).",
            "Try `09:00-17:00` or `22:00-06:00`.",
        ));
    };
    if end_raw.contains('-') {
        return Err(UserError::new(
            format!("Invalid time range `{trimmed}`."),
            "A time range must contain exactly one `-` separator.",
            "Try `09:00-17:00`.",
        ));
    }
    let start = ClockTime::parse(start_raw, false)?;
    let end = ClockTime::parse(end_raw, true)?;
    if start == end {
        return Err(UserError::new(
            format!("Invalid time range `{trimmed}`."),
            "Start and end times cannot be identical (zero-length window).",
            "Use distinct start and end times, e.g. `09:00-17:00` or `00:00-24:00`.",
        ));
    }
    Ok((start, end))
}

pub fn format_days(days: &[Weekday]) -> String {
    let mut mask = [false; 7];
    for &d in days {
        mask[d.index() as usize] = true;
    }
    if mask.iter().all(|&b| b) {
        return "mon-sun".to_string();
    }
    let mut parts = Vec::new();
    let mut i = 0usize;
    while i < 7 {
        if !mask[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i + 1 < 7 && mask[i + 1] {
            i += 1;
        }
        let end = i;
        if end - start >= 2 {
            parts.push(format!(
                "{}-{}",
                Weekday::ALL[start].short(),
                Weekday::ALL[end].short()
            ));
        } else if end == start + 1 {
            parts.push(Weekday::ALL[start].short().to_string());
            parts.push(Weekday::ALL[end].short().to_string());
        } else {
            parts.push(Weekday::ALL[start].short().to_string());
        }
        i += 1;
    }
    parts.join(",")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextTransition {
    pub at: DateTime<Local>,
    pub into_window: bool,
}

impl NextTransition {
    pub fn label(&self) -> String {
        let wd = Weekday::from_chrono(self.at.weekday()).title();
        format!("{wd} {:02}:{:02}", self.at.hour(), self.at.minute())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleEvaluation {
    pub in_window: bool,
    pub active_windows: Vec<String>,
    pub next_transition: Option<NextTransition>,
}

pub fn evaluate_schedule(windows: &[ScheduleWindow], now: DateTime<Local>) -> ScheduleEvaluation {
    let active_windows: Vec<String> = windows
        .iter()
        .filter(|w| w.is_active_at(now))
        .map(ScheduleWindow::canonical_string)
        .collect();
    let in_window = !active_windows.is_empty();

    if windows.is_empty() {
        return ScheduleEvaluation {
            in_window: false,
            active_windows,
            next_transition: None,
        };
    }

    let today = now.date_naive();
    let mut candidates: Vec<DateTime<Local>> = Vec::new();
    for offset in -1..=8 {
        let date = today + Duration::days(offset);
        for w in windows {
            candidates.extend(w.candidate_boundaries_for_date(date));
        }
    }
    candidates.retain(|&t| t > now);
    candidates.sort();
    candidates.dedup();

    let next_transition = candidates.into_iter().find_map(|candidate| {
        let state_at_candidate = windows.iter().any(|w| w.is_active_at(candidate));
        if state_at_candidate != in_window {
            Some(NextTransition {
                at: candidate,
                into_window: state_at_candidate,
            })
        } else {
            None
        }
    });

    ScheduleEvaluation {
        in_window,
        active_windows,
        next_transition,
    }
}

pub fn format_relative_duration(delta_secs: i64) -> String {
    let secs = delta_secs.max(0);
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    let rem_secs = secs % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{rem_secs}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_dt(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        let naive = NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    }

    #[test]
    fn parse_days_ranges_lists_and_aliases() {
        assert_eq!(
            parse_days("mon-fri").unwrap(),
            vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri
            ]
        );
        assert_eq!(
            parse_days("sat,sun").unwrap(),
            vec![Weekday::Sat, Weekday::Sun]
        );
        assert_eq!(parse_days("daily").unwrap(), Weekday::ALL.to_vec());
        assert_eq!(
            parse_days("fri-mon").unwrap(),
            vec![Weekday::Mon, Weekday::Fri, Weekday::Sat, Weekday::Sun]
        );
        assert_eq!(format_days(&parse_days("mon-fri").unwrap()), "mon-fri");
        assert_eq!(format_days(&parse_days("sat,sun").unwrap()), "sat,sun");
    }

    #[test]
    fn parse_time_range_rejects_bad_inputs() {
        assert!(parse_time_range("09:00-09:00").is_err());
        assert!(parse_time_range("9:00-17:00").is_err());
        assert!(parse_time_range("25:00-17:00").is_err());
        assert!(parse_time_range("24:00-01:00").is_err());
        assert!(parse_time_range("09:00").is_err());
        assert!(parse_time_range("00:00-24:00").is_ok());
        assert!(parse_time_range("22:00-06:00").is_ok());
    }

    #[test]
    fn standard_window_boundaries() {
        // 2026-06-01 is Monday.
        let win = ScheduleWindow::parse("mon-fri", "09:00-17:00").unwrap();
        let before = local_dt(2026, 6, 1, 8, 59);
        let start = local_dt(2026, 6, 1, 9, 0);
        let inside = local_dt(2026, 6, 1, 12, 30);
        let end = local_dt(2026, 6, 1, 17, 0);
        let saturday = local_dt(2026, 6, 6, 12, 0);

        assert!(!win.is_active_at(before));
        assert!(win.is_active_at(start));
        assert!(win.is_active_at(inside));
        assert!(!win.is_active_at(end));
        assert!(!win.is_active_at(saturday));

        let eval_before = evaluate_schedule(std::slice::from_ref(&win), before);
        assert!(!eval_before.in_window);
        assert_eq!(
            eval_before.next_transition.as_ref().unwrap().label(),
            "Mon 09:00"
        );
        assert!(eval_before.next_transition.as_ref().unwrap().into_window);

        let eval_inside = evaluate_schedule(std::slice::from_ref(&win), start);
        assert!(eval_inside.in_window);
        assert_eq!(
            eval_inside.next_transition.as_ref().unwrap().label(),
            "Mon 17:00"
        );
        assert!(!eval_inside.next_transition.as_ref().unwrap().into_window);
    }

    #[test]
    fn overnight_window_spans_midnight() {
        // 2026-06-01 is Monday, 2026-06-02 is Tuesday.
        let win = ScheduleWindow::parse("mon", "22:00-06:00").unwrap();
        assert!(!win.is_active_at(local_dt(2026, 6, 1, 21, 59)));
        assert!(win.is_active_at(local_dt(2026, 6, 1, 22, 0)));
        assert!(win.is_active_at(local_dt(2026, 6, 2, 2, 0)));
        assert!(!win.is_active_at(local_dt(2026, 6, 2, 6, 0)));

        let eval = evaluate_schedule(&[win], local_dt(2026, 6, 2, 2, 0));
        assert!(eval.in_window);
        assert_eq!(eval.next_transition.as_ref().unwrap().label(), "Tue 06:00");
        assert!(!eval.next_transition.as_ref().unwrap().into_window);
    }

    #[test]
    fn adjacent_windows_merge_for_next_transition() {
        let w1 = ScheduleWindow::parse("mon", "09:00-12:00").unwrap();
        let w2 = ScheduleWindow::parse("mon", "12:00-17:00").unwrap();
        let eval = evaluate_schedule(&[w1, w2], local_dt(2026, 6, 1, 10, 0));
        assert!(eval.in_window);
        assert_eq!(eval.next_transition.as_ref().unwrap().label(), "Mon 17:00");
        assert!(!eval.next_transition.as_ref().unwrap().into_window);
    }
}
