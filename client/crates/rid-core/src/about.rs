//! What a leftover file or folder is, worked out from what is in it, so that someone can decide
//! about it without opening it. Only names are looked at, apart from a browser extension's manifest.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::Serialize;

const MAX_ENTRIES: usize = 3000;
const MAX_DEPTH: usize = 8;
const NAMES_SHOWN: usize = 4;

/// A kind of content, the ones most worth knowing about first.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    BrowserExtension,
    SavedGames,
    SignInKeys,
    Documents,
    Programs,
    Pictures,
    Settings,
    Logs,
    Cache,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    /// The program or game a folder of this name is known to belong to.
    pub known_as: Option<String>,
    pub contents: Vec<Content>,
    /// The first few things directly inside.
    pub inside: Vec<String>,
}

impl About {
    /// Things that cannot be made again, or that someone should look at first, are never ticked for them.
    pub fn needs_a_look(&self) -> bool {
        self.contents
            .iter()
            .any(|content| matches!(content, Content::BrowserExtension | Content::SavedGames | Content::SignInKeys | Content::Documents))
    }
}

/// Folder names that do not say by themselves what they belong to: the name in lower case, what it
/// is, and the installed program that may still be using it.
const KNOWN_FOLDERS: &[(&str, &str, Option<&str>)] = &[
    ("__firapp_default", "Google Firebase (used inside many apps)", None),
    (".android", "Android developer tools (adb)", None),
    ("anviltoolkit", "AnvilToolkit (game modding tool)", None),
    ("bruno", "Bruno (API testing app)", Some("bruno")),
    ("cd projekt red", "CD Projekt Red games (Cyberpunk 2077, The Witcher)", None),
    ("cmaketools", "CMake Tools (VS Code extension)", None),
    ("cpuid software", "CPU-Z / HWMonitor", Some("cpuid")),
    ("crashreportclient", "Crash reporter of Unreal Engine games", None),
    ("crashrpt", "Crash reports from a program", None),
    ("crush", "Crush (AI coding tool)", None),
    ("dxvk", "DXVK graphics cache", None),
    ("emco", "EMCO tools", Some("emco")),
    ("epiconlineservicesuihelper", "Epic Games overlay", Some("epic games")),
    ("firebase-heartbeat", "Google Firebase (used inside many apps)", None),
    ("frida", "Frida (tool for inspecting programs)", None),
    ("ghidra", "Ghidra (reverse engineering tool)", Some("ghidra")),
    ("graphite", "Graphite (command line tool for Git)", None),
    ("id software", "id Software games (DOOM)", None),
    ("kojima productions", "Death Stranding (Kojima Productions)", Some("death stranding")),
    ("machinegames", "Indiana Jones and the Great Circle", Some("indiana jones")),
    ("maize sampler player", "Maize Sampler (music plug-in)", Some("maize")),
    ("modorganizer", "Mod Organizer 2 (game mod manager)", Some("mod organizer")),
    ("openiv", "OpenIV (GTA modding tool)", Some("openiv")),
    ("passmark software", "PassMark benchmarks", Some("passmark")),
    ("qbit_plugins_data", "qBittorrent search plug-ins", Some("qbittorrent")),
    ("rapidcrc", "RapidCRC (file checker)", Some("rapidcrc")),
    ("respawn", "Star Wars Jedi games (Respawn)", Some("jedi")),
    ("rocketwerkz", "Stationeers and other RocketWerkz games", Some("stationeers")),
    ("sentry", "Crash reporting used inside many apps", None),
    ("unrealbuildtool", "Unreal Engine build tool", Some("unreal engine")),
    ("vivox", "Voice chat used inside games", None),
    ("vscode-sqltools", "SQLTools (VS Code extension)", None),
    ("winutil", "Chris Titus Tech's Windows Utility", None),
];

fn known(path: &Path) -> Option<&'static (&'static str, &'static str, Option<&'static str>)> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    KNOWN_FOLDERS.iter().find(|(folder, _, _)| *folder == name)
}

/// The installed program a folder of this name is known to belong to, in lower case.
pub fn program_using(path: &Path) -> Option<&'static str> {
    known(path).and_then(|(_, _, program)| *program)
}

