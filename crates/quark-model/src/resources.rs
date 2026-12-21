//! CPU, memory and GPU quantities.
//!
//! Quantities read like Kubernetes ones (`"500m"`, `2`, `"8Gi"`) and always serialize back to the
//! same canonical string, so a spec fetched from the API can be submitted again unchanged.

use std::fmt;
use std::str::FromStr;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// CPU in millicores. `Cpu(1500)` is one and a half cores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cpu(pub u32);

impl Cpu {
    pub const ZERO: Cpu = Cpu(0);

    pub const fn from_millis(millis: u32) -> Self {
        Cpu(millis)
    }

    pub const fn millis(self) -> u32 {
        self.0
    }

    pub fn cores(self) -> f64 {
        f64::from(self.0) / 1000.0
    }

    pub fn from_cores(cores: f64) -> Result<Self, QuantityError> {
        if !cores.is_finite() || cores < 0.0 {
            return Err(QuantityError::new(
                "cpu",
                cores.to_string(),
                "must be a non-negative number of cores",
            ));
        }
        let millis = (cores * 1000.0).round();
        if millis > f64::from(u32::MAX) {
            return Err(QuantityError::new("cpu", cores.to_string(), "is too large"));
        }
        Ok(Cpu(millis as u32))
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Cpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_multiple_of(1000) {
            write!(f, "{}", self.0 / 1000)
        } else {
            write!(f, "{}m", self.0)
        }
    }
}

impl FromStr for Cpu {
    type Err = QuantityError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let s = raw.trim();
        let bad = |why: &'static str| QuantityError::new("cpu", raw, why);
        if s.is_empty() {
            return Err(bad(
                "is empty; use cores like 2 or 0.5, or millicores like 500m",
            ));
        }
        if let Some(m) = s.strip_suffix('m') {
            let millis: u32 = m
                .parse()
                .map_err(|_| bad("is not a whole number of millicores, like 500m"))?;
            return Ok(Cpu(millis));
        }
        let cores: f64 = s
            .parse()
            .map_err(|_| bad("is not a number of cores (2, 0.5) or millicores (500m)"))?;
        Cpu::from_cores(cores)
    }
}

