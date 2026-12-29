//! Folders left behind by package managers that are no longer installed.
//!
//! The other folder scans only look inside AppData, ProgramData and Program Files, so a removed
//! tool that kept its files straight in the user folder (Go, Scoop) was never found.

use std::path::PathBuf;

use crate::safety::Roots;

/// The file types Windows runs when a command is typed without one.
const COMMAND_EXTENSIONS: [&str; 4] = ["exe", "cmd", "bat", "ps1"];

struct PackageManager {
    name: &'static str,
    /// The command it is run by. Finding it on the search path means it is still installed.
    command: &'static str,
    /// Where its program normally sits, for when it is installed but not on the search path.
    program_paths: Vec<PathBuf>,
    /// The folders it keeps its files in.
    folders: Vec<PathBuf>,
}

impl PackageManager {
    fn is_installed(&self, search_folders: &[PathBuf]) -> bool {
        command_exists(self.command, search_folders) || self.program_paths.iter().any(|path| path.exists())
    }
}

/// Can `command` be run from one of the folders on the search path?
pub(crate) fn command_exists(command: &str, search_folders: &[PathBuf]) -> bool {
    !command.is_empty()
        && search_folders
            .iter()
            .any(|folder| COMMAND_EXTENSIONS.iter().any(|extension| folder.join(format!("{command}.{extension}")).is_file()))
}

fn known_package_managers(roots: &Roots) -> Vec<PackageManager> {
    let profile = &roots.profile;
    let program_data = &roots.program_data;
    vec![
        PackageManager {
            name: "Go",
            command: "go",
            program_paths: roots.program_files.iter().map(|folder| folder.join(r"Go\bin\go.exe")).collect(),
            // The build cache (go-build) is not here: the developer cache scan already lists it.
            folders: vec![profile.join("go"), roots.roaming.join("go")],
        },
        PackageManager {
            name: "Scoop",
            command: "scoop",
            program_paths: vec![profile.join(r"scoop\apps\scoop\current"), program_data.join(r"scoop\apps\scoop\current")],
            folders: vec![profile.join("scoop"), program_data.join("scoop"), profile.join(r".config\scoop")],
        },
        PackageManager {
            name: "Chocolatey",
            command: "choco",
            program_paths: vec![program_data.join(r"chocolatey\choco.exe"), program_data.join(r"chocolatey\bin\choco.exe")],
            folders: vec![program_data.join("chocolatey"), program_data.join("ChocolateyHttpCache")],
        },
    ]
}

/// `(package manager name, folder)` for every existing folder of a package manager that is gone.
pub(crate) fn leftover_folders(roots: &Roots, search_folders: &[PathBuf]) -> Vec<(&'static str, PathBuf)> {
    known_package_managers(roots)
        .into_iter()
        .filter(|manager| !manager.is_installed(search_folders))
        .flat_map(|manager| manager.folders.into_iter().map(move |folder| (manager.name, folder)))
        .filter(|(_, folder)| folder.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn only_folders_of_missing_package_managers_are_offered() {
        let sandbox = Sandbox::new("removed-tools");
        let roots = sandbox.roots();
        let go_folder = sandbox.dir(r"Profile\go");
        // Scoop is still installed here, so its folder must not be offered.
        sandbox.dir(r"Profile\scoop\apps\scoop\current");
        let chocolatey_folder = sandbox.dir(r"ProgramData\chocolatey");

        let found = leftover_folders(&roots, &[]);
        assert_eq!(found, vec![("Go", go_folder), ("Chocolatey", chocolatey_folder)]);

        // Go installed somewhere unusual, but on the search path.
        let tools = sandbox.dir("Tools");
        sandbox.file(r"Tools\go.exe");
        let found = leftover_folders(&roots, &[tools]);
        assert!(found.iter().all(|(name, _)| *name != "Go"), "{found:?}");
    }
}
