//! Command-line tools installed with a developer package manager (npm, uv, Cargo, Go, Bun, .NET).
//! Windows does not list them anywhere, so each manager's own files are read. Nothing is run to
//! build the list; a manager's command only runs when the user uninstalls one of its tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::inventory::{App, Category, Source, date_from_unix};

/// Where each manager keeps what it installed, and the program that removes it again.
pub(crate) struct ToolLocations {
    pub profile: PathBuf,
    pub roaming: PathBuf,
    /// Folders searched for the managers' commands.
    pub search_folders: Vec<PathBuf>,
    pub command_processor: PathBuf,
}

impl ToolLocations {
    fn from_environment() -> Option<ToolLocations> {
        let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        Some(ToolLocations {
            profile: variable("USERPROFILE")?,
            roaming: variable("APPDATA")?,
            search_folders: std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default(),
            command_processor: crate::ops::system32("cmd.exe"),
        })
    }

    /// The full path of `name` (such as `npm.cmd`), so that what runs later is exactly what was found.
    fn command(&self, name: &str) -> Option<PathBuf> {
        self.search_folders.iter().map(|folder| folder.join(name)).find(|path| path.is_file())
    }
}

/// Names and versions end up on a command line, so only characters packages really use are allowed.
/// A leading dash would be read as an option, and `..` would walk out of the folder being read.
fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && name.chars().all(|character| character.is_ascii_alphanumeric() || "._+-/@".contains(character))
}

/// `"<tool>" <arguments>`, run through the command processor when the tool is a `.cmd` script.
fn removal_command(locations: &ToolLocations, tool: &Path, arguments: &str) -> String {
    let is_script = tool.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("cmd"));
    if is_script {
        // With /s, cmd strips exactly the outer pair of quotes and keeps the ones around the path.
        format!("\"{}\" /d /s /c \"\"{}\" {arguments}\"", locations.command_processor.display(), tool.display())
    } else {
        format!("\"{}\" {arguments}", tool.display())
    }
}

fn modified_date(path: &Path) -> Option<String> {
    let seconds = fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(date_from_unix(seconds))
}

/// Bytes in a file or folder. Links are not followed.
fn size_of(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else { return 0 };
    if metadata.is_file() {
        return metadata.len();
    }
    if !metadata.is_dir() {
        return 0;
    }
    fs::read_dir(path).map(|entries| entries.flatten().map(|entry| size_of(&entry.path())).sum()).unwrap_or(0)
}

