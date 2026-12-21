//! Compute units.
//!
//! A compute unit (CU) is the platform's one currency for capacity, usage and limits. A workload
//! has a rate in CU per hour, worked out from the resources it was admitted with; what it costs
//! is that rate times how long it held them. Nothing here looks at sampled usage: a job that
//! reserves four cores and idles still costs four cores.
//!
//! Limits are per calendar window: the ISO week (Monday 00:00 UTC) and the calendar month.

use std::fmt;

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::resources::Resources;

/// An amount of compute units, or a rate in units per hour. Serialized rounded to four places so
/// JSON never shows floating-point noise.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Cu(pub f64);

impl Cu {
    pub const ZERO: Cu = Cu(0.0);

    pub const fn value(self) -> f64 {
        self.0
    }

    /// To four decimal places. Never negative zero, which would print as `-0`.
    pub fn rounded(self) -> f64 {
        (self.0 * 10_000.0).round() / 10_000.0 + 0.0
    }
}

impl fmt::Display for Cu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.rounded();
        if v == v.trunc() {
            return write!(f, "{v:.0}");
        }
        // Two places, and four under a hundredth: a job that ran for half a minute used
        // something, and `0` would say that it used nothing.
        let text = if v.abs() < 0.01 {
            format!("{v:.4}")
        } else {
            format!("{v:.2}")
        };
        // 96.999 is "97.00" to two places: trim the dot with the zeros.
        write!(f, "{}", text.trim_end_matches('0').trim_end_matches('.'))
    }
}

impl Serialize for Cu {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.rounded())
    }
}

impl<'de> Deserialize<'de> for Cu {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = f64::deserialize(d)?;
        if v.is_finite() && v >= 0.0 {
            Ok(Cu(v))
        } else {
            Err(serde::de::Error::custom(
                "compute units must be a non-negative number",
            ))
        }
    }
}

impl std::ops::Add for Cu {
    type Output = Cu;
    fn add(self, rhs: Cu) -> Cu {
        Cu(self.0 + rhs.0)
    }
}

impl std::ops::AddAssign for Cu {
    fn add_assign(&mut self, rhs: Cu) {
        self.0 += rhs.0;
    }
}

impl std::iter::Sum for Cu {
    fn sum<I: Iterator<Item = Cu>>(iter: I) -> Cu {
        // The sum of no floats is negative zero, which a gauge would show as `-0`.
        Cu(iter.map(|c| c.0).sum::<f64>() + 0.0)
    }
}

/// How the dimensions of a request combine into one rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CuMode {
    /// Charge for the dominant dimension: the largest of the weighted CPU, memory and GPU shares.
    /// A job that takes half a node's memory costs half a node, however little CPU it asks for.
    #[default]
    Max,
    /// Charge for every dimension added together.
    Sum,
}

/// What one hour of each resource is worth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuWeights {
    /// Units per core-hour.
    pub cpu_core: f64,
    /// Units per GiB-hour.
    pub memory_gib: f64,
    /// Units per GPU-hour.
    pub gpu: f64,
    #[serde(default)]
    pub mode: CuMode,
}

impl Default for CuWeights {
    /// One unit is one core-hour, two GiB-hours or a tenth of a GPU-hour, whichever is largest.
    fn default() -> Self {
        CuWeights {
            cpu_core: 1.0,
            memory_gib: 0.5,
            gpu: 10.0,
            mode: CuMode::Max,
        }
    }
}

