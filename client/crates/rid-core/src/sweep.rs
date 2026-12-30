//! Everything else that could be removed, beyond what the leftover scan is sure enough to call a
//! leftover. The leftover scan hides a folder when an installed program might own it, skips the
//! places that fill up with temporary files, and only looks on the system drive. This pass follows
//! four rules instead:
//!
//! 1. List it, do not hide it. A folder that may belong to an installed program is shown unticked,
//!    with the program's name.
//! 2. Caches and temporary files can go, whoever made them.
//! 3. Anything that points at something which is no longer there is broken.
//! 4. Look everywhere: single files as well as folders, and every fixed drive.
//!
//! Read-only. Removing goes through the same safety checks and quarantine as everything else.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::core::PCWSTR;
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};

use crate::about::{self, About};
use crate::inventory::{App, date_from_unix};
use crate::orphans;
use crate::safety::{self, Roots, norm, within};
use crate::scan::{self, Target};
use crate::suggestions::{Action, Group, Suggestion, Why};
use crate::{links, procs, removed_tools, startup, tasks, windows_folders};

/// A loose file from this size on gets its own row; smaller ones share one.
const OWN_ROW_KB: u64 = 10 * 1024;
/// App data smaller than this is not worth a row unless it is empty.
const APP_DATA_KB: u64 = 1024;
const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
const REPARSE_POINT: u32 = 0x400;

