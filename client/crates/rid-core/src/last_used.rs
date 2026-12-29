//! When each program was last opened, as far as Windows and Steam recorded it.
//!
//! Three things are read: Windows' own note of what was launched from the desktop, Start menu and
//! taskbar (UserAssist), Steam's last-played time, and what is running right now. Command-line tools
//! and programs that only start by themselves leave no note, so "no record" means unknown, never unused.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::inventory::{App, Source};
use crate::safety::{self, Roots, norm, within};
use crate::scan::{self, open};
use crate::suggestions::Usage;
use crate::{links, names, procs, sources, usage};

const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";

/// Seconds between the year 1601, where Windows starts counting, and 1970.
const SECONDS_FROM_1601_TO_1970: u64 = 11_644_473_600;

/// Windows writes the names in UserAssist with every letter moved 13 places.
fn rotate_13(text: &str) -> String {
    text.chars()
        .map(|letter| match letter {
            'a'..='m' | 'A'..='M' => (letter as u8 + 13) as char,
            'n'..='z' | 'N'..='Z' => (letter as u8 - 13) as char,
            _ => letter,
        })
        .collect()
}

/// The last-run time inside a UserAssist record, in seconds since 1970. `None` if it never ran.
fn last_run(record: &[u8]) -> Option<u64> {
    let windows_time = u64::from_le_bytes(record.get(60..68)?.try_into().ok()?);
    (windows_time / 10_000_000).checked_sub(SECONDS_FROM_1601_TO_1970).filter(|&seconds| seconds > 0)
}

/// `(what was opened, when)`: a file path, a shortcut path or an application identifier.
fn user_assist_records(roots: &Roots) -> Vec<(String, u64)> {
    let Some(root) = open("HKCU", USER_ASSIST) else { return Vec::new() };
    let mut records = Vec::new();
    for group in root.enum_keys().flatten() {
        let Some(counts) = open("HKCU", &format!(r"{USER_ASSIST}\{group}\Count")) else { continue };
        for (encoded, value) in counts.enum_values().flatten() {
            let name = rotate_13(&encoded);
            if name.starts_with("UEME_") {
                continue;
            }
            if let Some(when) = last_run(&value.bytes) {
                records.push((usage::spelled_out(&name, roots), when));
            }
        }
    }
    records
}

/// `Name_1.0.0.0_x64__publisher` is the package; `Name_publisher` is what usage records call it.
fn package_family(app_id: &str) -> Option<String> {
    let full_name = app_id.strip_prefix("APPX:")?;
    let (name, rest) = full_name.split_once('_')?;
    let publisher = rest.rsplit('_').next()?;
    Some(format!("{name}_{publisher}").to_lowercase())
}

/// Which program each opened thing belongs to.
struct Programs {
    /// `(folder in `norm` form, program id)`, longest first so the closest folder wins.
    folders: Vec<(String, String)>,
    families: HashMap<String, String>,
    names: HashMap<String, Vec<String>>,
}

impl Programs {
    fn new(apps: &[App], roots: &Roots) -> Programs {
        let mut folders = Vec::new();
        let mut families = HashMap::new();
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        for app in apps {
            if let Some(family) = package_family(&app.id) {
                families.insert(family, app.id.clone());
            }
            for key in names::name_keys(&app.name) {
                names.entry(key).or_default().push(app.id.clone());
            }
            let Some(folder) = scan::own_dir(app) else { continue };
            // A protected folder, such as System32 or Program Files itself, is nobody's own.
            if safety::check_path(&folder, roots, &[]).is_err() {
                continue;
            }
            if let Some(folder) = norm(&folder) {
                folders.push((folder, app.id.clone()));
            }
        }
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
        Programs { folders, families, names }
    }

