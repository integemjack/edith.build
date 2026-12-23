//! 本地时间的几种说法：会话列表按哪天分段、定时任务下次几点。

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};

fn local(at: i64) -> DateTime<Local> {
    Local.timestamp_opt(at, 0).single().unwrap_or_default()
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// 会话最后动过的那天（at：Unix 秒）归哪一段
pub fn section(at: i64, today: NaiveDate) -> &'static str {
    match (today - local(at).date_naive()).num_days() {
        ..=0 => "今天",
        1 => "昨天",
        2..=6 => "近 7 天",
        _ => "更早",
    }
}

/// 「明天 9:00」「12月24日 9:00」
pub fn clock(at: i64, today: NaiveDate) -> String {
    let t = local(at);
    let day = match (t.date_naive() - today).num_days() {
        -1 => "昨天 ".into(),
        0 => "今天 ".into(),
        1 => "明天 ".into(),
        _ if t.year() == today.year() => t.format("%-m月%-d日 ").to_string(),
        _ => t.format("%Y年%-m月%-d日 ").to_string(),
    };
    day + &t.format("%-H:%M").to_string()
}

/// RFC 3339 的一刻在这台的哪天：「2026-12-23」；读不懂是空的
pub fn day(at: &str) -> String {
    DateTime::parse_from_rfc3339(at).map(|t| t.with_timezone(&Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_local_days_not_24_hours() {
        let at = |d: u32, h: u32| Local.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap().timestamp();
        let today = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        // 昨晚 11 点到今天 1 点只隔两小时，也是昨天
        assert_eq!([(22, 1), (21, 23), (20, 9), (16, 9), (15, 9)].map(|(d, h)| section(at(d, h), today)), ["今天", "昨天", "近 7 天", "近 7 天", "更早"]);
        assert_eq!(section(at(23, 1), today), "今天", "那台的钟快一点");
        assert_eq!([(22, 9), (23, 21), (30, 8)].map(|(d, h)| clock(at(d, h), today)), ["今天 9:00", "明天 21:00", "12月30日 8:00"]);
        assert_eq!(clock(Local.with_ymd_and_hms(2027, 1, 2, 8, 5, 0).unwrap().timestamp(), today), "2027年1月2日 8:05");
    }
}