impl CuWeights {
    /// The rate, in units per hour, of holding `r`.
    pub fn rate(&self, r: &Resources) -> Cu {
        let cpu = r.cpu.cores() * self.cpu_core;
        let mem = r.memory.gib() * self.memory_gib;
        let gpu = f64::from(r.gpu) * self.gpu;
        Cu(match self.mode {
            CuMode::Max => cpu.max(mem).max(gpu),
            CuMode::Sum => cpu + mem + gpu,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        for (name, w) in [
            ("cpu_core", self.cpu_core),
            ("memory_gib", self.memory_gib),
            ("gpu", self.gpu),
        ] {
            if !w.is_finite() || w < 0.0 {
                return Err(format!(
                    "compute-unit weight {name} must be a non-negative number"
                ));
            }
        }
        if self.cpu_core == 0.0 && self.memory_gib == 0.0 && self.gpu == 0.0 {
            return Err("at least one compute-unit weight must be above zero".into());
        }
        Ok(())
    }
}

/// Units consumed by holding `rate` for `secs` seconds.
pub fn consumed(rate: Cu, secs: f64) -> Cu {
    Cu(rate.0 * secs.max(0.0) / 3600.0)
}

/// Which limit window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    Week,
    Month,
}

/// A half-open span of time, `[start, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Window {
    /// The window of `kind` that contains `at`.
    pub fn containing(kind: WindowKind, at: DateTime<Utc>) -> Window {
        match kind {
            WindowKind::Week => week_window(at),
            WindowKind::Month => month_window(at),
        }
    }

    pub fn contains(&self, at: DateTime<Utc>) -> bool {
        at >= self.start && at < self.end
    }