fn subfolders(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .collect()
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// One installed tool. `location` is its own folder or file, never a folder shared with other tools.
fn tool(source: Source, prefix: &str, package: &str, version: &str, location: &Path, bytes: u64, removal: String) -> App {
    App {
        id: format!("{prefix}:{package}"),
        name: package.to_string(),
        version: version.to_string(),
        category: Category::Packages,
        source,
        install_date: modified_date(location),
        size_kb: (bytes > 0).then(|| bytes.div_ceil(1024)),
        install_location: location.to_string_lossy().into_owned(),
        uninstall_string: removal,
        ..App::default()
    }
}

fn npm(locations: &ToolLocations) -> Vec<App> {
    let Some(npm_command) = locations.command("npm.cmd") else { return Vec::new() };
    let modules = locations.roaming.join("npm").join("node_modules");
    // A scope such as `@openai` is a folder holding the packages.
    let packages = subfolders(&modules).into_iter().flat_map(|(name, folder)| {
        if name.starts_with('@') {
            subfolders(&folder).into_iter().map(|(child, path)| (format!("{name}/{child}"), path)).collect()
        } else {
            vec![(name, folder)]
        }
    });
    packages
        // npm and corepack are part of Node.js itself.
        .filter(|(name, _)| is_safe_name(name) && !matches!(name.as_str(), "npm" | "corepack") && !name.starts_with('.'))
        .filter_map(|(name, folder)| {
            let manifest = read_json(&folder.join("package.json"))?;
            let removal = removal_command(locations, &npm_command, &format!("uninstall -g {name}"));
            let mut app = tool(Source::Npm, "NPM", &name, manifest["version"].as_str().unwrap_or_default(), &folder, size_of(&folder), removal);
            app.url = manifest["homepage"].as_str().unwrap_or_default().to_string();
            Some(app)
        })
        .collect()
}

fn uv(locations: &ToolLocations) -> Vec<App> {
    let Some(uv_command) = locations.command("uv.exe") else { return Vec::new() };
    let root = locations.roaming.join("uv");
    let tools = subfolders(&root.join("tools"))
        .into_iter()
        .filter(|(name, folder)| is_safe_name(name) && folder.join("uv-receipt.toml").is_file())
        .map(|(name, folder)| {
            let removal = removal_command(locations, &uv_command, &format!("tool uninstall {name}"));
            tool(Source::Uv, "UV", &name, "", &folder, size_of(&folder), removal)
        });
    // Python versions uv downloaded, named like `cpython-3.12.4-windows-x86_64-none`.
    let pythons = subfolders(&root.join("python")).into_iter().filter_map(|(key, folder)| {
        let version = key.strip_prefix("cpython-")?.split('-').next()?.to_string();
        // A link such as `cpython-3.12-...` only points at a full version.
        if !is_safe_name(&key) || version.split('.').count() < 3 {
            return None;
        }
        let removal = removal_command(locations, &uv_command, &format!("python uninstall {key}"));
        let mut app = tool(Source::Uv, "UV", &key, &version, &folder, size_of(&folder), removal);
        app.name = format!("Python {version} (uv)");
        Some(app)
    });
    tools.chain(pythons).collect()
}

fn cargo(locations: &ToolLocations) -> Vec<App> {
    let cargo_home = locations.profile.join(".cargo");
    let cargo_command = cargo_home.join("bin").join("cargo.exe");
    let Some(record) = cargo_command.is_file().then(|| read_json(&cargo_home.join(".crates2.json"))).flatten() else { return Vec::new() };
    let Some(installs) = record["installs"].as_object() else { return Vec::new() };
    installs
        .iter()
        .filter_map(|(key, details)| {
            // `ripgrep 14.1.0 (registry+https://...)`
            let mut words = key.split(' ');
            let (name, version) = (words.next()?, words.next()?);
            if !is_safe_name(name) {
                return None;
            }
            let binaries: Vec<PathBuf> =
                details["bins"].as_array()?.iter().filter_map(|binary| Some(cargo_home.join("bin").join(binary.as_str()?))).collect();
            let bytes = binaries.iter().map(|binary| size_of(binary)).sum();
            let removal = removal_command(locations, &cargo_command, &format!("uninstall {name}"));
            Some(tool(Source::Cargo, "CARGO", name, version, binaries.first()?, bytes, removal))
        })
        .collect()
}

fn go(locations: &ToolLocations) -> Vec<App> {
    let binaries = std::env::var_os("GOBIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::var_os("GOPATH").map(PathBuf::from).unwrap_or_else(|| locations.profile.join("go")).join("bin"));
    go_binaries(locations, &binaries)
}

/// Go has no uninstall command: a tool is the one file `go install` put in the folder.
fn go_binaries(locations: &ToolLocations, binaries: &Path) -> Vec<App> {
    let Ok(entries) = fs::read_dir(binaries) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?.to_string();
            let is_program = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
            // The path goes inside quotes on a command line, where `%` would still be expanded.
            if !is_program || !is_safe_name(&name) || path.to_string_lossy().contains(['"', '%']) {
                return None;
            }
            let removal = format!("\"{}\" /d /s /c \"del /q \"{}\"\"", locations.command_processor.display(), path.display());
            Some(tool(Source::Go, "GO", &name, "", &path, size_of(&path), removal))
        })
        .collect()
}

fn bun(locations: &ToolLocations) -> Vec<App> {
    let bun_home = locations.profile.join(".bun");
    let bun_command = bun_home.join("bin").join("bun.exe");
    let global = bun_home.join("install").join("global");
    let Some(manifest) = bun_command.is_file().then(|| read_json(&global.join("package.json"))).flatten() else { return Vec::new() };
    let Some(dependencies) = manifest["dependencies"].as_object() else { return Vec::new() };
    dependencies
        .keys()
        .filter(|name| is_safe_name(name))
        .map(|name| {
            let folder = global.join("node_modules").join(name);
            let version = read_json(&folder.join("package.json")).and_then(|package| package["version"].as_str().map(str::to_string));
            let removal = removal_command(locations, &bun_command, &format!("remove -g {name}"));
            tool(Source::Bun, "BUN", name, &version.unwrap_or_default(), &folder, size_of(&folder), removal)
        })
        .collect()
}