impl Serialize for Cpu {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Cpu {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Cpu;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cores as a number (2, 0.5) or a string (\"2\", \"500m\")")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Cpu, E> {
                v.parse().map_err(E::custom)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Cpu, E> {
                Cpu::from_cores(v as f64).map_err(E::custom)
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Cpu, E> {
                Cpu::from_cores(v as f64).map_err(E::custom)
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Cpu, E> {
                Cpu::from_cores(v).map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}

/// Memory in mebibytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Memory(pub u64);

impl Memory {
    pub const ZERO: Memory = Memory(0);

    pub const fn from_mib(mib: u64) -> Self {
        Memory(mib)
    }

    pub const fn from_gib(gib: u64) -> Self {
        Memory(gib * 1024)
    }

    pub const fn mib(self) -> u64 {
        self.0
    }

    pub fn gib(self) -> f64 {
        self.0 as f64 / 1024.0
    }

    pub const fn bytes(self) -> u64 {
        self.0 * 1024 * 1024
    }

    /// Rounds up, so a quantity never becomes zero by conversion.
    pub const fn from_bytes(bytes: u64) -> Self {
        Memory(bytes.div_ceil(1024 * 1024))
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 != 0 && self.0.is_multiple_of(1024) {
            write!(f, "{}Gi", self.0 / 1024)
        } else {
            write!(f, "{}Mi", self.0)
        }
    }
}

impl FromStr for Memory {
    type Err = QuantityError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let s = raw.trim();
        let bad = |why: &'static str| QuantityError::new("memory", raw, why);
        if s.is_empty() {
            return Err(bad("is empty; use a size like 512Mi or 8Gi"));
        }
        let split = s
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(s.len());
        let (number, suffix) = s.split_at(split);
        let value: f64 = number
            .parse()
            .map_err(|_| bad("is not a size like 512Mi or 8Gi"))?;
        if !value.is_finite() || value < 0.0 {
            return Err(bad("must not be negative"));
        }
        const KI: f64 = 1024.0;
        let bytes = match suffix.trim() {
            // A bare number is bytes, as in Kubernetes. It is almost always a mistake for a spec.
            "" => {
                if value > 0.0 && value < 1024.0 * 1024.0 {
                    return Err(bad(
                        "has no unit and would be read as bytes; write 8Gi or 512Mi",
                    ));
                }
                value
            }
            "Ki" => value * KI,
            "Mi" => value * KI * KI,
            "Gi" => value * KI * KI * KI,
            "Ti" => value * KI * KI * KI * KI,
            "k" | "K" => value * 1e3,
            "M" => value * 1e6,
            "G" => value * 1e9,
            "T" => value * 1e12,
            // Lenient spellings people type.
            "MiB" | "mib" | "mi" | "MB" | "mb" => value * KI * KI,
            "GiB" | "gib" | "gi" | "GB" | "gb" | "g" => value * KI * KI * KI,
            _ => return Err(bad("has an unknown unit; use Mi or Gi")),
        };
        if bytes > 1e18 {
            return Err(bad("is too large"));
        }
        Ok(Memory::from_bytes(bytes.ceil() as u64))
    }
}

impl Serialize for Memory {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Memory {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Memory;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a size string like \"512Mi\" or \"8Gi\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Memory, E> {
                v.parse().map_err(E::custom)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Memory, E> {
                v.to_string().parse().map_err(E::custom)
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Memory, E> {
                v.to_string().parse().map_err(E::custom)
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Memory, E> {
                v.to_string().parse().map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}

/// What one worker, replica or node has or asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    #[serde(default)]
    pub cpu: Cpu,
    #[serde(default)]
    pub memory: Memory,
    #[serde(default)]
    pub gpu: u32,
}

impl Resources {
    pub const ZERO: Resources = Resources {
        cpu: Cpu(0),
        memory: Memory(0),
        gpu: 0,
    };

    pub const fn new(cpu_millis: u32, memory_mib: u64, gpu: u32) -> Self {
        Resources {
            cpu: Cpu(cpu_millis),
            memory: Memory(memory_mib),
            gpu,
        }
    }

    pub const fn is_zero(&self) -> bool {
        self.cpu.0 == 0 && self.memory.0 == 0 && self.gpu == 0
    }

    /// True when `self` fits inside `available` in every dimension.
    pub const fn fits_in(&self, available: &Resources) -> bool {
        self.cpu.0 <= available.cpu.0
            && self.memory.0 <= available.memory.0
            && self.gpu <= available.gpu
    }

    #[must_use]
    pub const fn saturating_add(&self, other: &Resources) -> Resources {
        Resources {
            cpu: Cpu(self.cpu.0.saturating_add(other.cpu.0)),
            memory: Memory(self.memory.0.saturating_add(other.memory.0)),
            gpu: self.gpu.saturating_add(other.gpu),
        }
    }

    #[must_use]
    pub const fn saturating_sub(&self, other: &Resources) -> Resources {
        Resources {
            cpu: Cpu(self.cpu.0.saturating_sub(other.cpu.0)),
            memory: Memory(self.memory.0.saturating_sub(other.memory.0)),
            gpu: self.gpu.saturating_sub(other.gpu),
        }
    }

    /// `self` multiplied by a worker or replica count.
    #[must_use]
    pub const fn times(&self, n: u32) -> Resources {
        Resources {
            cpu: Cpu(self.cpu.0.saturating_mul(n)),
            memory: Memory(self.memory.0.saturating_mul(n as u64)),
            gpu: self.gpu.saturating_mul(n),
        }
    }
}

impl fmt::Display for Resources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} cpu, {}", self.cpu, self.memory)?;
        if self.gpu > 0 {
            write!(f, ", {} gpu", self.gpu)?;
        }
        Ok(())
    }
}

/// A duration in whole seconds. Reads `90`, `"90s"`, `"15m"`, `"2h"`, `"1d"` or `"1h30m"`; writes seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DurationSecs(pub u64);

impl DurationSecs {
    pub const fn secs(self) -> u64 {
        self.0
    }

    pub const fn from_mins(m: u64) -> Self {
        DurationSecs(m * 60)
    }

    pub const fn from_hours(h: u64) -> Self {
        DurationSecs(h * 3600)
    }

    pub fn hours(self) -> f64 {
        self.0 as f64 / 3600.0
    }
}

impl fmt::Display for DurationSecs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mut rest, mut wrote) = (self.0, false);
        for (unit, size) in [("d", 86_400), ("h", 3600), ("m", 60), ("s", 1)] {
            let n = rest / size;
            rest %= size;
            if n > 0 {
                write!(f, "{n}{unit}")?;
                wrote = true;
            }
        }
        if !wrote {
            f.write_str("0s")?;
        }
        Ok(())
    }
}

impl FromStr for DurationSecs {
    type Err = QuantityError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let s = raw.trim();
        let bad = |why: &'static str| QuantityError::new("duration", raw, why);
        if s.is_empty() {
            return Err(bad("is empty; use a duration like 30m, 2h or 1h30m"));
        }
        if let Ok(secs) = s.parse::<u64>() {
            return Ok(DurationSecs(secs));
        }
        let (mut total, mut digits, mut seen_unit) = (0u64, String::new(), false);
        for c in s.chars() {
            if c.is_ascii_digit() {
                digits.push(c);
                continue;
            }
            let size = match c {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                'd' => 86_400,
                'w' => 604_800,
                ' ' => continue,
                _ => return Err(bad("is not a duration like 30m, 2h or 1h30m")),
            };
            let n: u64 = digits
                .parse()
                .map_err(|_| bad("is not a duration like 30m, 2h or 1h30m"))?;
            total = n
                .checked_mul(size)
                .and_then(|v| total.checked_add(v))
                .ok_or_else(|| bad("is too long"))?;
            digits.clear();
            seen_unit = true;
        }
        if !digits.is_empty() || !seen_unit {
            return Err(bad("is not a duration like 30m, 2h or 1h30m"));
        }
        Ok(DurationSecs(total))
    }
}

