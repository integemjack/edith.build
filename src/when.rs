//! 本地时间的几种说法：会话列表按哪天分段、定时任务下次几点。

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};

fn local(at: i64) -> DateTime<Local> {
    Local.timestamp_opt(at, 0).single().unwrap_or_default()
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// 哪天（at：Unix 秒）
pub fn date(at: i64) -> NaiveDate {
    local(at).date_naive()
}

/// 会话列表按日子分的那组叫什么：「今天」「昨天」「11月8日」「2025年11月8日」
pub fn named(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        ..=0 => "今天".into(),
        1 => "昨天".into(),
        _ if day.year() == today.year() => day.format("%-m月%-d日").to_string(),
        _ => day.format("%Y年%-m月%-d日").to_string(),
    }
}

/// 多久前：「现在」「5 分钟」「2 小时」「昨天」「3 天」「2 周」。6 小时以内的过了零点也按小时说
pub fn since(at: i64, now: i64) -> String {
    let span = (now - at).max(0);
    let days = (date(now) - date(at)).num_days();
    match span {
        ..60 => "现在".into(),
        60..3600 => format!("{} 分钟", span / 60),
        _ if days <= 0 || span < 6 * 3600 => format!("{} 小时", span / 3600),
        _ => match days {
            1 => "昨天".into(),
            2 => "前天".into(),
            3..7 => format!("{days} 天"),
            7..30 => format!("{} 周", days / 7),
            30..365 => format!("{} 个月", days / 30),
            _ => format!("{} 年", days / 365),
        },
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

/// 「14:03」
pub fn hour(at: i64) -> String {
    local(at).format("%H:%M").to_string()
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
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!([22, 21, 20, 23].map(|d| named(day(d), today)), ["今天", "昨天", "12月20日", "今天"]);
        assert_eq!(named(NaiveDate::from_ymd_opt(2025, 1, 2).unwrap(), today), "2025年1月2日");
        // 昨晚 11 点到今天 1 点只隔两小时：分组在昨天，写着 2 小时
        let now = at(22, 1);
        assert_eq!((date(at(21, 23)), since(at(21, 23), now)), (day(21), "2 小时".into()));
        assert_eq!([0, 59, 60, 3599, 3600].map(|s| since(now - s, now)), ["现在", "现在", "1 分钟", "59 分钟", "1 小时"]);
        assert_eq!([(21, 9), (20, 23), (19, 9), (16, 9), (15, 9), (1, 9)].map(|(d, h)| since(at(d, h), now)), ["昨天", "前天", "3 天", "6 天", "1 周", "3 周"]);
        assert_eq!([60, 400, 800].map(|d| since(now - d * 86400, now)), ["2 个月", "1 年", "2 年"]);
        assert_eq!(since(at(23, 1), now), "现在", "那台的钟快一点");
        assert_eq!([(22, 9), (23, 21), (30, 8)].map(|(d, h)| clock(at(d, h), today)), ["今天 9:00", "明天 21:00", "12月30日 8:00"]);
        assert_eq!(clock(Local.with_ymd_and_hms(2027, 1, 2, 8, 5, 0).unwrap().timestamp(), today), "2027年1月2日 8:05");
    }
}
