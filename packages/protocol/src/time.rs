//! Protocol timestamps: UTC, whole seconds, `YYYY-MM-DDTHH:MM:SSZ` only.
//!
//! The strict form keeps the token's canonical encoding exact (one string per
//! instant) and needs no date library. The calendar arithmetic is the standard
//! proleptic-Gregorian day count, written out here.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Earliest accepted instant: 1970-01-01T00:00:00Z.
const MIN_UNIX: i64 = 0;
/// Latest accepted instant: 9999-12-31T23:59:59Z.
const MAX_UNIX: i64 = 253_402_300_799;

/// Regular expression for the wire form, used in the JSON Schema.
pub const TIMESTAMP_PATTERN: &str = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$";

/// An instant in UTC with whole-second precision, years 1970 to 9999.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

/// Why a timestamp string or value was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampError(&'static str);

impl fmt::Display for TimestampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid timestamp: {}", self.0)
    }
}

impl std::error::Error for TimestampError {}

impl Timestamp {
    /// The earliest representable instant (the Unix epoch).
    pub const MIN: Timestamp = Timestamp(MIN_UNIX);
    /// The latest representable instant (9999-12-31T23:59:59Z).
    pub const MAX: Timestamp = Timestamp(MAX_UNIX);

    /// From Unix seconds; `None` outside 1970..=9999.
    pub fn from_unix_seconds(seconds: i64) -> Option<Self> {
        (MIN_UNIX..=MAX_UNIX)
            .contains(&seconds)
            .then_some(Timestamp(seconds))
    }

    /// Seconds since the Unix epoch.
    pub fn unix_seconds(self) -> i64 {
        self.0
    }

    /// This instant plus `seconds` (may be negative); `None` if out of range.
    pub fn checked_add_seconds(self, seconds: i64) -> Option<Self> {
        self.0
            .checked_add(seconds)
            .and_then(Self::from_unix_seconds)
    }

    /// `later − self` in seconds (negative when `later` is earlier).
    pub fn seconds_until(self, later: Timestamp) -> i64 {
        later.0 - self.0
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
    }
}

impl FromStr for Timestamp {
    type Err = TimestampError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let b = s.as_bytes();
        if b.len() != 20 {
            return Err(TimestampError("expected YYYY-MM-DDTHH:MM:SSZ"));
        }
        for (i, &c) in b.iter().enumerate() {
            let ok = match i {
                4 | 7 => c == b'-',
                10 => c == b'T',
                13 | 16 => c == b':',
                19 => c == b'Z',
                _ => c.is_ascii_digit(),
            };
            if !ok {
                return Err(TimestampError("expected YYYY-MM-DDTHH:MM:SSZ"));
            }
        }
        let num = |from: usize, to: usize| -> i64 {
            b[from..to]
                .iter()
                .fold(0, |acc, &c| acc * 10 + i64::from(c - b'0'))
        };
        let (year, month, day) = (num(0, 4), num(5, 7), num(8, 10));
        let (hour, minute, second) = (num(11, 13), num(14, 16), num(17, 19));
        if year < 1970 {
            return Err(TimestampError("year before 1970"));
        }
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return Err(TimestampError("no such date"));
        }
        if hour > 23 || minute > 59 || second > 59 {
            return Err(TimestampError("no such time of day"));
        }
        let seconds =
            days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
        Timestamp::from_unix_seconds(seconds).ok_or(TimestampError("out of range"))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days = self.0.div_euclid(86_400);
        let secs = self.0.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            secs / 3600,
            secs % 3600 / 60,
            secs % 60
        )
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Timestamp({self})")
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Timestamp {
    fn schema_name() -> Cow<'static, str> {
        "Timestamp".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "UTC instant, whole seconds, exactly YYYY-MM-DDTHH:MM:SSZ (years 1970-9999).",
            "type": "string",
            "pattern": TIMESTAMP_PATTERN,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_instants() {
        let cases = [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2026-12-02T15:31:00Z", 1_796_225_460),
            ("9999-12-31T23:59:59Z", MAX_UNIX),
        ];
        for (s, unix) in cases {
            let t: Timestamp = s.parse().unwrap();
            assert_eq!(t.unix_seconds(), unix, "{s}");
            assert_eq!(t.to_string(), s);
        }
    }

    #[test]
    fn other_forms_are_refused() {
        for s in [
            "2026-12-02T15:31:00.000Z",
            "2026-12-02T15:31:00+00:00",
            "2026-12-02t15:31:00z",
            "2026-12-02 15:31:00Z",
            "2026-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-12-00T00:00:00Z",
            "2026-12-02T24:00:00Z",
            "2026-12-02T23:60:00Z",
            "2026-12-02T23:59:60Z",
            "1969-12-31T23:59:59Z",
            "",
        ] {
            assert!(s.parse::<Timestamp>().is_err(), "{s} should be refused");
        }
    }

    #[test]
    fn range_bounds() {
        assert!(Timestamp::from_unix_seconds(-1).is_none());
        assert!(Timestamp::from_unix_seconds(MAX_UNIX + 1).is_none());
        assert_eq!(Timestamp::MAX.checked_add_seconds(1), None);
    }

    proptest! {
        #[test]
        fn display_parse_roundtrip(seconds in MIN_UNIX..=MAX_UNIX) {
            let t = Timestamp::from_unix_seconds(seconds).unwrap();
            let s = t.to_string();
            prop_assert!(regex_like_pattern(&s));
            prop_assert_eq!(s.parse::<Timestamp>().unwrap(), t);
        }
    }

    fn regex_like_pattern(s: &str) -> bool {
        s.len() == 20 && s.ends_with('Z') && s.as_bytes()[10] == b'T'
    }
}
