//! Tells Windows' own folders apart from everything else, so they are never offered for removal.

use std::fs;
use std::path::Path;

use crate::safety::{norm, Roots};

/// Folders Windows makes in every user folder. One is left alone only while it holds nothing of the user's.
const LIBRARY_FOLDERS: [&str; 10] = [
    "camera roll", "saved pictures", "playlists", "captures", "sound recordings", "fax", "scanned documents",
    "recorded calls", "powershell", "windowspowershell",
];

/// The files Windows itself puts in those folders.
const FILES_WINDOWS_PUTS_THERE: [&str; 3] = ["desktop.ini", "welcomefax.tif", "welcome scan.jpg"];

/// Folders Windows keeps in AppData\Local.
const LOCAL_APP_DATA_FOLDERS: [&str; 3] = ["caches", "dwritecore", "speech"];

/// Not part of Windows itself, but tied to it closely enough that the user has to choose them.
const WINDOWS_RELATED_FOLDERS: [&str; 3] = ["assembly", "dbg", "psresourceget"];

/// Whether this folder belongs to Windows and is never to be offered.
pub fn is_windows_own(folder: &Path, roots: &Roots) -> bool {
    let (Some(path), Some(name)) = (norm(folder), folder.file_name()) else { return false };
    let name = name.to_string_lossy().to_lowercase();
    let parent = folder.parent().and_then(norm);
    let is_parent = |expected: &Path| parent.is_some() && parent == norm(expected);

    // A Windows feature installed beside ordinary programs.
    if name == "hyper-v" && roots.program_files.iter().chain([&roots.program_data]).any(|root| is_parent(root)) {
        return true;
    }
    // Windows keeps downloaded updates here, at the top of whichever drive the user chose.
    if name == "deliveryoptimization" && folder.parent().is_some_and(|drive| drive.parent().is_none()) {
        return true;
    }
    if LOCAL_APP_DATA_FOLDERS.contains(&name.as_str()) && is_parent(&roots.local) {
        return true;
    }
    let in_user_folder = norm(&roots.profile).is_some_and(|profile| path.starts_with(&format!(r"{profile}\")));
    in_user_folder && LIBRARY_FOLDERS.contains(&name.as_str()) && holds_only_what_windows_put_there(folder, 3)
}

/// Whether this folder is tied to Windows, so it is listed but never ticked for the user.
pub fn is_windows_related(folder: &Path) -> bool {
    folder.file_name().is_some_and(|name| WINDOWS_RELATED_FOLDERS.contains(&name.to_string_lossy().to_lowercase().as_str()))
}

/// A folder that cannot be read counts as holding something of the user's.
fn holds_only_what_windows_put_there(folder: &Path, depth: u32) -> bool {
    let Ok(read) = fs::read_dir(folder) else { return false };
    for entry in read {
        let Ok(entry) = entry else { return false };
        let Ok(kind) = entry.file_type() else { return false };
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let windows_put_it_there = if kind.is_dir() {
            depth > 0 && holds_only_what_windows_put_there(&entry.path(), depth - 1)
        } else {
            kind.is_file() && FILES_WINDOWS_PUTS_THERE.contains(&name.as_str())
        };
        if !windows_put_it_there {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn windows_folders_are_told_apart_from_others_with_the_same_name() {
        let sandbox = Sandbox::new("windows-own-folders");
        let roots = sandbox.roots();
        assert!(is_windows_own(&sandbox.dir(r"PF\Hyper-V"), &roots));
        assert!(is_windows_own(&sandbox.dir(r"Profile\Local\DWriteCore"), &roots));
        assert!(!is_windows_own(&sandbox.dir(r"Profile\Roaming\SomeGame\speech"), &roots));
        assert!(is_windows_related(&sandbox.dir(r"Profile\Local\PSResourceGet")));
    }

    #[test]
    fn a_library_folder_is_offered_only_once_it_holds_the_users_own_files() {
        let sandbox = Sandbox::new("windows-library-folders");
        let roots = sandbox.roots();
        sandbox.file(r"Profile\Documents\Fax\Inbox\desktop.ini");
        sandbox.file(r"Profile\Documents\Fax\Inbox\WelcomeFax.tif");
        let fax = sandbox.dir(r"Profile\Documents\Fax");
        assert!(is_windows_own(&fax, &roots));
        sandbox.file(r"Profile\Documents\Fax\Inbox\signed contract.tif");
        assert!(!is_windows_own(&fax, &roots));
    }
}
