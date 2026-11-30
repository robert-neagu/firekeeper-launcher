//! Points in time.

use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// A point in time, always stored in UTC.
///
/// Serialized as an RFC 3339 string (`2026-11-30T18:00:00.123456789Z`). The
/// `time` crate is an implementation detail: it never appears in the public
/// API, so it can be swapped without breaking other crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(#[serde(with = "time::serde::rfc3339")] OffsetDateTime);

impl Timestamp {
    /// The current time.
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    /// Builds a timestamp from nanoseconds since the Unix epoch.
    ///
    /// Returns `None` if the value is outside the supported range.
    pub fn from_unix_nanos(nanos: i128) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp_nanos(nanos)
            .ok()
            .map(Self)
    }

    /// Nanoseconds since the Unix epoch.
    pub fn unix_nanos(&self) -> i128 {
        self.0.unix_timestamp_nanos()
    }
}

impl From<std::time::SystemTime> for Timestamp {
    fn from(value: std::time::SystemTime) -> Self {
        Self(OffsetDateTime::from(value).to_offset(time::UtcOffset::UTC))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.format(&Rfc3339) {
            Ok(text) => f.write_str(&text),
            Err(_) => write!(f, "{}", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_json_with_nanoseconds() {
        let ts = Timestamp::from_unix_nanos(1_796_000_000_123_456_789).unwrap();
        let json = serde_json::to_string(&ts).unwrap();
        assert!(json.ends_with("Z\""), "expected UTC, got {json}");
        let back: Timestamp = serde_json::from_str(&json).unwrap();
        assert_eq!(ts, back);
    }

    #[test]
    fn offsets_are_normalised_to_utc() {
        let parsed: Timestamp = serde_json::from_str("\"2026-11-30T19:00:00+01:00\"").unwrap();
        let utc: Timestamp = serde_json::from_str("\"2026-11-30T18:00:00Z\"").unwrap();
        assert_eq!(parsed.unix_nanos(), utc.unix_nanos());
    }

    #[test]
    fn converts_from_system_time() {
        let ts = Timestamp::from(std::time::UNIX_EPOCH);
        assert_eq!(ts.unix_nanos(), 0);
    }
}