impl Serialize for DurationSecs {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(self.0)
    }
}

impl<'de> Deserialize<'de> for DurationSecs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = DurationSecs;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("seconds as a number, or a duration string like \"30m\" or \"2h\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<DurationSecs, E> {
                v.parse().map_err(E::custom)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<DurationSecs, E> {
                Ok(DurationSecs(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<DurationSecs, E> {
                u64::try_from(v)
                    .map(DurationSecs)
                    .map_err(|_| E::custom("a duration must not be negative"))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<DurationSecs, E> {
                if v.is_finite() && v >= 0.0 {
                    Ok(DurationSecs(v.round() as u64))
                } else {
                    Err(E::custom(
                        "a duration must be a non-negative number of seconds",
                    ))
                }
            }
        }
        d.deserialize_any(V)
    }
}

/// A quantity that could not be read. The message names the field and says what to write instead.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind} \"{input}\" {reason}")]
pub struct QuantityError {
    pub kind: &'static str,
    pub input: String,
    pub reason: &'static str,
}

impl QuantityError {
    fn new(kind: &'static str, input: impl Into<String>, reason: &'static str) -> Self {
        QuantityError {
            kind,
            input: input.into(),
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_reads_cores_and_millicores() {
        assert_eq!("2".parse::<Cpu>().unwrap(), Cpu(2000));
        assert_eq!("0.5".parse::<Cpu>().unwrap(), Cpu(500));
        assert_eq!("250m".parse::<Cpu>().unwrap(), Cpu(250));
        assert_eq!(" 1.5 ".parse::<Cpu>().unwrap(), Cpu(1500));
        assert!("".parse::<Cpu>().is_err());
        assert!("two".parse::<Cpu>().is_err());
        assert!("-1".parse::<Cpu>().is_err());
        assert!("1.5m".parse::<Cpu>().is_err());
    }

    #[test]
    fn cpu_round_trips_through_json() {
        for (json, millis) in [
            ("2", 2000),
            ("0.25", 250),
            ("\"750m\"", 750),
            ("\"4\"", 4000),
        ] {
            let cpu: Cpu = serde_json::from_str(json).unwrap();
            assert_eq!(cpu, Cpu(millis), "{json}");
            let again: Cpu = serde_json::from_str(&serde_json::to_string(&cpu).unwrap()).unwrap();
            assert_eq!(again, cpu);
        }
        assert_eq!(serde_json::to_string(&Cpu(2000)).unwrap(), "\"2\"");
        assert_eq!(serde_json::to_string(&Cpu(1500)).unwrap(), "\"1500m\"");
    }

    #[test]
    fn memory_reads_units_and_refuses_bare_small_numbers() {
        assert_eq!("512Mi".parse::<Memory>().unwrap(), Memory(512));
        assert_eq!("8Gi".parse::<Memory>().unwrap(), Memory(8192));
        assert_eq!("1.5Gi".parse::<Memory>().unwrap(), Memory(1536));
        assert_eq!("2G".parse::<Memory>().unwrap(), Memory(1908));
        assert_eq!("8GB".parse::<Memory>().unwrap(), Memory(8192));
        assert_eq!("1048576".parse::<Memory>().unwrap(), Memory(1));
        let err = "8".parse::<Memory>().unwrap_err().to_string();
        assert!(err.contains("write 8Gi or 512Mi"), "{err}");
        assert!("8Zi".parse::<Memory>().is_err());
        assert!("".parse::<Memory>().is_err());
    }

    #[test]
    fn memory_round_trips_through_json() {
        assert_eq!(serde_json::to_string(&Memory(8192)).unwrap(), "\"8Gi\"");
        assert_eq!(serde_json::to_string(&Memory(1536)).unwrap(), "\"1536Mi\"");
        assert_eq!(serde_json::to_string(&Memory(0)).unwrap(), "\"0Mi\"");
        for m in [Memory(0), Memory(1), Memory(1536), Memory(8192)] {
            let again: Memory = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
            assert_eq!(again, m);
        }
    }

    #[test]
    fn resources_arithmetic() {
        let node = Resources::new(10_000, 16_384, 0);
        let job = Resources::new(2000, 4096, 0);
        assert!(job.fits_in(&node));
        assert!(!job.times(6).fits_in(&node));
        assert_eq!(
            node.saturating_sub(&job.times(2)),
            Resources::new(6000, 8192, 0)
        );
        assert_eq!(job.saturating_sub(&node), Resources::ZERO);
        assert_eq!(job.to_string(), "2 cpu, 4Gi");
    }

    #[test]
    fn resources_reject_unknown_fields() {
        let err = serde_json::from_str::<Resources>(r#"{"cpu": 1, "memroy": "1Gi"}"#).unwrap_err();
        assert!(err.to_string().contains("memroy"));
    }

    #[test]
    fn durations_read_and_write() {
        assert_eq!("90".parse::<DurationSecs>().unwrap(), DurationSecs(90));
        assert_eq!("15m".parse::<DurationSecs>().unwrap(), DurationSecs(900));
        assert_eq!("1h30m".parse::<DurationSecs>().unwrap(), DurationSecs(5400));
        assert_eq!("2d".parse::<DurationSecs>().unwrap(), DurationSecs(172_800));
        assert!("h".parse::<DurationSecs>().is_err());
        assert!("10x".parse::<DurationSecs>().is_err());
        assert!("1h30".parse::<DurationSecs>().is_err());
        assert_eq!(DurationSecs(5400).to_string(), "1h30m");
        assert_eq!(DurationSecs(0).to_string(), "0s");
        assert_eq!(serde_json::to_string(&DurationSecs(7200)).unwrap(), "7200");
        assert_eq!(
            serde_json::from_str::<DurationSecs>("\"2h\"").unwrap(),
            DurationSecs(7200)
        );
        assert_eq!(
            serde_json::from_str::<DurationSecs>("7200").unwrap(),
            DurationSecs(7200)
        );
    }
}