fn dotnet(locations: &ToolLocations) -> Vec<App> {
    let Some(dotnet_command) = locations.command("dotnet.exe") else { return Vec::new() };
    subfolders(&locations.profile.join(".dotnet").join("tools").join(".store"))
        .into_iter()
        .filter(|(name, _)| is_safe_name(name) && !name.starts_with('.'))
        .map(|(name, folder)| {
            let version = subfolders(&folder).into_iter().map(|(version, _)| version).next().unwrap_or_default();
            let removal = removal_command(locations, &dotnet_command, &format!("tool uninstall -g {name}"));
            tool(Source::Dotnet, "DOTNET", &name, &version, &folder, size_of(&folder), removal)
        })
        .collect()
}

/// Is `id` a tool this module lists? Its manager removes it without asking anything.
pub fn is_developer_tool(id: &str) -> bool {
    ["NPM:", "UV:", "CARGO:", "GO:", "BUN:", "DOTNET:"].iter().any(|prefix| id.starts_with(prefix))
}

/// The name its settings folders would go by: `codex` for the npm package `@openai/codex`.
pub(crate) fn short_name(app: &App) -> &str {
    app.name.rsplit('/').next().unwrap_or(&app.name)
}

pub(crate) fn list() -> Vec<App> {
    let Some(locations) = ToolLocations::from_environment() else { return Vec::new() };
    [npm, uv, cargo, go, bun, dotnet].iter().flat_map(|list_tools| list_tools(&locations)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    fn locations(sandbox: &Sandbox) -> ToolLocations {
        ToolLocations {
            profile: sandbox.dir("Profile"),
            roaming: sandbox.dir("Roaming"),
            search_folders: vec![sandbox.dir("Commands")],
            command_processor: PathBuf::from(r"C:\Windows\System32\cmd.exe"),
        }
    }

    fn write(sandbox: &Sandbox, path: &str, text: &str) {
        fs::write(sandbox.file(path), text).unwrap();
    }

    #[test]
    fn npm_packages_are_listed_with_scopes_and_removed_through_npm() {
        let sandbox = Sandbox::new("tools-npm");
        sandbox.file(r"Commands\npm.cmd");
        write(&sandbox, r"Roaming\npm\node_modules\@openai\codex\package.json", r#"{"version":"0.9.1"}"#);
        write(&sandbox, r"Roaming\npm\node_modules\npm\package.json", r#"{"version":"11.0.0"}"#);
        let found = npm(&locations(&sandbox));
        assert_eq!(found.iter().map(|app| (app.id.as_str(), app.version.as_str())).collect::<Vec<_>>(), [("NPM:@openai/codex", "0.9.1")]);
        assert_eq!(short_name(&found[0]), "codex");
        let expected = format!(
            "\"C:\\Windows\\System32\\cmd.exe\" /d /s /c \"\"{}\" uninstall -g @openai/codex\"",
            sandbox.0.join(r"Commands\npm.cmd").display()
        );
        assert_eq!(found[0].uninstall_string, expected);
    }

    #[test]
    fn cargo_and_go_tools_are_single_files() {
        let sandbox = Sandbox::new("tools-cargo");
        sandbox.file(r"Profile\.cargo\bin\cargo.exe");
        let binary = sandbox.file(r"Profile\.cargo\bin\rg.exe");
        write(&sandbox, r"Profile\.cargo\.crates2.json", r#"{"installs":{"ripgrep 14.1.0 (registry+x)":{"bins":["rg.exe"]}}}"#);
        let found = cargo(&locations(&sandbox));
        assert_eq!((found[0].id.as_str(), found[0].version.as_str()), ("CARGO:ripgrep", "14.1.0"));
        // Never the shared bin folder, which the leftover scan could then offer to delete.
        assert_eq!(Path::new(&found[0].install_location), binary);

        let tool = sandbox.file(r"Go\bin\gopls.exe");
        let found = go_binaries(&locations(&sandbox), &sandbox.0.join(r"Go\bin"));
        assert_eq!((found[0].id.as_str(), Path::new(&found[0].install_location)), ("GO:gopls", tool.as_path()));
    }

    #[test]
    fn names_that_could_change_a_command_are_refused() {
        for bad in ["", "-rf", "a b", "a&calc", r"..\x", "a/../b", "%PATH%"] {
            assert!(!is_safe_name(bad), "{bad:?}");
        }
        assert!(is_safe_name("@openai/codex") && is_safe_name("cpython-3.12.4-windows-x86_64-none"));
    }
}