    /// Seconds of `[from, to)` that fall inside this window.
    pub fn overlap_secs(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> f64 {
        let start = from.max(self.start);
        let end = to.min(self.end);
        if end > start {
            (end - start).num_milliseconds() as f64 / 1000.0
        } else {
            0.0
        }
    }

    pub fn secs(&self) -> f64 {
        (self.end - self.start).num_milliseconds() as f64 / 1000.0
    }
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight exists"))
}

/// The ISO week containing `at`: Monday 00:00 UTC to the next Monday.
pub fn week_window(at: DateTime<Utc>) -> Window {
    let date = at.date_naive();
    let monday = date - Duration::days(i64::from(date.weekday().num_days_from_monday()));
    Window {
        start: midnight(monday),
        end: midnight(monday + Duration::days(7)),
    }
}

/// The calendar month containing `at`, in UTC.
pub fn month_window(at: DateTime<Utc>) -> Window {
    let date = at.date_naive();
    let first =
        NaiveDate::from_ymd_opt(date.year(), date.month(), 1).expect("the first of a month exists");
    let next = if date.month() == 12 {
        NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)
    }
    .expect("the first of the next month exists");
    Window {
        start: midnight(first),
        end: midnight(next),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Resources;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn the_sum_of_nothing_is_plain_zero() {
        let none: Cu = std::iter::empty().sum();
        assert!(none.0 == 0.0 && none.0.is_sign_positive());
        let some: Cu = [Cu(1.5), Cu(2.0)].into_iter().sum();
        assert_eq!(some, Cu(3.5));
    }

    #[test]
    fn default_rate_charges_the_dominant_dimension() {
        let w = CuWeights::default();
        assert_eq!(w.rate(&Resources::new(2000, 2048, 0)), Cu(2.0));
        assert_eq!(w.rate(&Resources::new(1000, 8192, 0)), Cu(4.0));
        assert_eq!(w.rate(&Resources::new(1000, 1024, 1)), Cu(10.0));
        assert_eq!(w.rate(&Resources::ZERO), Cu(0.0));
    }

    #[test]
    fn sum_mode_adds_dimensions() {
        let w = CuWeights {
            mode: CuMode::Sum,
            ..CuWeights::default()
        };
        assert_eq!(w.rate(&Resources::new(2000, 2048, 0)), Cu(3.0));
    }

    #[test]
    fn weights_validate() {
        assert!(CuWeights::default().validate().is_ok());
        assert!(
            CuWeights {
                cpu_core: -1.0,
                ..CuWeights::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CuWeights {
                cpu_core: f64::NAN,
                ..CuWeights::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CuWeights {
                cpu_core: 0.0,
                memory_gib: 0.0,
                gpu: 0.0,
                mode: CuMode::Max
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn consumption_is_rate_times_hours() {
        assert_eq!(consumed(Cu(4.0), 1800.0), Cu(2.0));
        assert_eq!(consumed(Cu(4.0), -5.0), Cu(0.0));
    }

    #[test]
    fn week_starts_on_monday_utc() {
        // 2026-12-20 is a Sunday.
        let w = week_window(at("2026-12-20T23:59:59Z"));
        assert_eq!(w.start, at("2026-12-14T00:00:00Z"));
        assert_eq!(w.end, at("2026-12-21T00:00:00Z"));
        let w = week_window(at("2026-12-21T00:00:00Z"));
        assert_eq!(w.start, at("2026-12-21T00:00:00Z"));
        assert!(w.contains(at("2026-12-27T23:59:59Z")));
        assert!(!w.contains(at("2026-12-28T00:00:00Z")));
    }

    #[test]
    fn month_rolls_over_the_year() {
        let w = month_window(at("2026-12-20T12:00:00Z"));
        assert_eq!(w.start, at("2026-12-01T00:00:00Z"));
        assert_eq!(w.end, at("2027-01-01T00:00:00Z"));
        let w = month_window(at("2028-02-29T12:00:00Z"));
        assert_eq!(w.end, at("2028-03-01T00:00:00Z"));
    }

    #[test]
    fn overlap_clips_to_the_window() {
        let w = week_window(at("2026-12-16T00:00:00Z"));
        assert_eq!(
            w.overlap_secs(at("2026-12-13T23:00:00Z"), at("2026-12-14T01:00:00Z")),
            3600.0
        );
        assert_eq!(
            w.overlap_secs(at("2026-12-20T23:00:00Z"), at("2026-12-21T05:00:00Z")),
            3600.0
        );
        assert_eq!(
            w.overlap_secs(at("2026-12-01T00:00:00Z"), at("2026-12-02T00:00:00Z")),
            0.0
        );
        assert_eq!(
            w.overlap_secs(at("2026-12-15T02:00:00Z"), at("2026-12-15T01:00:00Z")),
            0.0
        );
        assert_eq!(w.secs(), 7.0 * 86_400.0);
    }

    #[test]
    fn cu_serializes_without_float_noise() {
        assert_eq!(serde_json::to_string(&Cu(0.1 + 0.2)).unwrap(), "0.3");
        assert_eq!(serde_json::to_string(&Cu(12.0)).unwrap(), "12.0");
        assert!(serde_json::from_str::<Cu>("-1").is_err());
        assert_eq!(Cu(12.0).to_string(), "12");
        assert_eq!(Cu(2.5).to_string(), "2.5");
        assert_eq!(Cu(1.0 / 3.0).to_string(), "0.33");
        assert_eq!(Cu(96.999).to_string(), "97");
        assert_eq!(Cu(-0.00001).to_string(), "0");
        assert_eq!(serde_json::to_string(&Cu(-0.0)).unwrap(), "0.0");
    }

    #[test]
    fn a_small_amount_is_not_shown_as_nothing() {
        // 33 seconds at a quarter of a unit an hour.
        assert_eq!(Cu(0.25 * 33.0 / 3600.0).to_string(), "0.0023");
        assert_eq!(Cu(0.005).to_string(), "0.005");
        assert_eq!(Cu(0.0099).to_string(), "0.0099");
        // From a hundredth up, two places as before.
        assert_eq!(Cu(0.00996).to_string(), "0.01");
        assert_eq!(Cu(0.01).to_string(), "0.01");
        assert_eq!(Cu(0.0149).to_string(), "0.01");
        // Under the four places an amount is kept to there is nothing to show.
        assert_eq!(Cu(0.00004).to_string(), "0");
        assert_eq!(Cu::ZERO.to_string(), "0");
    }
}