    /// The programs a record stands for. Running an uninstaller is not using the program.
    fn owners(&self, opened: &str) -> Vec<&String> {
        if let Some(path) = norm(Path::new(opened)) {
            let file = path.rsplit('\\').next().unwrap_or_default();
            if file.starts_with("unins") {
                return Vec::new();
            }
            let Some((closest, _)) = self.folders.iter().find(|(folder, _)| within(&path, folder)) else { return Vec::new() };
            // Several entries can share one folder (32 and 64 bit, or a suite): all of them were used.
            return self.folders.iter().filter(|(folder, _)| folder == closest).map(|(_, id)| id).collect();
        }
        if let Some((family, _)) = opened.split_once('!') {
            return self.families.get(&family.to_lowercase()).into_iter().collect();
        }
        // Programs installed with Squirrel (Discord, Slack) are recorded as `com.squirrel.Name.File`.
        let identifier = opened.strip_prefix("com.squirrel.").and_then(|rest| rest.split('.').next()).unwrap_or(opened);
        self.names.get(&names::key(identifier)).into_iter().flatten().collect()
    }
}

/// Steam writes the time a game was last played into the game's manifest.
fn steam_last_played(app: &App) -> Option<u64> {
    let text = fs::read_to_string(sources::steam_manifest(app)?).ok()?;
    let value = sources::vdf_pairs(&text).into_iter().find(|(key, _)| key.eq_ignore_ascii_case("LastPlayed"))?.1;
    value.parse().ok().filter(|&seconds| seconds > 0)
}

fn record(found: &mut HashMap<String, u64>, id: &str, when: u64) {
    let latest = found.entry(id.to_string()).or_insert(when);
    *latest = (*latest).max(when);
}

/// When each program that has a record was last opened, and which ones are running.
pub fn usage(apps: &[App], roots: &Roots) -> Usage {
    let programs = Programs::new(apps, roots);
    let mut found = HashMap::new();
    let mut running = HashSet::new();

    let _com = links::Com::init();
    for (opened, when) in user_assist_records(roots) {
        // A shortcut says nothing by itself; what it points at does.
        let opened = if opened.to_ascii_lowercase().ends_with(".lnk") {
            match links::target(Path::new(&opened)) {
                Some(target) => target.to_string_lossy().into_owned(),
                None => continue,
            }
        } else {
            opened
        };
        for id in programs.owners(&opened) {
            record(&mut found, id, when);
        }
    }

    for image in procs::all_images() {
        running.extend(programs.owners(&image).into_iter().cloned());
    }

    for app in apps {
        // A Steam game may be listed under its Windows entry, `...:Steam App 42`.
        let game = if app.id.starts_with("STEAM:") {
            Some(app.clone())
        } else if app.source == Source::Steam {
            app.id.rsplit("Steam App ").next().map(|number| App { id: format!("STEAM:{number}"), ..app.clone() })
        } else {
            None
        };
        if let Some(when) = game.as_ref().and_then(steam_last_played) {
            record(&mut found, &app.id, when);
        }
    }
    Usage { opened: found, running }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_rotated_and_times_converted() {
        assert_eq!(rotate_13(r"P:\Hfref\zr.rkr"), r"C:\Users\me.exe");
        let mut record = vec![0; 72];
        record[60..68].copy_from_slice(&((SECONDS_FROM_1601_TO_1970 + 1_000) * 10_000_000).to_le_bytes());
        assert_eq!(last_run(&record), Some(1_000));
        assert_eq!(last_run(&[0; 72]), None);
        assert_eq!(last_run(&[0; 16]), None);
    }

    #[test]
    fn a_record_belongs_to_the_closest_program_folder_and_uninstallers_do_not_count() {
        let programs = Programs {
            folders: vec![(r"c:\apps\suite\editor".into(), "editor".into()), (r"c:\apps\suite".into(), "suite".into())],
            families: HashMap::from([("vendor.tool_abc123".to_string(), "APPX:tool".to_string())]),
            names: HashMap::from([("discord".to_string(), vec!["HKCU:64:Discord".to_string()])]),
        };
        assert_eq!(programs.owners(r"C:\Apps\Suite\Editor\edit.exe"), ["editor"]);
        assert_eq!(programs.owners(r"C:\Apps\Suite\run.exe"), ["suite"]);
        assert!(programs.owners(r"C:\Apps\Suite\unins000.exe").is_empty());
        assert_eq!(programs.owners("Vendor.Tool_abc123!App"), ["APPX:tool"]);
        assert_eq!(programs.owners("com.squirrel.Discord.Discord"), ["HKCU:64:Discord"]);
        assert_eq!(package_family("APPX:Vendor.Tool_1.0.0.0_x64__abc123").as_deref(), Some("vendor.tool_abc123"));
    }
}
