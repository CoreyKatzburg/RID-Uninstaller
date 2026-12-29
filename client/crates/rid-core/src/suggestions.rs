//! What on this computer looks like it could go, and why: programs not opened in months, developer
//! tools and caches, leftovers, big folders nothing has touched, and things that start with Windows.
//!
//! Only a suggestion. Nothing here removes anything; the window shows the list, the user picks, and
//! each kind is then removed the same way as from its own page.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::developer_tools::is_developer_tool;
use crate::inventory::{App, Category};
use crate::orphans::{self, Orphan};
use crate::safety::Roots;
use crate::scan::Target;
use crate::{last_used, startup};

/// Not opened for this long counts as unused.
const UNUSED_DAYS: u64 = 180;
/// A folder or cache is worth pointing out from this size on.
const BIG_CACHE_KB: u64 = 100 * 1024;
const BIG_FOLDER_KB: u64 = 500 * 1024;

/// Pieces other programs need, which nobody opens by hand.
const SUPPORTING_SOFTWARE: [&str; 7] = ["redistributable", "runtime", "driver", "webview2", "framework", "sdk", "rid uninstaller"];

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    AppsAndGames,
    DeveloperTools,
    BigFoldersAndCaches,
    Leftovers,
    Startup,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Windows or Steam recorded when it was last opened, and that was long ago.
    NotOpened,
    /// Nothing was ever recorded. It may well be in use.
    NoUsageRecord,
    /// A cache its tool builds again when needed.
    Cache,
    /// Large, owned by no installed program, and unchanged for months.
    NotChanged,
    Leftover,
    /// Starts with Windows, and there is no recent record of the user opening it.
    StartsUnopened,
}

/// How a suggestion is removed.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Uninstall { app_id: String },
    Delete { target: Target },
    TurnOffStartup { source: startup::Source, name: String },
}

#[derive(Serialize, Clone, Debug)]
pub struct Suggestion {
    pub id: String,
    pub group: Group,
    pub name: String,
    pub why: Why,
    pub action: Action,
    pub size_kb: u64,
    /// Ticked at first. Only where there is evidence, never where the record is just missing.
    pub ticked: bool,
    /// Days since it was last opened, or for a folder since anything in it changed.
    pub idle_days: Option<u64>,
    pub installed_days: Option<u64>,
    /// Where it is, for the details panel.
    pub location: String,
    /// Why the whole-computer scan offered it, for leftovers and folders.
    pub leftover: Option<Orphan>,
}

/// What is known about use, as `last_used` reports it: times in seconds since 1970, by program id.
#[derive(Default)]
pub struct Usage {
    pub opened: HashMap<String, u64>,
    pub running: HashSet<String>,
}

fn days_between(earlier: u64, now: u64) -> u64 {
    now.saturating_sub(earlier) / 86_400
}

/// Whole days from the date `YYYY-MM-DD` to `now`.
fn days_since_date(date: &str, now: u64) -> Option<u64> {
    let mut parts = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The usual calendar-to-day-number conversion, counting years from March.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let day_number = era * 146_097 + day_of_era - 719_468;
    u64::try_from(now as i64 / 86_400 - day_number).ok()
}

fn is_supporting_software(app: &App) -> bool {
    let name = app.name.to_lowercase();
    matches!(app.category, Category::System | Category::Hidden) || SUPPORTING_SOFTWARE.iter().any(|word| name.contains(word))
}

fn program_suggestion(app: &App, usage: &Usage, now: u64) -> Option<Suggestion> {
    if is_supporting_software(app) || app.parent.is_some() || usage.running.contains(&app.id) {
        return None;
    }
    let installed_days = app.install_date.as_deref().and_then(|date| days_since_date(date, now));
    let idle_days = usage.opened.get(&app.id).map(|&when| days_between(when, now));
    let why = match idle_days {
        Some(days) if days >= UNUSED_DAYS => Why::NotOpened,
        Some(_) => return None,
        // Without a record, only something that has been around a long while is worth a look.
        None if installed_days.is_some_and(|days| days >= UNUSED_DAYS) => Why::NoUsageRecord,
        None => return None,
    };
    Some(Suggestion {
        id: format!("app:{}", app.id),
        group: if is_developer_tool(&app.id) { Group::DeveloperTools } else { Group::AppsAndGames },
        name: app.name.clone(),
        why,
        action: Action::Uninstall { app_id: app.id.clone() },
        size_kb: app.size_kb.unwrap_or(0),
        ticked: why == Why::NotOpened,
        idle_days,
        installed_days,
        location: app.install_location.clone(),
        leftover: None,
    })
}

fn leftover_suggestion(item: &Orphan, now: u64) -> Option<Suggestion> {
    let idle_days = item.last_modified.as_deref().and_then(|date| days_since_date(date, now));
    let is_folder = matches!(item.target, Target::Dir { .. });
    let (group, why) = if item.category == orphans::Category::DevCache {
        if item.size_kb < BIG_CACHE_KB {
            return None;
        }
        (Group::BigFoldersAndCaches, Why::Cache)
    } else if is_folder && item.size_kb >= BIG_FOLDER_KB && idle_days.is_some_and(|days| days >= UNUSED_DAYS) {
        (Group::BigFoldersAndCaches, Why::NotChanged)
    } else if item.certain {
        (Group::Leftovers, Why::Leftover)
    } else {
        return None;
    };
    let location = match &item.target {
        Target::Dir { path } | Target::File { path } => path.clone(),
        Target::RegKey { key } | Target::RegValue { key, .. } => key.clone(),
        Target::Service { name } => name.clone(),
        Target::Task { path } => path.clone(),
    };
    Some(Suggestion {
        id: format!("leftover:{}", item.id),
        group,
        name: item.label.clone(),
        why,
        action: Action::Delete { target: item.target.clone() },
        size_kb: item.size_kb,
        ticked: item.certain,
        idle_days,
        installed_days: None,
        location,
        leftover: Some(item.clone()),
    })
}

