//! ISO 8601 durations, parsed when the policy loads rather than when a request arrives.
//!
//! Two things go wrong when a duration stays a string until it is needed. The first is that a
//! typo becomes a runtime surprise: the parse fails on the request path, the failure degrades to
//! zero, and the policy quietly enforces a window of no width: no error, no log line, just empty
//! results. The second is that a duration expressed in calendar units cannot be compared with one
//! expressed in fixed units, because a month is not a number of seconds. Both are refused here,
//! at load, where the file and the line are still known.

use crate::error::ValueError;
use derive_more::Display;
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU64, time::Duration};
use tempora::{
    Unit,
    iso,
    utc_without_leap_seconds::{self, LengthError},
};
use thiserror::Error;

/// A duration written in ISO 8601 and usable as a fixed number of seconds.
///
/// Accepts `PnW`, and `PnDTnHnMnS` with any component omitted. Years and months are refused: they
/// are the two units whose length depends on when they start, so a policy that compares against
/// one is comparing against a different amount of time depending on the request.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Display)]
#[display("{written}")]
#[serde(try_from = "String", into = "String")]
pub struct IsoDuration {
    written: String,
    seconds: NonZeroU64,
}

impl IsoDuration {
    /// Parses an ISO 8601 duration.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::Duration`] if the value is not an ISO 8601 duration, uses a calendar
    /// unit, or is zero.
    pub fn parse(value: impl Into<String>) -> Result<Self, ValueError> {
        let written = value.into();
        let seconds = match seconds_of(&written) {
            Ok(seconds) => seconds,
            Err(reason) => return Err(ValueError::Duration { value: written, reason }),
        };

        Ok(Self { written, seconds })
    }

    /// The duration in seconds.
    #[must_use]
    pub const fn as_secs(&self) -> u64 {
        self.seconds.get()
    }

    /// The duration in seconds, which is never zero: a zero duration does not parse.
    #[must_use]
    pub const fn as_nonzero_secs(&self) -> NonZeroU64 {
        self.seconds
    }

    /// The duration as a [`Duration`].
    #[must_use]
    pub const fn as_duration(&self) -> Duration {
        Duration::from_secs(self.seconds.get())
    }

    /// The duration as the policy wrote it.
    ///
    /// A request rewritten to the policy minimum should carry the operator's own spelling, not a
    /// normalised one, so the two can be matched up by eye.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.written
    }
}