/// The two lists of folders Windows searches for commands.
pub(crate) const ENVIRONMENT_KEYS: [&str; 2] =
    [r"HKCU\Environment", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment"];

/// Parts of Windows and of drivers. Nothing here is offered.
const SYSTEM_DATA: [&str; 33] = [
    "packages", "package cache", "temp", "programs", "connecteddevicesplatform", "comms", "publishers",
    "placeholdertilelogofolder", "virtualstore", "application data", "history", "temporary internet files",
    "usoshared", "usoprivate", "softwaredistribution", "ssh", "rid uninstaller", "com.rid.uninstaller", "d3dscache", "crashdumps", "nvidia",
    "nvidia corporation", "amd", "intel", "realtek", "diagnostics", "elevateddiagnostics", "inethistory", "peerdistrepub",
    "toastnotificationmanagercompat", "packagemanagement", "isolatedstorage", "systemtemp",
];

/// At the top of a drive: Windows' own folders.
const DRIVE_SYSTEM_FOLDERS: [&str; 15] = [
    "windows", "program files", "program files (x86)", "programdata", "users", "documents and settings",
    "system volume information", "recovery", "perflogs", "ridquarantine", "msocache", "onedrivetemp", "inetpub",
    "windowsapps", "wpsystem",
];

/// Folders that only hold other programs or games, so their contents are listed one by one.
const CONTAINERS: [&str; 7] = ["games", "epic games", "gog games", "applications", "apps", "projects", "my games"];

/// In the user folder: what Windows keeps there, and folders holding sign-in keys.
const PROFILE_KEPT: [&str; 21] = [
    "appdata", "application data", "local settings", "3d objects", "contacts", "links", "searches", "favorites",
    "onedrive", "desktop", "documents", "downloads", "pictures", "music", "videos", "saved games", ".ssh", ".gnupg",
    ".aws", ".azure", ".kube",
];

/// Services games add to stop cheating.
const ANTI_CHEAT_SERVICES: [&str; 3] = ["BEService", "EasyAntiCheat", "EasyAntiCheat_EOS"];

/// Programs that run a script named in their arguments.
const SCRIPT_RUNNERS: [&str; 7] = ["powershell", "pwsh", "wscript", "cscript", "cmd", "python", "pythonw"];
const SCRIPT_TYPES: [&str; 7] = [".ps1", ".vbs", ".js", ".bat", ".cmd", ".py", ".pyw"];

/// What has already been listed, so nothing is offered twice.
#[derive(Default)]
struct Listed(Vec<String>);

impl Listed {
    fn add(&mut self, path: &Path) {
        if let Some(path) = norm(path) {
            self.0.push(path);
        }
    }

    /// `path` is listed, or lies inside something listed.
    fn covers(&self, path: &Path) -> bool {
        norm(path).is_some_and(|path| self.0.iter().any(|listed| within(&path, listed)))
    }

    /// Something listed lies at or inside `path`.
    fn reaches_into(&self, path: &Path) -> bool {
        norm(path).is_some_and(|path| self.0.iter().any(|listed| within(listed, &path)))
    }
}

/// One row before it is measured.
struct Candidate {
    group: Group,
    why: Why,
    name: String,
    path: PathBuf,
    owner: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Measure {
    size_kb: u64,
    newest: Option<u64>,
    has_programs: bool,
    empty: bool,
}

struct Sweep<'a> {
    roots: &'a Roots,
    apps: &'a [App],
    /// Install folders of every installed program. Nothing containing one is ever offered.
    program_folders: Vec<PathBuf>,
    running: Vec<String>,
    search_folders: Vec<PathBuf>,
    listed: Listed,
    found: Vec<Suggestion>,
    now: u64,
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || meta.file_attributes() & REPARSE_POINT != 0
}

/// The folders and files directly in `folder`, leaving out links, in name order.
fn entries(folder: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let Ok(read) = fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<(PathBuf, fs::Metadata)> = read
        .flatten()
        .take(4000)
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .filter(|(_, meta)| !is_link(meta))
        .collect();
    found.sort_by_cached_key(|(path, _)| file_name(path).to_lowercase());
    found
}

fn is_system_data(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("microsoft") || lower.starts_with("windows") || lower.starts_with("regid.") || SYSTEM_DATA.contains(&lower.as_str())
}

/// No file anywhere inside. A folder that cannot be read counts as not empty.
fn holds_no_files(folder: &Path, depth: u32) -> bool {
    let Ok(read) = fs::read_dir(folder) else { return false };
    for entry in read {
        let Ok(entry) = entry else { return false };
        let Ok(meta) = entry.metadata() else { return false };
        if is_link(&meta) || !meta.is_dir() || depth == 0 || !holds_no_files(&entry.path(), depth - 1) {
            return false;
        }
    }
    true
}

/// `list` without `entry`, or `None` when it is not in there.
pub(crate) fn without_path_entry(list: &str, entry: &str) -> Option<String> {
    let kept: Vec<&str> = list.split(';').filter(|part| !part.trim().eq_ignore_ascii_case(entry.trim())).collect();
    (kept.len() != list.split(';').count()).then(|| kept.join(";"))
}

/// The folder a search-path entry names, when it is a plain folder on a fixed drive that is not there.
pub(crate) fn missing_path_entry(entry: &str) -> Option<PathBuf> {
    let folder = PathBuf::from(startup::expand_env(entry.trim().trim_matches('"')));
    let normalized = norm(&folder)?;
    let drive = PathBuf::from(format!(r"{}\", normalized.get(..2)?));
    (is_fixed_drive(&drive) && fs::metadata(&folder).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound))
        .then_some(folder)
}

/// A search-path entry that finds nothing: its folder is gone, or has no files in it.
pub(crate) fn dead_path_entry(entry: &str) -> Option<Why> {
    if missing_path_entry(entry).is_some() {
        return Some(Why::BrokenPath);
    }
    let folder = PathBuf::from(startup::expand_env(entry.trim().trim_matches('"')));
    let normalized = norm(&folder)?;
    let drive = PathBuf::from(format!(r"{}\", normalized.get(..2)?));
    (is_fixed_drive(&drive) && folder.is_dir() && holds_no_files(&folder, 3)).then_some(Why::EmptyFolder)
}

/// The script file named in a task's arguments.
fn script_in_arguments(arguments: &str) -> Option<String> {
    // Quoted parts keep their spaces; everything else is split on them.
    let parts = arguments.split('"').enumerate().flat_map(|(position, part)| {
        if position % 2 == 1 { vec![part] } else { part.split_whitespace().collect() }
    });
    parts
        .map(str::to_string)
        .find(|part| SCRIPT_TYPES.iter().any(|kind| part.to_lowercase().ends_with(kind)) && part.contains('\\'))
}

fn is_fixed_drive(root: &Path) -> bool {
    let wide: Vec<u16> = root.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the string is NUL-terminated and stays alive for the call.
    unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == 3 } // DRIVE_FIXED
}

/// `C:\`, `D:\` and so on, for every drive built into this computer.
pub fn fixed_drives() -> Vec<PathBuf> {
    ('C'..='Z').map(|letter| PathBuf::from(format!(r"{letter}:\"))).filter(|root| is_fixed_drive(root)).collect()
}

fn measure(path: &Path) -> Measure {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Measure {
            size_kb: meta.len().div_ceil(1024),
            newest: meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|age| age.as_secs()),
            has_programs: false,
            empty: false,
        },
        _ => orphans::inspect_folder(path).map_or_else(Measure::default, |stats| Measure {
            size_kb: stats.bytes.div_ceil(1024),
            newest: stats.newest,
            has_programs: stats.contains_executable,
            empty: stats.readable && stats.files == 0,
        }),
    }
}

/// Walks the folders side by side, since some of them are very large.
fn measure_all(paths: &[PathBuf]) -> Vec<Measure> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(vec![Measure::default(); paths.len()]);
    let workers = std::thread::available_parallelism().map_or(4, |count| count.get()).clamp(2, 8);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let position = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = paths.get(position) else { break };
                let measured = measure(path);
                results.lock().unwrap_or_else(|poisoned| poisoned.into_inner())[position] = measured;
            });
        }
    });
    results.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn target_for(path: &Path) -> Target {
    let text = path.to_string_lossy().into_owned();
    if path.is_dir() { Target::Dir { path: text } } else { Target::File { path: text } }
}

