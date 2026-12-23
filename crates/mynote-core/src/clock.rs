//! The on-disk and network formats use UTC milliseconds. Calendar days are local.
use jiff::{
    Timestamp,
    civil::DateTime,
    tz::{AmbiguousOffset, TimeZone},
};

pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

pub fn local_now() -> DateTime {
    TimeZone::system().to_datetime(Timestamp::now())
}

pub fn local_at(ms: i64) -> Option<DateTime> {
    Some(TimeZone::system().to_datetime(Timestamp::from_millisecond(ms).ok()?))
}

// Match the existing backup and daily-note rules in a daylight saving transition.
// Ambiguous times select the earlier instant. Missing times need caller-specific fallbacks.
pub(crate) fn resolve_local(zone: &TimeZone, dt: DateTime) -> Option<Timestamp> {
    let candidate = zone.to_ambiguous_timestamp(dt);
    if matches!(candidate.offset(), AmbiguousOffset::Gap { .. }) {
        return None;
    }
    candidate.earlier().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_times_keep_the_earlier_fold_and_reject_the_spring_gap() {
        let ny = TimeZone::get("America/New_York").unwrap();
        assert_eq!(
            resolve_local(&ny, "2026-11-01T01:30:00".parse().unwrap())
                .unwrap()
                .to_string(),
            "2026-11-01T05:30:00Z"
        );
        assert!(resolve_local(&ny, "2026-03-08T02:30:00".parse().unwrap()).is_none());
        assert!(local_at(i64::MAX).is_none());
    }
}
