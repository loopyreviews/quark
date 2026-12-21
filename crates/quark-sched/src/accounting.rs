use quark_model::{Cu, UsageSummary, Window, WindowKind, WindowUsage, cu::consumed};

use crate::{Owner, Snapshot, Time};

/// A ledger interval at the rate fixed when a pod was admitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interval {
    /// CU per hour.
    pub rate: Cu,
    /// Inclusive start.
    pub start: Time,
    /// Exclusive end, or open until the snapshot time.
    pub end: Option<Time>,
}

/// Usage through now, clipping each pod run independently to the requested window.
pub fn usage_in_window(intervals: &[Interval], window: Window, now: Time) -> Cu {
    intervals
        .iter()
        .map(|i| {
            consumed(
                i.rate,
                window.overlap_secs(i.start, i.end.unwrap_or(now).min(now)),
            )
        })
        .sum()
}

/// A commitment at a fixed rate, for any number of workers or replicas together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reservation {
    /// Total CU per hour.
    pub rate: Cu,
    /// Inclusive start of the remaining commitment.
    pub start: Time,
    /// Exclusive deadline or expiry. Persistent services reserve to each window's end.
    pub end: Option<Time>,
}

impl Reservation {
    /// Only the portion of the commitment charged to this window.
    pub fn in_window(self, window: Window) -> Cu {
        consumed(
            self.rate,
            window.overlap_secs(self.start, self.end.unwrap_or(window.end)),
        )
    }
}

/// One current window, or None when the owner is missing from the snapshot.
pub fn window_usage(owner: &str, kind: WindowKind, snapshot: &Snapshot) -> Option<WindowUsage> {
    let account = snapshot.owners.get(owner)?;
    let window = Window::containing(kind, snapshot.now);
    let used = usage_in_window(&account.ledger, window, snapshot.now);
    let reserved = snapshot
        .pods
        .iter()
        .filter(|p| p.owner == owner)
        .map(|p| {
            Reservation {
                rate: p.rate,
                start: snapshot.now,
                end: p.deadline,
            }
            .in_window(window)
        })
        .sum();
    Some(WindowUsage::new(
        kind,
        window,
        used,
        reserved,
        account.policy.cu_limit(kind),
    ))
}

/// Both current windows and the sum of admitted pod rates for one user.
pub fn usage_summary(owner: &str, snapshot: &Snapshot) -> Option<UsageSummary> {
    Some(UsageSummary {
        week: window_usage(owner, WindowKind::Week, snapshot)?,
        month: window_usage(owner, WindowKind::Month, snapshot)?,
        rate: snapshot
            .pods
            .iter()
            .filter(|p| p.owner == owner)
            .map(|p| p.rate)
            .sum(),
    })
}

/// During simulation a reservation turns into usage as time passes. Keeping the
/// original span counts both parts exactly once, even after the pod disappears.
pub(crate) struct Budget {
    initial: [WindowUsage; 2],
    spans: Vec<(String, Reservation)>,
}

impl Budget {
    pub fn new(name: &str, owner: &Owner, snapshot: &Snapshot) -> Self {
        let initial = [WindowKind::Week, WindowKind::Month].map(|kind| {
            let w = Window::containing(kind, snapshot.now);
            WindowUsage::new(
                kind,
                w,
                usage_in_window(&owner.ledger, w, snapshot.now),
                Cu::ZERO,
                owner.policy.cu_limit(kind),
            )
        });
        let spans = snapshot
            .pods
            .iter()
            .filter(|p| p.owner == name)
            .map(|p| {
                (
                    p.id.clone(),
                    Reservation {
                        start: snapshot.now,
                        end: p.deadline,
                        rate: p.rate,
                    },
                )
            })
            .collect();
        Self { initial, spans }
    }

    pub fn add(&mut self, id: &str, span: Reservation) {
        self.spans.push((id.to_owned(), span));
    }

    pub fn stop(&mut self, id: &str, now: Time) {
        for (key, span) in &mut self.spans {
            if key == id && span.end.is_none_or(|end| end > now) {
                span.end = Some(now);
            }
        }
    }

    fn window(&self, base: WindowUsage, at: Time) -> WindowUsage {
        let w = Window::containing(base.kind, at);
        let used = if w.start == base.start {
            base.used
        } else {
            Cu::ZERO
        };
        let held = self.spans.iter().map(|(_, r)| r.in_window(w)).sum();
        WindowUsage::new(base.kind, w, used, held, base.limit)
    }

    /// Current windows after the hypothetical start, for the estimate response.
    pub fn quote(&self, request: Reservation) -> [WindowUsage; 2] {
        self.initial.map(|base| {
            let w = Window {
                start: base.start,
                end: base.end,
            };
            self.window(base, base.start)
                .reserving(request.in_window(w))
        })
    }

    /// Check every affected calendar window. A persistent *new* service is
    /// admitted through the current boundaries and checked again on renewal.
    pub fn check(
        &self,
        request: Reservation,
        extra: Option<Reservation>,
    ) -> Result<(), WindowUsage> {
        for base in self.initial {
            if base.limit.is_none() {
                continue;
            }
            let mut at = request.start;
            loop {
                let usage = self.window(base, at);
                let w = Window {
                    start: usage.start,
                    end: usage.end,
                };
                let cost = request.in_window(w) + extra.map_or(Cu::ZERO, |r| r.in_window(w));
                if !usage.can_reserve(cost) {
                    return Err(usage);
                }
                if request.end.is_none_or(|end| end <= w.end) {
                    break;
                }
                // All existing spans start by request.start. Their aggregate rate
                // can only decrease from here. A full week or 31-day month therefore
                // dominates every later window, even for very long runtimes.
                if w.start >= request.start
                    && (base.kind == WindowKind::Week || w.secs() == 31.0 * 86400.0)
                {
                    break;
                }
                at = w.end;
            }
        }
        Ok(())
    }
}

pub(crate) fn quota_message(w: WindowUsage) -> String {
    let label = match w.kind {
        WindowKind::Week => "weekly",
        WindowKind::Month => "monthly",
    };
    format!(
        "This reservation would exceed the {label} compute-unit limit for the window ending {}. Reduce the runtime or resources, or wait for more quota.",
        w.end
    )
}