impl Sweep<'_> {
    fn removable(&self, path: &Path) -> bool {
        safety::check_path(&safety::resolve(path), self.roots, &self.program_folders).is_ok()
    }

    /// The installed program whose name shares a word with `folder_name`.
    fn owner_of(&self, folder_name: &str) -> Option<String> {
        let wanted = orphans::words(folder_name);
        self.apps.iter().find(|app| !orphans::words(&app.name).is_disjoint(&wanted)).map(|app| app.name.clone())
    }

    fn in_use(&self, folder: &Path) -> bool {
        norm(folder).is_some_and(|folder| self.running.iter().any(|program| within(program, &folder)))
    }

    #[allow(clippy::too_many_arguments)]
    fn push(&mut self, group: Group, why: Why, name: String, location: String, targets: Vec<Target>, size_kb: u64, ticked: bool, newest: Option<u64>, owner: Option<String>) {
        // A single file or folder can be described; an empty one has nothing to say.
        let about = match targets.as_slice() {
            [Target::Dir { path } | Target::File { path }] if group != Group::EmptyFolders => Some(about::describe(Path::new(path))),
            _ => None,
        };
        let ticked = ticked && !about.as_ref().is_some_and(About::needs_a_look);
        self.found.push(Suggestion {
            id: format!("found:{group:?}:{}:{}", location.to_lowercase(), name.to_lowercase()),
            group,
            name,
            why,
            action: Action::Delete { targets },
            size_kb,
            ticked,
            idle_days: newest.map(|when| self.now.saturating_sub(when) / 86_400),
            installed_days: None,
            last_changed: newest.map(date_from_unix),
            about,
            location,
            leftover: None,
            owner,
        });
    }

    /// Measures the candidates and adds a row for each that may be removed. `smallest_kb` leaves
    /// out small folders; empty ones are always listed, under their own heading.
    fn add_candidates(&mut self, candidates: Vec<Candidate>, smallest_kb: u64) {
        let candidates: Vec<Candidate> =
            candidates.into_iter().filter(|candidate| !self.listed.covers(&candidate.path) && self.removable(&candidate.path)).collect();
        let paths: Vec<PathBuf> = candidates.iter().map(|candidate| candidate.path.clone()).collect();
        for (candidate, measured) in candidates.into_iter().zip(measure_all(&paths)) {
            if !measured.empty && measured.size_kb < smallest_kb {
                continue;
            }
            self.listed.add(&candidate.path);
            let location = candidate.path.to_string_lossy().into_owned();
            let target = target_for(&candidate.path);
            let (group, why) = if measured.empty {
                (Group::EmptyFolders, Why::EmptyFolder)
            } else if candidate.why == Why::DriveFolder && measured.has_programs {
                (candidate.group, Why::DriveProgram)
            } else {
                (candidate.group, candidate.why)
            };
            let why = if self.in_use(&candidate.path) { Why::Running } else { why };
            let ticked = measured.empty && candidate.owner.is_none() && why != Why::Running;
            self.push(group, why, candidate.name, location, vec![target], measured.size_kb, ticked, measured.newest, candidate.owner);
        }
    }

    /// One row for a set of temporary folders or files that all go together.
    fn add_cache(&mut self, name: &str, location: &Path, paths: Vec<PathBuf>) {
        let paths: Vec<PathBuf> =
            paths.into_iter().filter(|path| fs::symlink_metadata(path).is_ok() && !self.listed.covers(path) && self.removable(path)).collect();
        let measured = measure_all(&paths);
        let size_kb: u64 = measured.iter().map(|measured| measured.size_kb).sum();
        // An empty cache folder is picked up with the other empty folders. Lock files of no size still count.
        if paths.is_empty() || measured.iter().all(|measured| measured.empty) {
            return;
        }
        for path in &paths {
            self.listed.add(path);
        }
        let targets = paths.iter().map(|path| target_for(path)).collect();
        let newest = measured.iter().filter_map(|measured| measured.newest).max();
        self.push(Group::CachesAndTemp, Why::Cache, name.into(), location.to_string_lossy().into_owned(), targets, size_kb, true, newest, None);
    }

    fn caches(&mut self) {
        let local = self.roots.local.clone();
        let temporary = local.join("Temp");
        // Anything written today may be in use by a program or an installer that is running.
        let inside: Vec<PathBuf> = entries(&temporary)
            .into_iter()
            .filter(|(_, meta)| meta.modified().ok().and_then(|time| time.elapsed().ok()).is_some_and(|age| age.as_secs() > 86_400))
            .map(|(path, _)| path)
            .collect();
        self.add_cache("Temporary files", &temporary, inside);
        let shader_caches = vec![
            local.join(r"NVIDIA\DXCache"),
            local.join(r"NVIDIA\GLCache"),
            self.roots.local_low.join(r"NVIDIA\PerDriverVersion\DXCache"),
        ];
        self.add_cache("NVIDIA shader cache", &local.join(r"NVIDIA\DXCache"), shader_caches);
        for (name, folder) in [
            ("DirectX shader cache", "D3DSCache"),
            ("AMD shader cache", r"AMD\DxCache"),
            ("Crash dumps", "CrashDumps"),
            ("node-gyp cache", "node-gyp"),
            ("Claude Code logs", "claude-cli-nodejs"),
            ("Old installer copies", "Downloaded Installations"),
            ("pnpm state", "pnpm-state"),
            ("pnpm lock files", "pnpm-store-operation-locks"),
        ] {
            let path = local.join(folder);
            self.add_cache(name, &path, vec![path.clone()]);
        }
        for (path, meta) in entries(&local) {
            let name = file_name(&path);
            if meta.is_dir() && name.to_lowercase().ends_with("-updater") {
                self.add_cache(&format!("{name} (downloaded updates)"), &path, vec![path.clone()]);
            }
        }
    }

    fn search_path_entries(&mut self) {
        for (key, hive, below, label) in [
            (ENVIRONMENT_KEYS[0], HKEY_CURRENT_USER, "Environment", "PATH (your account)"),
            (ENVIRONMENT_KEYS[1], HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment", "PATH (all users)"),
        ] {
            let Ok(environment) = RegKey::predef(hive).open_subkey_with_flags(below, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let list: String = environment.get_value("Path").unwrap_or_default();
            let mut seen: Vec<String> = Vec::new();
            for entry in list.split(';').map(str::trim).filter(|entry| !entry.is_empty()) {
                if seen.iter().any(|earlier| earlier.eq_ignore_ascii_case(entry)) {
                    continue;
                }
                seen.push(entry.to_string());
                let Some(why) = dead_path_entry(entry) else { continue };
                let target = Target::PathEntry { key: key.into(), entry: entry.into() };
                // An empty folder may be filled later by a tool that is installed, so only a missing one is ticked.
                self.push(Group::Broken, why, entry.to_string(), label.into(), vec![target], 0, why == Why::BrokenPath, None, None);
            }
        }
    }

    /// Shortcuts pinned to the taskbar. The leftover scan covers the Start menu and the desktop.
    fn pinned_shortcuts(&mut self) {
        let _com = links::Com::init();
        let mut folders = vec![(self.roots.roaming.join(r"Microsoft\Internet Explorer\Quick Launch"), 3u32)];
        while let Some((folder, depth)) = folders.pop() {
            for (path, meta) in entries(&folder) {
                if meta.is_dir() {
                    if depth > 0 {
                        folders.push((path, depth - 1));
                    }
                    continue;
                }
                if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk")) {
                    continue;
                }
                let Some(leads_to) = links::target(&path) else { continue };
                if missing_path_entry(&leads_to.to_string_lossy()).is_none() || !self.removable(&path) {
                    continue;
                }
                let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                let location = path.to_string_lossy().into_owned();
                self.push(Group::Broken, Why::BrokenShortcut, name, location, vec![target_for(&path)], 0, true, None, None);
            }
        }
    }

    /// Tasks whose program is there, but the script it is told to run is not.
    fn tasks_missing_their_script(&mut self) {
        for task in tasks::exec_tasks().unwrap_or_default() {
            let program = Path::new(task.exe.trim_matches('"')).file_stem().map(|stem| stem.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !SCRIPT_RUNNERS.contains(&program.as_str()) || safety::check_task(&task.path).is_err() {
                continue;
            }
            let Some(script) = script_in_arguments(&task.arguments) else { continue };
            if missing_path_entry(&script).is_some() {
                let target = Target::Task { path: task.path.clone() };
                self.push(Group::Broken, Why::TaskScript, task.name.clone(), script, vec![target], 0, true, None, None);
            }
        }
    }

    fn anti_cheat_services(&mut self) {
        for name in ANTI_CHEAT_SERVICES {
            let below = format!(r"SYSTEM\CurrentControlSet\Services\{name}");
            let Ok(service) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(&below, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let command: String = service.get_value("ImagePath").unwrap_or_default();
            let target = Target::Service { name: name.into() };
            self.push(Group::Leftovers, Why::AntiCheat, name.into(), command, vec![target], 0, false, None, None);
        }
    }

    /// Rust toolchains other than the one in use.
    fn extra_toolchains(&mut self) {
        let rustup = self.roots.profile.join(".rustup");
        let settings = fs::read_to_string(rustup.join("settings.toml")).unwrap_or_default();
        let in_use = settings
            .lines()
            .find_map(|line| line.trim().strip_prefix("default_toolchain"))
            .map(|rest| rest.trim_start_matches([' ', '=']).trim_matches('"').to_string());
        let Some(in_use) = in_use else { return };
        let candidates = entries(&rustup.join("toolchains"))
            .into_iter()
            .filter(|(path, meta)| meta.is_dir() && !file_name(path).eq_ignore_ascii_case(&in_use))
            .map(|(path, _)| Candidate { group: Group::DeveloperTools, why: Why::ExtraCopy, name: format!("Rust toolchain {}", file_name(&path)), path, owner: None })
            .collect();
        self.add_candidates(candidates, 0);
    }

    /// Save folders that games and emulators keep in AppData.
    fn game_saves(&mut self) {
        let roaming = &self.roots.roaming;
        let mut folders: Vec<PathBuf> = ["GSE Saves", "Goldberg SteamEmu Saves", "Sony"].iter().map(|name| roaming.join(name)).collect();
        folders.extend(entries(&roaming.join("Goldberg UplayEmu Saves")).into_iter().map(|(path, _)| path));
        let candidates = folders
            .into_iter()
            .filter(|path| path.is_dir() && !self.listed.covers(path))
            .map(|path| {
                let name = path.strip_prefix(roaming).map(|below| below.to_string_lossy().into_owned()).unwrap_or_else(|_| file_name(&path));
                Candidate { group: Group::GameSaves, why: Why::GameSave, name, path, owner: None }
            })
            .collect();
        self.add_candidates(candidates, 0);
    }

    /// Everything in Desktop, Documents, Downloads and the like. Never ticked: it is the user's.
    fn personal_folders(&mut self) {
        let profile = self.roots.profile.clone();
        let mut folders: Vec<PathBuf> = self.roots.desktops.first().cloned().into_iter().collect();
        folders.extend(["Documents", "Downloads", "Pictures", "Music", "Videos", "Saved Games"].iter().map(|name| profile.join(name)));
        for folder in folders {
            self.personal_folder(&folder, 0);
        }
    }

    fn personal_folder(&mut self, folder: &Path, depth: u32) {
        let folder_name = file_name(folder);
        let saves = folder_name.eq_ignore_ascii_case("Saved Games") || folder_name.eq_ignore_ascii_case("My Games");
        let mut candidates = Vec::new();
        let mut small_files: Vec<PathBuf> = Vec::new();
        let mut small_kb = 0;
        for (path, meta) in entries(folder) {
            let name = file_name(&path);
            let lower = name.to_lowercase();
            let shortcut = lower.ends_with(".lnk") || lower.ends_with(".url");
            if meta.file_attributes() & HIDDEN_OR_SYSTEM != 0 || lower == "desktop.ini" || lower == "thumbs.db" || shortcut || self.listed.covers(&path) {
                continue;
            }
            // Folders that only gather others are opened up.
            if meta.is_dir() && depth < 2 && (lower == "my games" || lower == "vst3 presets") {
                self.personal_folder(&path, depth + 1);
                continue;
            }
            let group = if saves || lower.contains("save") { Group::GameSaves } else { Group::YourFiles };
            let why = if group == Group::GameSaves { Why::GameSave } else { Why::Personal };
            let size_kb = meta.len().div_ceil(1024);
            if meta.is_file() && size_kb < OWN_ROW_KB {
                if self.removable(&path) {
                    small_kb += size_kb;
                    small_files.push(path);
                }
                continue;
            }
            candidates.push(Candidate { group, why, name, path, owner: None });
        }
        self.add_candidates(candidates, 0);
        if !small_files.is_empty() {
            for path in &small_files {
                self.listed.add(path);
            }
            let targets = small_files.iter().map(|path| target_for(path)).collect();
            let name = format!("{folder_name}: {} smaller files", small_files.len());
            self.push(Group::YourFiles, Why::LooseFiles, name, folder.to_string_lossy().into_owned(), targets, small_kb, false, None, None);
        }
    }

    /// Single files at the top of the user folder, where tools drop logs and temporary files.
    fn stray_files(&mut self) {
        for (path, meta) in entries(&self.roots.profile.clone()) {
            let name = file_name(&path);
            let lower = name.to_lowercase();
            if !meta.is_file()
                || meta.file_attributes() & HIDDEN_OR_SYSTEM != 0
                || lower.starts_with("ntuser")
                || lower == "desktop.ini"
                || self.belongs_to_installed_tool(&lower)
                || self.listed.covers(&path)
                || !self.removable(&path)
            {
                continue;
            }
            self.listed.add(&path);
            let size_kb = meta.len().div_ceil(1024);
            let ticked = meta.len() == 0 || lower.contains(".tmp") || lower.ends_with(".log");
            let location = path.to_string_lossy().into_owned();
            self.push(Group::Leftovers, Why::StrayFile, name, location, vec![target_for(&path)], size_kb, ticked, measure(&path).newest, None);
        }
    }

    /// A settings file such as `.gitconfig` or `.npmrc` whose tool can still be run.
    fn belongs_to_installed_tool(&self, lower: &str) -> bool {
        if !lower.starts_with('.') || lower.contains(".tmp") {
            return false;
        }
        let first = lower.trim_start_matches('.').split(['.', '_', '-']).next().unwrap_or_default();
        let without_ending = first.strip_suffix("config").or_else(|| first.strip_suffix("rc")).unwrap_or(first);
        [first, without_ending].iter().any(|command| removed_tools::command_exists(command, &self.search_folders))
    }

    /// The folders programs keep their data in, whoever they belong to.
    fn app_data(&mut self) {
        let roots = self.roots;
        let mut in_profile: Vec<PathBuf> = Vec::new();
        for (path, meta) in entries(&roots.profile) {
            let lower = file_name(&path).to_lowercase();
            if meta.is_dir() && !PROFILE_KEPT.contains(&lower.as_str()) && !lower.starts_with("onedrive") && !is_system_data(&lower) {
                in_profile.push(path);
            }
        }
        let mut folders: Vec<PathBuf> = Vec::new();
        for root in [&roots.local, &roots.roaming, &roots.local_low, &roots.program_data] {
            for (path, meta) in entries(root) {
                if meta.is_dir() && !is_system_data(&file_name(&path)) {
                    folders.push(path);
                }
            }
        }
        // In a test tree the AppData folders can sit inside the user folder.
        let app_data_roots: Vec<String> = [&roots.roaming, &roots.local, &roots.local_low].into_iter().filter_map(|root| norm(root)).collect();
        // Folders in the user folder are listed however small; app data only from a size on.
        for (folders, smallest_kb) in [(in_profile, 0), (folders, APP_DATA_KB)] {
            let candidates = folders
                .into_iter()
                .filter(|path| !self.listed.covers(path) && !self.listed.reaches_into(path))
                .filter(|path| !norm(path).is_some_and(|path| app_data_roots.iter().any(|root| within(root, &path))))
                .map(|path| {
                    let name = file_name(&path);
                    let owner = self.owner_of(&name);
                    // A folder in the user folder without a leading dot is usually one the user made.
                    let made_by_user = path.parent() == Some(roots.profile.as_path()) && !name.starts_with('.') && owner.is_none();
                    let (group, why) = if made_by_user { (Group::YourFiles, Why::Personal) } else { (Group::AppData, Why::AppData) };
                    Candidate { group, why, name, path, owner }
                })
                .collect();
            self.add_candidates(candidates, smallest_kb);
        }
    }

    /// Folders on each drive that are not Windows' own and are not an installed program's folder.
    fn drive_folders(&mut self, drives: &[PathBuf]) {
        let program_folders: Vec<String> = self.program_folders.iter().filter_map(|folder| norm(folder)).collect();
        let mut candidates = Vec::new();
        for drive in drives {
            let mut folders: Vec<(PathBuf, u32)> = entries(drive)
                .into_iter()
                .filter(|(path, meta)| {
                    let lower = file_name(path).to_lowercase();
                    meta.is_dir()
                        && meta.file_attributes() & HIDDEN_OR_SYSTEM == 0
                        && !lower.starts_with('$')
                        && !DRIVE_SYSTEM_FOLDERS.contains(&lower.as_str())
                })
                .map(|(path, _)| (path, 0))
                .collect();
            while let Some((path, depth)) = folders.pop() {
                let Some(normalized) = norm(&path) else { continue };
                // A program's own folder is removed by uninstalling it, and a Steam library by Steam.
                let is_program = program_folders.iter().any(|folder| within(&normalized, folder));
                if is_program || self.listed.covers(&path) || path.join("steamapps").is_dir() {
                    continue;
                }
                let name = file_name(&path);
                let neighbour = self
                    .apps
                    .iter()
                    .find(|app| norm(Path::new(&app.install_location)).is_some_and(|folder| folder != normalized && within(&folder, &normalized)));
                let gathers = CONTAINERS.contains(&name.to_lowercase().as_str()) || neighbour.is_some();
                if gathers && depth < 2 {
                    let inside = entries(&path).into_iter().filter(|(_, meta)| meta.is_dir()).map(|(child, _)| (child, depth + 1));
                    folders.extend(inside);
                    continue;
                }
                // What sits next to an installed program may well be its data.
                let beside = path.parent().and_then(|parent| {
                    let parent = norm(parent)?;
                    (parent.len() > 2 && !CONTAINERS.contains(&file_name(path.parent()?).to_lowercase().as_str())).then_some(())?;
                    self.apps
                        .iter()
                        .find(|app| norm(Path::new(&app.install_location)).is_some_and(|folder| folder != parent && within(&folder, &parent)))
                        .map(|app| app.name.clone())
                });
                let why = if beside.is_some() { Why::NextToProgram } else { Why::DriveFolder };
                let owner = beside.or_else(|| self.owner_of(&name));
                candidates.push(Candidate { group: Group::DriveFolders, why, name: path.to_string_lossy().into_owned(), path, owner });
            }
        }
        self.add_candidates(candidates, 0);
    }

    /// Folders with nothing in them, up to two levels into the app data folders.
    fn empty_folders(&mut self) {
        let roots = self.roots;
        let mut starting: Vec<(PathBuf, u32)> = [&roots.local, &roots.roaming, &roots.local_low, &roots.program_data]
            .into_iter()
            .map(|root| (root.clone(), 1))
            .collect();
        starting.push((roots.roaming.join(r"npm\node_modules"), 0));
        for (root, depth) in starting {
            let mut folders: Vec<(PathBuf, u32)> = entries(&root).into_iter().filter(|(_, meta)| meta.is_dir()).map(|(path, _)| (path, depth)).collect();
            while let Some((path, depth)) = folders.pop() {
                let name = file_name(&path);
                if is_system_data(&name) || self.listed.covers(&path) {
                    continue;
                }
                let top = path.parent() == Some(root.as_path());
                if holds_no_files(&path, 6) {
                    if !self.removable(&path) {
                        continue;
                    }
                    self.listed.add(&path);
                    let owner = self.owner_of(&name);
                    // Only the clear cases start ticked: a whole folder that no program's name matches.
                    let ticked = top && owner.is_none();
                    let location = path.to_string_lossy().into_owned();
                    self.push(Group::EmptyFolders, Why::EmptyFolder, name, location, vec![target_for(&path)], 0, ticked, None, owner);
                } else if depth > 0 {
                    folders.extend(entries(&path).into_iter().filter(|(_, meta)| meta.is_dir()).map(|(child, _)| (child, depth - 1)));
                }
            }
        }
    }
}

/// Lists what the leftover scan did not. `already_listed` are the files and folders it did.
pub fn sweep(apps: &[App], roots: &Roots, already_listed: &[PathBuf], drives: &[PathBuf], now: u64) -> Vec<Suggestion> {
    let mut listed = Listed::default();
    for path in already_listed {
        listed.add(path);
    }
    let mut pass = Sweep {
        roots,
        apps,
        program_folders: scan::other_program_dirs(&[], apps),
        running: procs::all_images().iter().filter_map(|program| norm(Path::new(program))).collect(),
        search_folders: std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default(),
        listed,
        found: Vec::new(),
        now,
    };
    // Narrow kinds first, so that a broad row never repeats a narrow one.
    pass.caches();
    pass.search_path_entries();
    pass.pinned_shortcuts();
    pass.tasks_missing_their_script();
    pass.anti_cheat_services();
    pass.extra_toolchains();
    pass.game_saves();
    pass.personal_folders();
    pass.stray_files();
    pass.app_data();
    pass.drive_folders(drives);
    pass.empty_folders();
    // Windows' own folders are never offered, and what is tied to Windows is left for the user to tick.
    let mut found = pass.found;
    found.retain(|suggestion| !single_folder(suggestion).is_some_and(|folder| windows_folders::is_windows_own(folder, roots)));
    for suggestion in &mut found {
        if single_folder(suggestion).is_some_and(windows_folders::is_windows_related) {
            suggestion.ticked = false;
        }
    }
    found
}

/// The folder a row removes, when it removes exactly one.
fn single_folder(suggestion: &Suggestion) -> Option<&Path> {
    match &suggestion.action {
        Action::Delete { targets } => match targets.as_slice() {
            [Target::Dir { path }] => Some(Path::new(path)),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn a_search_path_entry_is_taken_out_and_the_rest_is_left_alone() {
        let list = r"C:\Tools;D:\Gone\bin;;%USERPROFILE%\go\bin";
        assert_eq!(without_path_entry(list, r"d:\gone\bin").as_deref(), Some(r"C:\Tools;;%USERPROFILE%\go\bin"));
        assert_eq!(without_path_entry(list, r"E:\Not\There"), None);
    }

    #[test]
    fn the_script_a_task_runs_is_read_from_its_arguments() {
        assert_eq!(script_in_arguments(r#"-NoProfile -File "C:\My Scripts\check.ps1""#).as_deref(), Some(r"C:\My Scripts\check.ps1"));
        assert_eq!(script_in_arguments(r"//B C:\Jobs\run.vbs /quiet").as_deref(), Some(r"C:\Jobs\run.vbs"));
        assert_eq!(script_in_arguments("-Command Get-Date"), None);
    }

    #[test]
    fn personal_files_empty_folders_and_drive_folders_are_listed_but_programs_are_not() {
        let sandbox = Sandbox::new("sweep");
        let roots = sandbox.roots();
        let project = sandbox.dir(r"Profile\Downloads\Old Project");
        sandbox.file(r"Profile\Downloads\Old Project\notes.txt");
        sandbox.file(r"Profile\Downloads\small.txt");
        let empty = sandbox.dir(r"Profile\Local\Forgotten");
        sandbox.file(r"Drive\Games\Unlisted Game\game.exe");
        let installed = sandbox.dir(r"Drive\Games\Installed Game");
        sandbox.file(r"Drive\Games\Installed Game\game.exe");
        let apps = [App { id: "game".into(), name: "Installed Game".into(), install_location: installed.to_string_lossy().into_owned(), ..App::default() }];

        let found = sweep(&apps, &roots, &[], &[sandbox.0.join("Drive")], 1_800_000_000);
        let row = |wanted: &Path| {
            let wanted = norm(wanted).unwrap();
            found.iter().find(|item| norm(Path::new(&item.location)).as_deref() == Some(wanted.as_str()))
        };
        assert_eq!(row(&project).map(|item| (item.group, item.ticked)), Some((Group::YourFiles, false)));
        assert_eq!(row(&empty).map(|item| (item.group, item.ticked)), Some((Group::EmptyFolders, true)));
        assert_eq!(row(&sandbox.0.join(r"Drive\Games\Unlisted Game")).map(|item| item.why), Some(Why::DriveProgram));
        assert!(row(&installed).is_none());
        assert!(found.iter().any(|item| item.why == Why::LooseFiles && item.name == "Downloads: 1 smaller files"));
    }
}