impl TryFrom<String> for IsoDuration {
    type Error = ValueError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<IsoDuration> for String {
    fn from(duration: IsoDuration) -> Self {
        duration.written
    }
}

/// Why a written duration cannot be a policy duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DurationError {
    /// Not an ISO 8601 duration in the format with designators, or a number in it too large to
    /// hold. The syntax error names the byte where reading stopped and what could have followed.
    #[error(transparent)]
    Unreadable(#[from] iso::ParseError),
    /// A component has a fraction.
    #[error("fractional components are not supported")]
    Fractional,
    /// Years or months, which have no fixed length.
    #[error("years and months are not a fixed length; use days, hours, minutes or seconds")]
    Calendar,
    /// Zero.
    ///
    /// A zero minimum period and no minimum period are two ways of writing the same thing, and
    /// only one of them looks like a restriction. Refusing the one that looks like a restriction
    /// leaves no way to write a policy that reads as enforcement and enforces nothing.
    #[error("it is zero; omit the setting instead")]
    Zero,
    /// Longer than a [`Duration`] holds.
    #[error("it is too long to represent")]
    TooLong,
}

/// Parses an ISO 8601 duration into seconds, or says why it cannot.
///
/// The reading is ISO 8601-1's format with designators and nothing else: capital designators, no
/// sign, weeks alone, no alternative format and no trailing text.
fn seconds_of(source: &str) -> Result<NonZeroU64, DurationError> {
    let duration: iso::Duration = source.parse()?;

    // A fraction is read exactly, but a policy duration is a whole number of seconds, and
    // refusing every fraction keeps that rule one a policy author can see at a glance.
    if Unit::ALL.into_iter().any(|unit| !duration.get(unit).is_integer()) {
        return Err(DurationError::Fractional);
    }

    // Weeks and days are 7 and 1 times 86,400 seconds here, which is what a window measured from
    // the moment of a request means by them: no calendar is involved. Years and months parse in
    // ISO 8601 and are not a fixed number of seconds, so a minimum written in one is a different
    // minimum in February.
    let length = match utc_without_leap_seconds::length(duration) {
        Ok(length) => length,
        Err(LengthError::CalendarMonths) => return Err(DurationError::Calendar),
        // Past `Duration::MAX`. The other refusals cannot reach here: fractions are refused above,
        // and an ISO 8601 duration has no sign.
        Err(_) => return Err(DurationError::TooLong),
    };

    // Fractions are refused above, so the length is a whole number of seconds.
    NonZeroU64::new(length.as_secs()).ok_or(DurationError::Zero)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn secs(source: &str) -> u64 {
        IsoDuration::parse(source)
            .unwrap_or_else(|error| panic!("{source} should parse: {error}"))
            .as_secs()
    }

    #[test]
    fn the_fixed_units_all_parse() {
        assert_eq!(secs("PT1H"), 3600);
        assert_eq!(secs("PT30M"), 1800);
        assert_eq!(secs("PT45S"), 45);
        assert_eq!(secs("P1D"), 86_400);
        assert_eq!(secs("P2W"), 1_209_600);
    }

    #[test]
    fn components_combine() {
        assert_eq!(secs("P1DT2H30M15S"), 86_400 + 7200 + 1800 + 15);
        assert_eq!(secs("PT1H30M"), 5400);
    }

    #[test]
    fn m_means_months_before_the_t_and_minutes_after_it() {
        // The single most confusable pair in the format. `P1M` is a month and is refused; `PT1M`
        // is a minute and is not.
        assert_eq!(secs("PT1M"), 60);
        assert!(IsoDuration::parse("P1M").is_err());
    }

    #[test]
    fn calendar_units_are_refused_rather_than_approximated() {
        // Treating a year as 365 days would make a policy's minimum period silently wrong in a
        // leap year, and a month is worse: four possible lengths.
        for calendar in ["P1Y", "P1M", "P1Y6M"] {
            let refused = IsoDuration::parse(calendar);

            assert!(refused.is_err(), "{calendar} must be refused, got {refused:?}");
        }
    }

    #[test]
    fn a_zero_duration_is_refused() {
        // The failure mode: a restriction that is present, looks enforced, and allows everything.
        for zero in ["PT0S", "P0D", "PT0H0M0S"] {
            assert!(IsoDuration::parse(zero).is_err(), "{zero} must be refused");
        }
    }

    #[test]
    fn a_malformed_duration_fails_at_load_rather_than_becoming_zero() {
        // Read on the request path and degraded to zero seconds, each of these would produce a
        // window of no width with no error anywhere.
        for malformed in [
            "",
            "1H",
            "PT",
            "P",
            "PTH",
            "P1",
            "PT1.5H",
            "PT1,5H",
            "24 hours",
            "1 hour",
            "PT1X",
            "pt1h",
            "P1d",
            "-PT1H",
            "+PT1H",
            "P1W2D",
            "P0001-02-03T04:05:06",
            "PT1H junk",
        ] {
            assert!(IsoDuration::parse(malformed).is_err(), "{malformed:?} must be refused");
        }
    }

    #[test]
    fn the_operators_own_spelling_survives() {
        // A request rewritten to the policy minimum carries this back to the caller, so it should
        // read the way the policy reads.
        let duration = IsoDuration::parse("PT1H").unwrap();

        assert_eq!(duration.as_str(), "PT1H");
        assert_eq!(duration.to_string(), "PT1H");
    }

    #[test]
    fn durations_compare_by_length() {
        assert!(IsoDuration::parse("PT1H").unwrap().as_secs() > IsoDuration::parse("PT59M").unwrap().as_secs());
    }

    #[test]
    fn a_calendar_unit_is_refused_for_being_a_calendar_unit() {
        // Each of these has to meet the refusal that names the reason, not a later one that happens
        // to fail for another: a year alone or a month alone is as variable as both together.
        for calendar in ["P1Y", "P1M", "P1Y6M", "P1YT1H"] {
            let refused = IsoDuration::parse(calendar).unwrap_err().to_string();

            assert!(refused.contains("not a fixed length"), "{calendar}: {refused}");
        }
    }

    #[test]
    fn a_malformed_duration_says_where_reading_stopped() {
        assert_eq!(
            IsoDuration::parse("PT1H junk").unwrap_err().to_string(),
            "'PT1H junk' is not a usable duration: not an ISO 8601 duration: expected a digit or the end of the duration at position 4"
        );
    }

    #[test]
    fn a_fraction_is_refused_even_when_it_makes_whole_seconds() {
        for fractional in ["PT1.5H", "PT0,5M", "P1.5D", "PT0.5S"] {
            assert_eq!(
                IsoDuration::parse(fractional),
                Err(ValueError::Duration {
                    value: fractional.to_owned(),
                    reason: DurationError::Fractional
                }),
                "{fractional}"
            );
        }
    }

    #[test]
    fn a_duration_longer_than_a_duration_holds_is_refused() {
        assert_eq!(
            IsoDuration::parse("PT99999999999999999999S").map_err(|error| error.to_string()),
            Err("'PT99999999999999999999S' is not a usable duration: it is too long to represent".to_owned())
        );
    }

    #[test]
    fn a_duration_is_written_back_in_the_operators_spelling() {
        assert_eq!(String::from(IsoDuration::parse("P1DT2H").unwrap()), "P1DT2H");
    }
}
