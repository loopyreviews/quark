//! `quark update`: update now, report, or set whether updates happen by themselves.

use quark_model::exit;
use serde_json::json;

use crate::Ctx;
use crate::cli::{OnOff, UpdateArgs};
use crate::error::Result;
use crate::output::Details;
use crate::update::{self, Auto, Done, Install, Running, Settings, Switches};

pub fn run(ctx: &Ctx, a: UpdateArgs) -> Result<i32> {
    if a.background {
        return Ok(update::run_background());
    }
    match a.auto {
        Some(setting) => set_auto(ctx, setting == OnOff::On),
        None if a.check => check(ctx),
        None => now(ctx),
    }
}

/// `quark update --check`: reads the feed and reports. Changes nothing but the record of the
/// last check.
fn check(ctx: &Ctx) -> Result<i32> {
    let running = Running::find()?;
    let auto = Auto::decide(
        Switches::from_env(),
        Settings::load(&update::dir()?),
        &running,
    );
    let feed = update::check(&update::feed_url())?;
    let current = update::current_version();
    let available = feed.version > current;
    let cannot = running.cannot_update();
    let v = json!({
        "current": current.to_string(),
        "latest": feed.version.to_string(),
        "available": available,
        "install": {
            "method": running.install.method(),
            "path": running.exe,
            "updates_itself": cannot.is_none(),
            "reason": cannot,
        },
        "auto": auto,
    });
    let color = ctx.out.color;
    ctx.out.emit(&v, |_| {
        let mut d = Details::new(color);
        d.add("current", current.to_string());
        d.add("latest", feed.version.to_string());
        d.add(
            "status",
            match (available, &cannot) {
                (false, _) => "up to date".to_string(),
                (true, None) => "an update is available: run quark update".to_string(),
                (true, Some(why)) => {
                    format!("an update is available, and quark update says how to get it ({why})")
                }
            },
        );
        d.add(
            "installed",
            format!("{}, at {}", running.install.words(), running.exe.display()),
        );
        d.add(
            "automatic",
            match &auto.reason {
                None => "on".to_string(),
                Some(why) => format!("off ({why})"),
            },
        );
        Ok(d.render())
    })?;
    Ok(exit::OK)
}

/// `quark update --auto on|off`: saves the setting and says what it means for this copy.
fn set_auto(ctx: &Ctx, on: bool) -> Result<i32> {
    // Before anything is saved, so that a failure here leaves the setting as it was.
    let running = Running::find()?;
    let settings = Settings { auto: on };
    settings.save(&update::dir()?)?;
    let auto = Auto::decide(Switches::from_env(), settings, &running);
    let v = json!({ "auto": auto });
    ctx.out.emit(&v, |_| {
        Ok(match (on, &auto.reason) {
            (false, _) => {
                "Automatic updates are off. quark update still updates when you ask.\n".to_string()
            }
            (true, None) => {
                "Automatic updates are on: quark checks once a day and updates itself.\n"
                    .to_string()
            }
            (true, Some(why)) => {
                format!("Automatic updates are on, but will not happen here: {why}.\n")
            }
        })
    })?;
    Ok(exit::OK)
}

/// `quark update`: installs the newest release if it is newer. Works whatever the switches
/// for automatic updates say: this is a person asking.
fn now(ctx: &Ctx) -> Result<i32> {
    let running = Running::find()?;
    let url = update::feed_url();
    let feed = update::check(&url)?;
    let current = update::current_version();
    if feed.version > current && running.cannot_update().is_none() {
        ctx.out.note(&match &running.install {
            Install::Homebrew { .. } => format!(
                "Updating quark {current} -> {} with Homebrew.",
                feed.version
            ),
            _ => format!(
                "Updating quark {current} -> {}: downloading the release.",
                feed.version
            ),
        });
    }
    let done = update::install(&running, &feed, &url, false);
    update::finish(&feed, &done);
    let done = done?;
    let v = match &done {
        Done::Current => json!({
            "updated": false,
            "current": current.to_string(),
            "previous": null,
            "latest": feed.version.to_string(),
        }),
        Done::Updated { from, to } => json!({
            "updated": true,
            "current": to.to_string(),
            "previous": from.to_string(),
            "latest": feed.version.to_string(),
        }),
    };
    ctx.out.emit(&v, |_| {
        Ok(match &done {
            Done::Updated { from, to } => format!("Updated quark {from} -> {to}.\n"),
            Done::Current if feed.version == current => {
                format!("quark {current} is the newest release. Nothing to update.\n")
            }
            Done::Current => format!(
                "This is quark {current}, which is newer than the newest release ({}). Nothing to update.\n",
                feed.version
            ),
        })
    })?;
    Ok(exit::OK)
}
