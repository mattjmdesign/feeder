use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn relative_time(then_ms: i64, now_ms: i64) -> String {
    let s = ((now_ms - then_ms).max(0) / 1000) as u64;
    match s {
        0..60 => "just now".to_string(),
        60..3_600 => format!("{}m", s / 60),
        3_600..86_400 => format!("{}h", s / 3_600),
        86_400..604_800 => format!("{}d", s / 86_400),
        604_800..2_592_000 => format!("{}w", s / 604_800),
        2_592_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

pub fn ago(then_ms: i64, now_ms: i64) -> String {
    let t = relative_time(then_ms, now_ms);
    if t == "just now" { t } else { format!("{t} ago") }
}

fn local_calendar(secs: libc::time_t) -> Option<libc::tm> {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { !libc::localtime_r(&secs, &mut tm).is_null() };
    filled.then_some(tm)
}

fn local_ymd(ms: i64) -> (i32, u8, u8, u8) {
    let secs: libc::time_t = ms.div_euclid(1000);
    if let Some(tm) = local_calendar(secs) {
        return (tm.tm_year + 1900, (tm.tm_mon + 1).clamp(1, 12) as u8, tm.tm_mday.clamp(1, 31) as u8, tm.tm_wday.clamp(0, 6) as u8);
    }
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let wday = (days + 4).rem_euclid(7) as u8;
    (y, m, d, wday)
}

pub fn parse_timestamp(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(ms) = text.parse::<i64>() {
        return (ms.unsigned_abs() >= 1_000_000_000_000).then_some(ms);
    }
    let (date, rest) = text.find(['T', ' ']).map_or((text, ""), |at| (&text[..at], &text[at + 1..]));
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    if !rest.is_empty() {
        let mut offset = 0i64;
        let mut explicit_offset = false;
        let mut time = rest;
        let mut zone = "";
        if let Some(stripped) = time.strip_suffix(['Z', 'z']) {
            time = stripped;
            zone = "Z";
        } else if let Some(at) = time.rfind(['+', '-']) {
            zone = &time[at..];
            time = &time[..at];
        }
        let mut clock = time.split(':');
        let hour: u32 = clock.next()?.parse().ok()?;
        let minute: u32 = clock.next()?.parse().ok()?;
        let second = match clock.next() {
            Some(value) => value.split('.').next()?.parse().ok()?,
            None => 0,
        };
        if clock.next().is_some() || hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        if !zone.is_empty() {
            offset = zone_offset(zone)?;
            explicit_offset = true;
        }
        let days = days_from_civil(year, month, day);
        let seconds = days * 86_400 + i64::from(hour * 3_600 + minute * 60 + second);
        if explicit_offset {
            return Some((seconds - offset) * 1000);
        }
        return Some(local_seconds_to_ms(seconds));
    }
    Some(local_seconds_to_ms(days_from_civil(year, month, day) * 86_400))
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

fn local_seconds_to_ms(seconds: i64) -> i64 {
    let Some(tm) = local_calendar(seconds as libc::time_t) else {
        return seconds * 1000;
    };
    let mut guess = seconds - tm.tm_gmtoff;
    for _ in 0..2 {
        let Some(next) = local_calendar(guess as libc::time_t) else {
            break;
        };
        let adjusted = seconds - next.tm_gmtoff;
        if adjusted == guess {
            break;
        }
        guess = adjusted;
    }
    guess * 1000
}

fn zone_offset(zone: &str) -> Option<i64> {
    if zone.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let sign = match zone.as_bytes().first()? {
        b'-' => -1,
        b'+' => 1,
        _ => return None,
    };
    let rest = &zone[1..];
    let (hours, minutes) = if let Some((hours, minutes)) = rest.split_once(':') {
        (hours, minutes)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else {
        (rest, "0")
    };
    let hours: i64 = hours.parse().ok()?;
    let minutes: i64 = minutes.parse().ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 3_600 + minutes * 60))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub minute_of_day: u16,
}

pub fn local_time(ms: i64) -> LocalTime {
    let secs: libc::time_t = ms.div_euclid(1000);
    if let Some(tm) = local_calendar(secs) {
        return LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1).clamp(1, 12) as u8,
            day: tm.tm_mday.clamp(1, 31) as u8,
            weekday: tm.tm_wday.clamp(0, 6) as u8,
            minute_of_day: (tm.tm_hour.clamp(0, 23) * 60 + tm.tm_min.clamp(0, 59)) as u16,
        };
    }
    let (year, month, day, weekday) = local_ymd(ms);
    LocalTime { year, month, day, weekday, minute_of_day: (secs.rem_euclid(86_400) / 60) as u16 }
}

pub fn local_day_start(day_key: i64) -> i64 {
    local_seconds_to_ms(day_key * 86_400)
}

pub fn day_key(ms: i64) -> i64 {
    let (y, m, d, _) = local_ymd(ms);
    days_from_civil(y, m, d)
}

pub fn day_label(then_ms: i64, now_ms: i64) -> String {
    let (ty, tm, td, tw) = local_ymd(then_ms);
    let (ny, nm, nd, _) = local_ymd(now_ms);
    let diff = days_from_civil(ny, nm, nd) - days_from_civil(ty, tm, td);
    match diff {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => {
            const WDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let mon = MONTHS[(tm as usize).saturating_sub(1).min(11)];
            if ty == ny { format!("{}, {mon} {td}", WDAYS[(tw as usize).min(6)]) } else { format!("{mon} {td}, {ty}") }
        }
    }
}

fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + i64::from(m <= 2)) as i32, m as u8, d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_short() {
        let now = 10_000_000_000;
        assert_eq!(relative_time(now - 5_000, now), "just now");
        assert_eq!(relative_time(now - 2 * 3_600_000, now), "2h");
        assert_eq!(relative_time(now - 86_400_000, now), "1d");
        assert_eq!(relative_time(now + 9_000, now), "just now");
    }

    #[test]
    fn timestamps_parse_offsets_and_local_dates() {
        let utc = days_from_civil(2026, 12, 8) * 86_400_000 + 9 * 3_600_000 + 30 * 60_000;
        assert_eq!(parse_timestamp("2026-12-08T09:30:00Z"), Some(utc));
        assert_eq!(parse_timestamp("2026-12-08T14:30:00+05:00"), Some(utc));
        assert_eq!(parse_timestamp("2026-12-08T04:30:00-05:00"), Some(utc));
        assert_eq!(parse_timestamp(&utc.to_string()), Some(utc));
        let day = parse_timestamp("2026-12-08").unwrap();
        assert_eq!(day_key(day), days_from_civil(2026, 12, 8));
        assert_eq!(parse_timestamp("2026-13-01"), None);
        assert_eq!(parse_timestamp("2026-02-31"), None);
        assert_eq!(parse_timestamp("not a date"), None);
    }

    #[test]
    fn millisecond_detection_survives_the_smallest_timestamp() {
        assert_eq!(parse_timestamp("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_timestamp("-1700000000000"), Some(-1_700_000_000_000));
        assert_eq!(parse_timestamp("1700000000"), None);
    }

    #[test]
    fn day_labels_group_today_yesterday_and_earlier() {
        let now = now_ms();
        assert_eq!(day_label(now, now), "Today");
        assert_eq!(day_label(now - 86_400_000, now), "Yesterday");
        assert_eq!(day_key(now) - day_key(now - 86_400_000), 1);
        let earlier = day_label(now - 5 * 86_400_000, now);
        assert!(earlier.contains(','));
    }
}
