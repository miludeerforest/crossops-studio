//! Beijing daily tracking slots and settings normalization.
use chrono::{DateTime, Duration, FixedOffset, Timelike, Utc};

fn parse_time(value: &str) -> Option<(u32, u32)> {
    let (hour, minute) = value.split_once(':')?;
    let hour = hour.parse().ok()?;
    let minute = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// Parse the existing settings field as one or more Beijing time slots.
pub fn parse_daily_times(value: &str) -> Option<Vec<(u32, u32)>> {
    let mut times = value
        .split([',', '，'])
        .map(|time| parse_time(time.trim()))
        .collect::<Option<Vec<_>>>()?;
    times.sort_unstable();
    times.dedup();
    Some(times)
}

// Preserve the existing current-day catch-up policy; missed prior days are not replayed.
pub fn next_daily_slot(
    schedule: &str,
    now: &DateTime<FixedOffset>,
    last_run: &str,
) -> Option<String> {
    let today = now.format("%Y-%m-%d");
    parse_daily_times(schedule)?
        .into_iter()
        .filter(|time| *time <= (now.hour(), now.minute()))
        .map(|(hour, minute)| format!("{today}T{hour:02}:{minute:02}"))
        .find(|slot| slot.as_str() > last_run)
}

pub fn normalize_daily_times(value: &str) -> Option<String> {
    Some(
        parse_daily_times(value)?
            .into_iter()
            .map(|(hour, minute)| format!("{hour:02}:{minute:02}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

// BI remains once per Beijing day, 30 minutes after a tracking slot completes.
pub fn daily_analysis_due(
    last_run: &str,
    last_analysis: &str,
    completed_at: &str,
    now: &DateTime<FixedOffset>,
) -> bool {
    let today = now.format("%Y-%m-%d").to_string();
    (last_run == today || last_run.starts_with(&format!("{today}T")))
        && last_analysis != today
        && DateTime::parse_from_rfc3339(completed_at)
            .map(|completed| {
                now.with_timezone(&Utc)
                    .signed_duration_since(completed.with_timezone(&Utc))
                    >= Duration::minutes(30)
            })
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_daily_time() {
        assert_eq!(parse_time("08:30"), Some((8, 30)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("bad"), None);
    }

    #[test]
    fn parses_multiple_daily_times() {
        assert_eq!(
            parse_daily_times("10:00,18:00"),
            Some(vec![(10, 0), (18, 0)])
        );
        assert_eq!(
            parse_daily_times("18:00， 10:00,10:00"),
            Some(vec![(10, 0), (18, 0)])
        );
        assert_eq!(parse_daily_times("09:30"), Some(vec![(9, 30)]));
        for invalid in ["", "10:00,", "10:00,24:00", "bad"] {
            assert_eq!(parse_daily_times(invalid), None);
        }
    }

    #[test]
    fn daily_slots_run_twice_in_beijing_and_resume_without_repeating() {
        let china = FixedOffset::east_opt(8 * 3600).unwrap();
        let due = |utc: &str, last: &str| {
            let now = DateTime::parse_from_rfc3339(utc)
                .unwrap()
                .with_timezone(&china);
            next_daily_slot("10:00,18:00", &now, last)
        };
        let morning = "2026-10-08T10:00";
        let evening = "2026-10-08T18:00";
        assert_eq!(due("2026-10-08T01:59:59Z", ""), None);
        assert_eq!(due("2026-10-08T02:00:00Z", ""), Some(morning.into()));
        assert_eq!(due("2026-10-08T02:00:30Z", morning), None);
        assert_eq!(due("2026-10-08T09:59:59Z", morning), None);
        assert_eq!(due("2026-10-08T10:00:00Z", morning), Some(evening.into()));
        assert_eq!(due("2026-10-08T10:00:30Z", evening), None);
        // Restarting after both slots were missed drains them in chronological order.
        assert_eq!(due("2026-10-08T11:00:00Z", ""), Some(morning.into()));
        assert_eq!(
            due("2026-10-09T02:00:00Z", evening),
            Some("2026-10-09T10:00".into())
        );
        // A legacy date-only receipt must not suppress both new slots.
        assert_eq!(
            due("2026-10-08T10:00:00Z", "2026-10-08"),
            Some(morning.into())
        );
    }

    #[test]
    fn normalizes_settings_for_storage() {
        assert_eq!(
            normalize_daily_times("18:00，10:00,10:00"),
            Some("10:00,18:00".into())
        );
        assert_eq!(normalize_daily_times("10:00,bad"), None);
    }

    #[test]
    fn bi_analysis_stays_once_daily_after_a_completed_slot() {
        let now = DateTime::parse_from_rfc3339("2026-10-08T10:30:00+08:00").unwrap();
        assert!(daily_analysis_due(
            "2026-10-08T10:00",
            "",
            "2026-10-08T10:00:00+08:00",
            &now
        ));
        assert!(!daily_analysis_due(
            "2026-10-08T10:00",
            "",
            "2026-10-08T10:01:00+08:00",
            &now
        ));
        let evening = DateTime::parse_from_rfc3339("2026-10-08T18:30:00+08:00").unwrap();
        assert!(!daily_analysis_due(
            "2026-10-08T18:00",
            "2026-10-08",
            "2026-10-08T18:00:00+08:00",
            &evening
        ));
        assert!(daily_analysis_due(
            "2026-10-08T18:00",
            "",
            "2026-10-08T18:00:00+08:00",
            &evening
        ));
    }
}
