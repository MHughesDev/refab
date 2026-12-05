//! Where the data lives (ADR-0044): `%LOCALAPPDATA%\Refab Data`, beside the
//! install folder `%LOCALAPPDATA%\Refab`, never inside it, so installs,
//! updates and uninstalls touch only program files.
//!
//! An install from before ADR-0044 kept its data in the install folder. At
//! start, before the log opens and the server starts, [`choose`] moves that
//! data into the new folder: only the names Refab's data uses
//! ([`DATA_NAMES`], [`DATA_PREFIXES`]), never a program file, `workers\` or
//! `engines\`. Each is a rename on the same disk. It is all or nothing: if
//! one cannot move (a file in use), the ones moved go back and this run uses
//! the old folder; the next start tries again. A name already in the new
//! folder is never overwritten: the old one stays and the log says so.
//! `REFAB_DATA_DIR` (development) is used as it is, with nothing moved.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The data folder's name under `%LOCALAPPDATA%` (the server's default too:
/// `services/api/src/app_config.rs`).
pub const DATA_FOLDER: &str = "Refab Data";
/// The install folder (Tauri's per-user NSIS default), which held the data
/// before ADR-0044.
pub const LEGACY_FOLDER: &str = "Refab";
/// The names Refab's data uses, moved exactly.
pub const DATA_NAMES: &[&str] = &[
    "refab.db",
    "refab.db-wal",
    "refab.db-shm",
    "refab.db-journal",
    "files",
    "secrets",
    "bridge",
    "logs",
    "work",
    "slicing",
    "backup-work",
    "restore",
    "updater.json",
];
/// Names moved by prefix: the folders a restore set aside.
pub const DATA_PREFIXES: &[&str] = &["before-restore-"];

/// Is `name` one of the data's names?
pub fn is_data_name(name: &str) -> bool {
    DATA_NAMES.contains(&name)
        || DATA_PREFIXES
            .iter()
            .any(|p| name.len() > p.len() && name.starts_with(p))
}

/// The folder chosen for this run, and what to log once the log is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub dir: PathBuf,
    /// One line each: what moved, what stayed, or why nothing did.
    pub notes: Vec<String>,
}

/// The data folder for this run: `override_dir` (`REFAB_DATA_DIR`) as it is;
/// else `<local_app_data>\Refab Data`, after moving an earlier install's data
/// there from `<local_app_data>\Refab`.
pub fn choose(local_app_data: Option<PathBuf>, override_dir: Option<PathBuf>) -> Chosen {
    if let Some(dir) = override_dir.filter(|d| !d.as_os_str().is_empty()) {
        return Chosen {
            dir,
            notes: vec!["data folder from REFAB_DATA_DIR; nothing moved".into()],
        };
    }
    let base = local_app_data.unwrap_or_else(|| PathBuf::from("."));
    let new = base.join(DATA_FOLDER);
    let old = base.join(LEGACY_FOLDER);
    match migrate(&old, &new) {
        Ok(moved) => Chosen {
            dir: new,
            notes: moved.notes(),
        },
        Err(e) => Chosen {
            notes: vec![format!(
                "could not move the data into {} ({e}); everything was put back and this run uses {}; \
                 the next start tries again",
                new.display(),
                old.display()
            )],
            dir: old,
        },
    }
}

/// What [`migrate`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// Names moved into the new folder.
    pub moved: Vec<String>,
    /// Names left in the old folder because the new one already has them.
    pub kept: Vec<String>,
}

impl Moved {
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.moved.is_empty() {
            notes.push(format!(
                "moved the data from the install folder: {}",
                self.moved.join(", ")
            ));
        }
        if !self.kept.is_empty() {
            notes.push(format!(
                "left in the install folder, because the data folder already has them: {}",
                self.kept.join(", ")
            ));
        }
        notes
    }
}

/// Move the data names from `old` into `new`, all or nothing.
pub fn migrate(old: &Path, new: &Path) -> io::Result<Moved> {
    migrate_to(old, new, |name| new.join(name))
}

