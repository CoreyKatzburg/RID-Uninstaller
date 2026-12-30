//! How likely it is that a finding really is a leftover, worked out the way Bulk Crap Uninstaller
//! does it: each thing known about the finding is worth some points, the points are added up, and the
//! total falls into one of four levels. The same machine always gives the same answer, and the reasons
//! can be shown to the user.

use serde::Serialize;

/// One thing known about a finding, for or against it being a leftover.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    // What ties a finding to the program being removed.
    InstallFolder,
    UninstallerFolder,
    NameMatches,
    PublisherMatches,
    PointsIntoProgram,
    OwnListEntry,
    InstallerRecord,
    RecordedDuringInstall,
    NamedByRulesList,
    RegisteredByProgram,
    WindowsUsageRecord,
    // What argues against it.
    SharedName,
    InsideAnotherProgram,
    FolderIsAGuess,
    // What the whole-computer scan finds.
    PointsAtMissingFile,
    NoInstalledOwner,
    ProgramThatUsedItIsGone,
    RemovedPackageManager,
    RebuildableCache,
    StoreAppGone,
    NoSteamManifest,
    UnusedInstallerCache,
    // What the contents say.
    EmptyFolder,
    Untouched6Months,
    ChangedRecently,
    ContainsPrograms,
    PersonalFolder,
    HoldsDocuments,
    HoldsSavedGames,
}

impl Signal {
    /// Every weight lives here, so the whole scale can be read and tuned in one place.
    pub fn points(self) -> i8 {
        use Signal::*;
        match self {
            OwnListEntry => 20,
            RecordedDuringInstall | PointsAtMissingFile => 8,
            InstallFolder | PointsIntoProgram | InstallerRecord => 6,
            RegisteredByProgram | StoreAppGone | UnusedInstallerCache | EmptyFolder => 4,
            PublisherMatches | ProgramThatUsedItIsGone | RemovedPackageManager | NoSteamManifest => 3,
            NameMatches => 2,
            UninstallerFolder | NamedByRulesList | WindowsUsageRecord | NoInstalledOwner | RebuildableCache | Untouched6Months => 1,
            PersonalFolder | ContainsPrograms => -2,
            FolderIsAGuess | ChangedRecently => -3,
            SharedName => -4,
            InsideAnotherProgram => -5,
            HoldsDocuments | HoldsSavedGames => -6,
        }
    }
}

/// The four levels, worst first so that `>=` reads naturally.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Rating {
    Bad,
    Questionable,
    Good,
    VeryGood,
}

/// One reason shown to the user: what is known and what it was worth.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clue {
    pub signal: Signal,
    pub points: i8,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Confidence {
    pub rating: Rating,
    pub points: i16,
    pub clues: Vec<Clue>,
}

impl Confidence {
    pub fn new(signals: &[Signal]) -> Confidence {
        let clues: Vec<Clue> = signals.iter().map(|&signal| Clue { signal, points: signal.points() }).collect();
        let points: i16 = clues.iter().map(|clue| i16::from(clue.points)).sum();
        // The same cut-offs as Bulk Crap Uninstaller.
        let mut rating = match points {
            i16::MIN..=-1 => Rating::Bad,
            0..=1 => Rating::Questionable,
            2..=4 => Rating::Good,
            _ => Rating::VeryGood,
        };
        // However strong the other evidence, someone's own files are never a sure thing.
        // Saves, projects and the like often have file types no list knows, so anything in a personal
        // folder that is not empty counts as theirs.
        let personal_content = signals.contains(&Signal::PersonalFolder) && !signals.contains(&Signal::EmptyFolder);
        if signals.contains(&Signal::HoldsDocuments) || signals.contains(&Signal::HoldsSavedGames) || personal_content {
            rating = rating.min(Rating::Questionable);
        }
        Confidence { rating, points, clues }
    }

    /// Good and above start out ticked; the user reviews the list before anything is removed.
    pub fn selected_by_default(&self) -> bool {
        self.rating >= Rating::Good
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_fall_into_the_four_levels() {
        assert_eq!(Confidence::new(&[Signal::SharedName]).rating, Rating::Bad);
        assert_eq!(Confidence::new(&[Signal::NoInstalledOwner]).rating, Rating::Questionable);
        assert_eq!(Confidence::new(&[Signal::NameMatches]).rating, Rating::Good);
        assert_eq!(Confidence::new(&[Signal::InstallFolder]).rating, Rating::VeryGood);
    }

    #[test]
    fn a_shared_name_stops_a_name_match_being_ticked() {
        assert!(!Confidence::new(&[Signal::NameMatches, Signal::SharedName]).selected_by_default());
        assert!(!Confidence::new(&[Signal::NameMatches, Signal::PublisherMatches, Signal::SharedName]).selected_by_default());
    }

    #[test]
    fn documents_cap_the_rating_however_strong_the_evidence() {
        let confidence = Confidence::new(&[Signal::OwnListEntry, Signal::HoldsDocuments]);
        assert_eq!(confidence.rating, Rating::Questionable);
        assert!(!confidence.selected_by_default());
    }

    #[test]
    fn what_is_in_a_personal_folder_is_never_ticked_unless_the_folder_is_empty() {
        let saves = Confidence::new(&[Signal::NoInstalledOwner, Signal::ProgramThatUsedItIsGone, Signal::Untouched6Months, Signal::PersonalFolder]);
        assert_eq!(saves.rating, Rating::Questionable);
        assert!(!saves.selected_by_default());
        let empty = Confidence::new(&[Signal::EmptyFolder, Signal::Untouched6Months, Signal::PersonalFolder]);
        assert!(empty.selected_by_default());
    }
}
