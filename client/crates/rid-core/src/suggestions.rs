//! What on this computer looks like it could go, and why: programs not opened in months, developer
//! tools and caches, leftovers, big folders nothing has touched, and things that start with Windows.
//!
//! Only a suggestion. Nothing here removes anything; the window shows the list, the user picks, and
//! each kind is then removed the same way as from its own page.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::about::About;
use crate::developer_tools::is_developer_tool;
use crate::inventory::{App, Category};
use crate::orphans::{self, Orphan};
use crate::safety::Roots;
use crate::scan::Target;
use crate::{last_used, startup, sweep};

/// Not opened for this long counts as unused.
const UNUSED_DAYS: u64 = 180;

/// Pieces other programs need, which nobody opens by hand.
const SUPPORTING_SOFTWARE: [&str; 7] = ["redistributable", "runtime", "driver", "webview2", "framework", "sdk", "rid uninstaller"];

/// The headings of the list, in the order they are shown.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    AppsAndGames,
    DeveloperTools,
    CachesAndTemp,
    Leftovers,
    Broken,
    EmptyFolders,
    GameSaves,
    DriveFolders,
    YourFiles,
    AppData,
    Registry,
    Startup,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Windows or Steam recorded when it was last opened, and that was long ago.
    NotOpened,
    /// Nothing was ever recorded. It may well be in use.
    NoUsageRecord,
    /// Opened in the last few months.
    RecentlyOpened,
    /// Something in it is running now.
    Running,
    /// Installed recently, with no record of use yet.
    Installed,
    /// A runtime, driver or other piece that other programs may need.
    Supporting,
    /// A cache or temporary files that are built again when needed.
    Cache,
    Leftover,
    /// A PATH entry, shortcut or task that points at something which is not there.
    BrokenPath,
    BrokenShortcut,
    TaskScript,
    EmptyFolder,
    /// Another version of something of which one is in use.
    ExtraCopy,
    /// Added by a game to stop cheating; it stays after the game is removed.
    AntiCheat,
    GameSave,
    /// The user's own file or folder.
    Personal,
    LooseFiles,
    StrayFile,
    /// A program's data folder.
    AppData,
    DriveFolder,
    /// A folder with programs in it that Windows has no uninstall entry for.
    DriveProgram,
    NextToProgram,
    /// Starts with Windows, and there is no recent record of the user opening it.
    StartsUnopened,
    /// A startup entry that has already been switched off.
    SwitchedOff,
}

/// How a suggestion is removed.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Uninstall { app_id: String },
    Delete { targets: Vec<Target> },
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
    /// For files and folders: the day anything in them last changed, as YYYY-MM-DD.
    pub last_changed: Option<String>,
    /// What it is and what is in it, for files and folders.
    pub about: Option<About>,
    /// Where it is, for the details panel.
    pub location: String,
    /// Why the whole-computer scan offered it, for leftovers and folders.
    pub leftover: Option<Orphan>,
    /// An installed program whose name it shares, so it may belong to that program.
    pub owner: Option<String>,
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

/// Every program the user could uninstall. Only long unused ones start ticked.
fn program_suggestion(app: &App, usage: &Usage, now: u64) -> Option<Suggestion> {
    // Parts of Windows and updates of other programs are not programs of their own.
    if matches!(app.category, Category::System | Category::Hidden) || app.parent.is_some() {
        return None;
    }
    let installed_days = app.install_date.as_deref().and_then(|date| days_since_date(date, now));
    let idle_days = usage.opened.get(&app.id).map(|&when| days_between(when, now));
    let why = if is_supporting_software(app) {
        Why::Supporting
    } else if usage.running.contains(&app.id) {
        Why::Running
    } else {
        match idle_days {
            Some(days) if days >= UNUSED_DAYS => Why::NotOpened,
            Some(_) => Why::RecentlyOpened,
            None if installed_days.is_some_and(|days| days >= UNUSED_DAYS) => Why::NoUsageRecord,
            None => Why::Installed,
        }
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
        last_changed: None,
        about: None,
        location: app.install_location.clone(),
        leftover: None,
        owner: None,
    })
}

/// Every leftover the scan found. Those it is not sure of start unticked.
fn leftover_suggestion(item: &Orphan, now: u64) -> Suggestion {
    use orphans::Category as Kind;
    let idle_days = item.last_modified.as_deref().and_then(|date| days_since_date(date, now));
    let (group, why) = match item.category {
        Kind::DevCache => (Group::CachesAndTemp, Why::Cache),
        _ if item.reason == orphans::Reason::FolderEmpty => (Group::EmptyFolders, Why::EmptyFolder),
        Kind::Shortcut | Kind::Startup | Kind::Task | Kind::Service | Kind::UninstallEntry => (Group::Broken, Why::Leftover),
        Kind::Registry => (Group::Registry, Why::Leftover),
        Kind::Folder | Kind::UserFolder | Kind::StoreData | Kind::Steam | Kind::MsiCache => (Group::Leftovers, Why::Leftover),
    };
    let location = match &item.target {
        Target::Dir { path } | Target::File { path } => path.clone(),
        Target::RegKey { key } | Target::RegValue { key, .. } => key.clone(),
        Target::Service { name } => name.clone(),
        Target::Task { path } => path.clone(),
        Target::PathEntry { entry, .. } => entry.clone(),
    };
    // A broken list entry or service of a Windows piece or runtime: the thing itself may well be in use.
    let label = item.label.to_lowercase();
    let may_be_needed = matches!(item.category, Kind::UninstallEntry | Kind::Service)
        && (label.starts_with("microsoft")
            || label.starts_with("windows")
            || label.contains("prerequisites")
            || SUPPORTING_SOFTWARE.iter().any(|word| label.contains(word)));
    Suggestion {
        id: format!("leftover:{}", item.id),
        group,
        name: item.label.clone(),
        why,
        action: Action::Delete { targets: vec![item.target.clone()] },
        size_kb: item.size_kb,
        // A cache is built again when needed, so it can go whoever made it.
        ticked: (item.certain && !may_be_needed) || why == Why::Cache,
        idle_days,
        installed_days: None,
        last_changed: item.last_modified.clone(),
        about: item.about.clone(),
        location,
        leftover: Some(item.clone()),
        owner: None,
    }
}