/// A startup entry whose program the user has not been seen to open lately.
fn startup_suggestion(item: &startup::Item, apps: &[App], usage: &Usage, now: u64) -> Option<Suggestion> {
    let exe = crate::safety::norm(std::path::Path::new(&item.exe))?;
    let enabled = matches!(item.status, startup::Status::Running | startup::Status::NotRunning);
    if !enabled || !item.can_disable || item.company.to_lowercase().contains("microsoft") {
        return None;
    }
    let owner = apps.iter().find(|app| {
        !app.install_location.is_empty()
            && crate::safety::norm(std::path::Path::new(&app.install_location)).is_some_and(|folder| crate::safety::within(&exe, &folder))
    });
    let idle_days = owner.and_then(|app| usage.opened.get(&app.id)).map(|&when| days_between(when, now));
    if idle_days.is_some_and(|days| days < UNUSED_DAYS) || owner.is_some_and(is_supporting_software) {
        return None;
    }
    Some(Suggestion {
        id: format!("startup:{:?}:{}", item.source, item.name),
        group: Group::Startup,
        name: item.title.clone(),
        why: Why::StartsUnopened,
        action: Action::TurnOffStartup { source: item.source, name: item.name.clone() },
        size_kb: 0,
        ticked: idle_days.is_some(),
        idle_days,
        installed_days: None,
        location: item.command.clone(),
        leftover: None,
    })
}

#[derive(Serialize, Clone, Debug)]
pub struct Report {
    pub items: Vec<Suggestion>,
    pub warnings: Vec<String>,
}

/// Reads this computer and lists what could go. Changes nothing.
pub fn collect(apps: &[App], roots: &Roots) -> Report {
    let usage = last_used::usage(apps, roots);
    let leftovers = orphans::scan(apps, roots);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or(0);
    Report { items: build(apps, &usage, &leftovers.items, &startup::list(roots), now), warnings: leftovers.warnings }
}

/// Everything worth suggesting, by group and then largest first. `now` is seconds since 1970.
pub fn build(apps: &[App], usage: &Usage, leftovers: &[Orphan], startups: &[startup::Item], now: u64) -> Vec<Suggestion> {
    let mut suggestions: Vec<Suggestion> = apps
        .iter()
        .filter_map(|app| program_suggestion(app, usage, now))
        .chain(leftovers.iter().filter_map(|item| leftover_suggestion(item, now)))
        .chain(startups.iter().filter_map(|item| startup_suggestion(item, apps, usage, now)))
        .collect();
    suggestions.sort_by(|first, second| {
        first.group.cmp(&second.group).then(second.ticked.cmp(&first.ticked)).then(second.size_kb.cmp(&first.size_kb))
    });
    suggestions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory;

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    fn app(id: &str, name: &str, installed_days_ago: u64) -> App {
        App { id: id.into(), name: name.into(), install_date: Some(inventory::date_from_unix(NOW - installed_days_ago * DAY)), ..App::default() }
    }

    #[test]
    fn only_long_unused_programs_are_ticked_and_missing_records_are_not() {
        let apps = [
            app("old", "Old Editor", 500),
            app("new", "Daily Editor", 500),
            app("unknown", "Quiet Tool", 500),
            app("fresh", "Just Installed", 5),
            app("runtime", "Some Runtime", 500),
            app("NPM:thing", "thing", 500),
        ];
        let usage = Usage {
            opened: HashMap::from([("old".to_string(), NOW - 300 * DAY), ("new".to_string(), NOW - 2 * DAY)]),
            running: HashSet::new(),
        };
        let found = build(&apps, &usage, &[], &[], NOW);
        let summary: Vec<(&str, Why, bool)> = found.iter().map(|item| (item.name.as_str(), item.why, item.ticked)).collect();
        assert_eq!(summary, [("Old Editor", Why::NotOpened, true), ("Quiet Tool", Why::NoUsageRecord, false), ("thing", Why::NoUsageRecord, false)]);
        assert_eq!(found[2].group, Group::DeveloperTools);
        assert_eq!(found[0].idle_days, Some(300));
    }

    #[test]
    fn a_running_program_is_in_use() {
        let usage = Usage { opened: HashMap::new(), running: HashSet::from(["app".to_string()]) };
        assert!(build(&[app("app", "Running Now", 500)], &usage, &[], &[], NOW).is_empty());
    }

    #[test]
    fn dates_turn_back_into_days() {
        assert_eq!(days_since_date(&inventory::date_from_unix(NOW - 40 * DAY), NOW), Some(40));
        assert_eq!(days_since_date(&inventory::date_from_unix(NOW), NOW), Some(0));
    }
}