fn names_a_save(folder: &str) -> bool {
    // "Saved" on its own is where Unreal games keep settings and logs as well.
    folder != "saved" && folder.contains("save")
}

fn content_of(path: &Path, folders: &[String]) -> Option<Content> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name == "manifest.json" && fs::metadata(path).is_ok_and(|meta| meta.len() < 200_000) && fs::read_to_string(path).is_ok_and(|text| text.contains("\"manifest_version\"")) {
        return Some(Content::BrowserExtension);
    }
    let save_name = ["savegame", "autosave", "quicksave"].iter().any(|word| name.contains(word));
    if matches!(extension.as_str(), "sav" | "savegame" | "sfs") || save_name || folders.iter().any(|folder| names_a_save(folder)) {
        return Some(Content::SavedGames);
    }
    if matches!(extension.as_str(), "pem" | "pfx" | "p12" | "kdbx") || name.starts_with("adbkey") || name.contains("private-key") || name.contains("token") {
        return Some(Content::SignInKeys);
    }
    if folders.iter().any(|folder| folder.contains("cache")) {
        return Some(Content::Cache);
    }
    match extension.as_str() {
        "doc" | "docx" | "pdf" | "xlsx" | "pptx" | "odt" => Some(Content::Documents),
        "exe" | "dll" | "msi" => Some(Content::Programs),
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(Content::Pictures),
        "log" | "jsonl" => Some(Content::Logs),
        "ini" | "cfg" | "conf" | "config" | "json" | "xml" | "toml" | "yaml" | "yml" | "plist" => Some(Content::Settings),
        _ => None,
    }
}

/// Describes a file, or a folder and what is under it. Links are not followed.
pub fn describe(path: &Path) -> About {
    let mut about = About { known_as: known(path).map(|(_, description, _)| (*description).to_string()), ..About::default() };
    let mut contents = BTreeSet::new();
    // The folder's own name, and "Saved Games" above it, say what is in it too.
    let mut above: Vec<String> = path.file_name().map(|name| name.to_string_lossy().to_lowercase()).into_iter().collect();
    if path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("Saved Games")) {
        above.push("saved games".to_string());
    }
    if path.is_file() {
        contents.extend(content_of(path, &[]));
    } else {
        let mut waiting = vec![(path.to_path_buf(), above, 0)];
        let mut seen = 0;
        while let Some((folder, folders, depth)) = waiting.pop() {
            let Ok(entries) = fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                seen += 1;
                if seen > MAX_ENTRIES {
                    break;
                }
                let Ok(kind) = entry.file_type() else { continue };
                let name = entry.file_name().to_string_lossy().into_owned();
                if depth == 0 && about.inside.len() < NAMES_SHOWN {
                    about.inside.push(name.clone());
                }
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    if depth < MAX_DEPTH {
                        let mut below = folders.clone();
                        below.push(name.to_lowercase());
                        waiting.push((entry.path(), below, depth + 1));
                    }
                } else {
                    contents.extend(content_of(&entry.path(), &folders));
                }
            }
        }
    }
    about.contents = contents.into_iter().collect();
    about
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn saved_games_are_recognised_and_need_a_look() {
        let sandbox = Sandbox::new("about-saves");
        sandbox.file(r"BackInService\Saved\SaveGames\first.sav");
        sandbox.file(r"BackInService\Saved\Config\GameUserSettings.ini");
        let about = describe(&sandbox.dir("BackInService"));
        assert_eq!(about.contents, [Content::SavedGames, Content::Settings]);
        assert!(about.needs_a_look());
        assert_eq!(about.inside, ["Saved"]);
    }

    #[test]
    fn logs_of_a_known_folder_are_named_and_may_be_ticked() {
        let sandbox = Sandbox::new("about-known");
        sandbox.file(r"Rocketwerkz\rocketstation\Player.log");
        let folder = sandbox.dir("Rocketwerkz");
        let about = describe(&folder);
        assert_eq!(about.contents, [Content::Logs]);
        assert!(about.known_as.is_some_and(|name| name.starts_with("Stationeers")));
        assert_eq!(program_using(&folder), Some("stationeers"));
        assert!(!describe(&folder).needs_a_look());
    }
}