/// A startup entry whose program the user has not been seen to open lately.
fn startup_suggestion(item: &startup::Item, apps: &[App], usage: &Usage, now: u64) -> Option<Suggestion> {
    let exe = crate::safety::norm(std::path::Path::new(&item.exe))?;
    let enabled = matches!(item.status, startup::Status::Running | startup::Status::NotRunning);
    // What Windows starts from its own folder is part of Windows.
    if !enabled || !item.can_disable || exe.get(2..).is_some_and(|below_drive| below_drive.starts_with(r"\windows\")) {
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
        last_changed: None,
        about: None,
        location: item.command.clone(),
        leftover: None,
        owner: None,
    })
}

/// An entry that no longer starts anything because it was switched off. Removing it only tidies up.
fn switched_off_suggestion(item: &startup::Item, roots: &Roots) -> Option<Suggestion> {
    if !matches!(item.status, startup::Status::Disabled) {
        return None;
    }
    let target = startup::removal_target(item.source, &item.name, roots)?;
    Some(Suggestion {
        id: format!("switched-off:{:?}:{}", item.source, item.name),
        group: Group::Startup,
        name: item.title.clone(),
        why: Why::SwitchedOff,
        action: Action::Delete { targets: vec![target] },
        size_kb: 0,
        ticked: false,
        idle_days: None,
        installed_days: None,
        last_changed: None,
        about: None,
        location: item.command.clone(),
        leftover: None,
        owner: None,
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
    let startups = startup::list(roots);
    let mut items = build(apps, &usage, &leftovers.items, &startups, now);
    items.extend(startups.iter().filter_map(|item| switched_off_suggestion(item, roots)));
    let already_listed: Vec<PathBuf> = leftovers
        .items
        .iter()
        .filter_map(|item| match &item.target {
            Target::Dir { path } | Target::File { path } => Some(PathBuf::from(path)),
            _ => None,
        })
        .collect();
    items.extend(sweep::sweep(apps, roots, &already_listed, &sweep::fixed_drives(), now));
    sort(&mut items);
    Report { items, warnings: leftovers.warnings }
}

/// Everything worth suggesting, by group and then largest first. `now` is seconds since 1970.
pub fn build(apps: &[App], usage: &Usage, leftovers: &[Orphan], startups: &[startup::Item], now: u64) -> Vec<Suggestion> {
    let mut suggestions: Vec<Suggestion> = apps
        .iter()
        .filter_map(|app| program_suggestion(app, usage, now))
        .chain(leftovers.iter().map(|item| leftover_suggestion(item, now)))
        .chain(startups.iter().filter_map(|item| startup_suggestion(item, apps, usage, now)))
        .collect();
    sort(&mut suggestions);
    suggestions
}

/// By group, then ticked rows, then largest first.
fn sort(suggestions: &mut [Suggestion]) {
    suggestions.sort_by(|first, second| {
        first.group.cmp(&second.group).then(second.ticked.cmp(&first.ticked)).then(second.size_kb.cmp(&first.size_kb))
    });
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
    fn every_program_is_listed_but_only_long_unused_ones_are_ticked() {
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
        let summary: HashMap<&str, (Why, bool)> = found.iter().map(|item| (item.name.as_str(), (item.why, item.ticked))).collect();
        assert_eq!(summary.len(), 6);
        assert_eq!(summary["Old Editor"], (Why::NotOpened, true));
        assert_eq!(summary["Daily Editor"], (Why::RecentlyOpened, false));
        assert_eq!(summary["Quiet Tool"], (Why::NoUsageRecord, false));
        assert_eq!(summary["Just Installed"], (Why::Installed, false));
        assert_eq!(summary["Some Runtime"], (Why::Supporting, false));
        assert_eq!(found.last().map(|item| (item.name.as_str(), item.group)), Some(("thing", Group::DeveloperTools)));
    }

    #[test]
    fn a_running_program_is_not_ticked_and_parts_of_windows_are_left_out() {
        let usage = Usage { opened: HashMap::new(), running: HashSet::from(["app".to_string()]) };
        let mut hidden = app("piece", "Windows Piece", 500);
        hidden.category = Category::Hidden;
        let found = build(&[app("app", "Running Now", 500), hidden], &usage, &[], &[], NOW);
        assert_eq!(found.iter().map(|item| (item.why, item.ticked)).collect::<Vec<_>>(), [(Why::Running, false)]);
    }

    #[test]
    fn dates_turn_back_into_days() {
        assert_eq!(days_since_date(&inventory::date_from_unix(NOW - 40 * DAY), NOW), Some(40));
        assert_eq!(days_since_date(&inventory::date_from_unix(NOW), NOW), Some(0));
    }
}
