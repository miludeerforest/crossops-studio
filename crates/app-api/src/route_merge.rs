use app_api::parcelos::Event;
use chrono::{NaiveDate, NaiveDateTime};
use std::collections::HashSet;

fn timestamp(time: &str) -> Option<NaiveDateTime> {
    let s = time.trim().replace(['.', '/'], "-");
    NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M").ok())
        .or_else(|| {
            NaiveDate::parse_from_str(&s, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })
}
// Keep existing entries byte-for-byte as JSON values. Only append unseen (timestamp, text) pairs.
pub fn merge(
    mut history: Vec<serde_json::Value>,
    incoming: Vec<Event>,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let mut seen = HashSet::new();
    for row in &history {
        if let (Some(time), Some(info)) = (
            row["time"].as_str().and_then(timestamp),
            row["info"].as_str(),
        ) {
            seen.insert((time, info.trim().to_owned()));
        }
    }
    anyhow::ensure!(!incoming.is_empty(), "empty history");
    for event in incoming {
        let t = timestamp(&event.time).ok_or_else(|| anyhow::anyhow!("invalid date"))?;
        anyhow::ensure!(!event.info.trim().is_empty(), "missing event");
        if seen.insert((t, event.info.trim().to_owned())) {
            history.push(serde_json::to_value(event)?);
        }
    }
    history.sort_by_cached_key(|row| std::cmp::Reverse(row["time"].as_str().and_then(timestamp)));
    Ok(history)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn incremental_not_destructive() {
        let old = json!({"time":"2026-01-01 09:30:00","info":"到港","legacy":1});
        let v = merge(
            vec![old.clone()],
            vec![
                Event {
                    time: "2026/01/01 09:30".into(),
                    info: "到港".into(),
                },
                Event {
                    time: "2026-01-01 09:30".into(),
                    info: "放行".into(),
                },
                Event {
                    time: "2026-02-01".into(),
                    info: "已签收".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[1], old);
        assert_eq!(v[0]["info"], "已签收");
        assert!(merge(
            v,
            vec![Event {
                time: "2026-02-30".into(),
                info: "无效".into()
            }]
        )
        .is_err());
    }
}