/// [`migrate`], with each name's destination from `dest` (tests make one
/// rename fail this way).
fn migrate_to(old: &Path, new: &Path, dest: impl Fn(&str) -> PathBuf) -> io::Result<Moved> {
    let mut names: Vec<String> = match fs::read_dir(old) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| is_data_name(n))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    names.sort();
    let mut result = Moved::default();
    if names.is_empty() {
        fs::create_dir_all(new)?;
        return Ok(result);
    }
    fs::create_dir_all(new)?;
    for name in names {
        let from = old.join(&name);
        let to = dest(&name);
        if fs::symlink_metadata(&to).is_ok() {
            result.kept.push(name);
            continue;
        }
        if let Err(e) = fs::rename(&from, &to) {
            // Put back what moved, newest first.
            for done in result.moved.iter().rev() {
                let _ = fs::rename(dest(done), old.join(done));
            }
            return Err(io::Error::new(e.kind(), format!("{name}: {e}")));
        }
        result.moved.push(name);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(old: &Path) {
        fs::create_dir_all(old.join("files").join("prj_1")).unwrap();
        fs::write(old.join("files").join("prj_1").join("a.stl"), b"solid").unwrap();
        fs::write(old.join("refab.db"), b"db").unwrap();
        fs::write(old.join("refab.db-wal"), b"wal").unwrap();
        fs::create_dir_all(old.join("secrets")).unwrap();
        fs::write(old.join("secrets").join("k.dpapi"), b"x").unwrap();
        fs::create_dir_all(old.join("logs")).unwrap();
        fs::create_dir_all(old.join("before-restore-20261201T120000Z")).unwrap();
        fs::write(old.join("updater.json"), b"{}").unwrap();
        // Program files: never moved.
        fs::write(old.join("refab-bridge.exe"), b"MZ").unwrap();
        fs::write(old.join("refab-api.exe"), b"MZ").unwrap();
        fs::write(old.join("THIRD-PARTY-NOTICES.txt"), b"notices").unwrap();
        fs::write(old.join("uninstall.exe"), b"MZ").unwrap();
        fs::create_dir_all(old.join("workers").join("python")).unwrap();
        fs::create_dir_all(old.join("engines").join("alicevision")).unwrap();
    }

    #[test]
    fn the_data_folder_is_beside_the_install_folder() {
        let base = tempfile::tempdir().unwrap();
        let chosen = choose(Some(base.path().to_path_buf()), None);
        assert_eq!(chosen.dir, base.path().join("Refab Data"));
        assert!(chosen.dir.is_dir());
        assert_ne!(chosen.dir, base.path().join(LEGACY_FOLDER));
        // REFAB_DATA_DIR is used as it is.
        let dev = base.path().join("dev");
        let chosen = choose(Some(base.path().to_path_buf()), Some(dev.clone()));
        assert_eq!(chosen.dir, dev);
        assert!(!dev.exists());
    }

    #[test]
    fn an_earlier_installs_data_moves_and_program_files_stay() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join(LEGACY_FOLDER);
        tree(&old);
        let chosen = choose(Some(base.path().to_path_buf()), None);
        let new = base.path().join(DATA_FOLDER);
        assert_eq!(chosen.dir, new);
        for name in [
            "refab.db",
            "refab.db-wal",
            "files",
            "secrets",
            "logs",
            "updater.json",
            "before-restore-20261201T120000Z",
        ] {
            assert!(new.join(name).exists(), "{name} did not move");
            assert!(
                !old.join(name).exists(),
                "{name} is still in the install folder"
            );
        }
        assert_eq!(fs::read(new.join("files/prj_1/a.stl")).unwrap(), b"solid");
        for name in [
            "refab-bridge.exe",
            "refab-api.exe",
            "THIRD-PARTY-NOTICES.txt",
            "uninstall.exe",
            "workers",
            "engines",
        ] {
            assert!(old.join(name).exists(), "{name} moved");
            assert!(!new.join(name).exists(), "{name} is in the data folder");
        }
        assert!(chosen.notes[0].contains("refab.db"), "{:?}", chosen.notes);
        // A second start finds nothing to move.
        let again = choose(Some(base.path().to_path_buf()), None);
        assert_eq!(again.dir, new);
        assert!(again.notes.is_empty(), "{:?}", again.notes);
    }

    #[test]
    fn a_name_already_in_the_data_folder_is_never_overwritten() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join(LEGACY_FOLDER);
        let new = base.path().join(DATA_FOLDER);
        tree(&old);
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("refab.db"), b"newer").unwrap();
        let moved = migrate(&old, &new).unwrap();
        assert_eq!(moved.kept, vec!["refab.db".to_string()]);
        assert_eq!(fs::read(new.join("refab.db")).unwrap(), b"newer");
        assert_eq!(fs::read(old.join("refab.db")).unwrap(), b"db");
        assert!(new.join("files").is_dir());
        assert!(moved.notes().iter().any(|n| n.contains("already has them")));
    }

    #[test]
    fn all_or_nothing_when_one_cannot_move() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join(LEGACY_FOLDER);
        tree(&old);
        // The data folder's name is a file: nothing can move into it.
        fs::write(base.path().join(DATA_FOLDER), b"not a folder").unwrap();
        let chosen = choose(Some(base.path().to_path_buf()), None);
        assert_eq!(chosen.dir, old);
        assert!(old.join("refab.db").is_file());
        assert!(chosen.notes[0].contains("put back"), "{:?}", chosen.notes);
    }

    #[test]
    fn a_failure_part_way_puts_back_what_moved() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join(LEGACY_FOLDER);
        let new = base.path().join(DATA_FOLDER);
        tree(&old);
        fs::create_dir_all(&new).unwrap();
        // `work` sorts after the others; its rename fails (a destination
        // whose parent folder does not exist), as a file in use would.
        fs::create_dir_all(old.join("work")).unwrap();
        fs::write(old.join("work").join("job"), b"x").unwrap();
        let moved = migrate_with(&old, &new, |name| {
            (name == "work").then(|| new.join("missing").join("work"))
        });
        assert!(moved.unwrap_err().to_string().starts_with("work: "));
        for name in [
            "refab.db",
            "files",
            "secrets",
            "logs",
            "updater.json",
            "work",
        ] {
            assert!(old.join(name).exists(), "{name} was not put back");
            assert!(!new.join(name).exists(), "{name} stayed in the data folder");
        }
    }

    /// `migrate` with the destination of one name redirected, to make that
    /// one rename fail.
    fn migrate_with(
        old: &Path,
        new: &Path,
        redirect: impl Fn(&str) -> Option<PathBuf>,
    ) -> io::Result<Moved> {
        super::migrate_to(old, new, |name| {
            redirect(name).unwrap_or_else(|| new.join(name))
        })
    }

    #[test]
    fn data_names() {
        for n in DATA_NAMES {
            assert!(is_data_name(n), "{n}");
        }
        assert!(is_data_name("before-restore-20261201T120000Z"));
        for n in [
            "before-restore-",
            "refab-bridge.exe",
            "refab-api.exe",
            "workers",
            "engines",
            "uninstall.exe",
            "THIRD-PARTY-NOTICES.txt",
            "refab.db.bak",
        ] {
            assert!(!is_data_name(n), "{n}");
        }
    }
}
