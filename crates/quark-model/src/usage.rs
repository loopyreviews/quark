//! Compute-unit usage: what was consumed, what is set aside, and how that compares to the limits.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::cu::{Cu, Window, WindowKind};
use crate::resources::Resources;

/// One limit window of one user.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowUsage {
    pub kind: WindowKind,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// Units consumed inside the window.
    pub used: Cu,
    /// Units set aside for work that is running: its rate times what is left of its allowed runtime,
    /// counted only up to the end of the window.
    pub reserved: Cu,
    /// `null` is unlimited.
    pub limit: Option<Cu>,
    /// What can still be reserved: the limit minus used and reserved, never below zero. `null` when unlimited.
    pub remaining: Option<Cu>,
}

impl WindowUsage {
    pub fn new(
        kind: WindowKind,
        window: Window,
        used: Cu,
        reserved: Cu,
        limit: Option<Cu>,
    ) -> WindowUsage {
        let remaining = limit.map(|l| Cu((l.0 - used.0 - reserved.0).max(0.0)));
        WindowUsage {
            kind,
            start: window.start,
            end: window.end,
            used,
            reserved,
            limit,
            remaining,
        }
    }

    /// True when `extra` more units can be reserved without passing the limit. A small tolerance
    /// keeps rounding from refusing a request that exactly fits.
    pub fn can_reserve(&self, extra: Cu) -> bool {
        match self.limit {
            None => true,
            Some(limit) => self.used.0 + self.reserved.0 + extra.0 <= limit.0 + 1e-6,
        }
    }

    /// The same window with `extra` more units reserved.
    #[must_use]
    pub fn reserving(&self, extra: Cu) -> WindowUsage {
        WindowUsage::new(
            self.kind,
            Window {
                start: self.start,
                end: self.end,
            },
            self.used,
            self.reserved + extra,
            self.limit,
        )
    }

    /// How full the window is, 0 to 1 and above. `None` when unlimited.
    pub fn fraction(&self) -> Option<f64> {
        self.limit.map(|l| {
            if l.0 > 0.0 {
                (self.used.0 + self.reserved.0) / l.0
            } else {
                1.0
            }
        })
    }
}

/// Both windows of one user.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub week: WindowUsage,
    pub month: WindowUsage,
    /// Units per hour the user's running work holds right now.
    pub rate: Cu,
}

/// One user's line in the platform-wide usage view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserUsage {
    pub username: String,
    pub display_name: String,
    /// See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(flatten)]
    pub usage: UsageSummary,
    pub running_jobs: u32,
    pub queued_jobs: u32,
    pub services: u32,
}

/// One node's line in the platform-wide usage view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeUsage {
    pub node: String,
    /// Units consumed on the node this week.
    pub week: Cu,
    /// Units consumed on the node this month.
    pub month: Cu,
    /// Units per hour the node could deliver if all its schedulable room were used.
    pub capacity_rate: Cu,
    /// Units per hour held on it right now.
    pub rate: Cu,
}

/// The platform as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capacity {
    pub nodes: u32,
    pub nodes_ready: u32,
    /// Everything the ready, schedulable nodes offer to Quark workloads, after their reserves.
    pub schedulable: Resources,
    /// What Quark workloads hold.
    pub allocated: Resources,
    /// What is left.
    pub free: Resources,
    /// The largest single worker that could start right now.
    pub largest_free: Resources,
    /// Units per hour at full use.
    pub capacity_rate: Cu,
    /// Units per hour held right now.
    pub rate: Cu,
    pub running_jobs: u32,
    pub queued_jobs: u32,
    pub services: u32,
    /// Units consumed platform-wide this week.
    pub week_used: Cu,
    /// Units consumed platform-wide this month.
    pub month_used: Cu,
}

/// What a usage series is broken down by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageGroup {
    /// One series for everything.
    #[default]
    Total,
    User,
    Node,
    /// Jobs against services.
    Kind,
    /// One series per job or service, keyed by its id.
    Workload,
}

/// Units consumed per time bucket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSeries {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Seconds per bucket.
    pub step: u64,
    pub group: UsageGroup,
    pub series: Vec<UsageLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageLine {
    /// The username, node name, kind or workload id; `total` when not grouped.
    pub key: String,
    /// One value per bucket, oldest first: units consumed in that bucket.
    pub values: Vec<Cu>,
    pub total: Cu,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cu::week_window;

    #[test]
    fn usage_groups_keep_their_wire_names() {
        let names: Vec<String> = [
            UsageGroup::Total,
            UsageGroup::User,
            UsageGroup::Node,
            UsageGroup::Kind,
            UsageGroup::Workload,
        ]
        .iter()
        .map(|g| {
            serde_json::to_value(g)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
        assert_eq!(names, ["total", "user", "node", "kind", "workload"]);
        let parsed: UsageGroup = serde_json::from_str("\"workload\"").unwrap();
        assert_eq!(parsed, UsageGroup::Workload);
    }

    fn window(used: f64, reserved: f64, limit: Option<f64>) -> WindowUsage {
        let w = week_window(
            DateTime::parse_from_rfc3339("2026-12-16T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        WindowUsage::new(WindowKind::Week, w, Cu(used), Cu(reserved), limit.map(Cu))
    }

    #[test]
    fn remaining_is_limit_minus_used_and_reserved() {
        let w = window(100.0, 50.0, Some(500.0));
        assert_eq!(w.remaining, Some(Cu(350.0)));
        assert_eq!(w.fraction(), Some(0.3));
        assert_eq!(window(600.0, 0.0, Some(500.0)).remaining, Some(Cu(0.0)));
        assert_eq!(window(600.0, 0.0, None).remaining, None);
        assert_eq!(window(1.0, 0.0, Some(0.0)).fraction(), Some(1.0));
    }

    #[test]
    fn reserving_respects_the_limit_exactly() {
        let w = window(100.0, 50.0, Some(500.0));
        assert!(w.can_reserve(Cu(350.0)));
        assert!(!w.can_reserve(Cu(350.01)));
        assert!(window(0.0, 0.0, None).can_reserve(Cu(1e12)));
        let after = w.reserving(Cu(100.0));
        assert_eq!(after.reserved, Cu(150.0));
        assert_eq!(after.remaining, Some(Cu(250.0)));
    }
}
