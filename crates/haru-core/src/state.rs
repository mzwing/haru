//! Persistent state model and atomic storage for Haru.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::{env, process};

use directories::ProjectDirs;
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

const MAX_STATE_FILE_BYTES: u64 = 64 * 1024;
const STATE_LOCK_FILENAME: &str = ".state.json.lock";

/// Interactive visit action that may update Haru's persisted state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisitKind {
    /// Default invocation showing Haru with a tip.
    Summon,
    /// Patting Haru increments pat counts.
    Pat,
    /// Feeding Haru increments feed counts.
    Feed,
}

/// Haru's mood, derived from today's pats and feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// No pats or feeds recorded today.
    Waiting,
    /// Between 1 and 3 interactions recorded today.
    Happy,
    /// Between 4 and 9 interactions recorded today.
    Purring,
    /// 10 or more interactions recorded today.
    Spoiled,
}

/// Errors returned when reading or persisting Haru's state file.
#[derive(Debug, Error)]
pub enum StateError {
    /// Failed to serialize state to JSON.
    #[error("failed to serialize state: {0}")]
    Serialize(#[from] serde_json::Error),
    /// State path exists but is not a regular file (for example, a symlink, directory, or FIFO).
    #[error("state path is not a regular file")]
    NotRegularFile,
    /// State file exceeds the maximum supported size.
    #[error("state file exceeds {max_bytes} bytes")]
    TooLarge {
        /// Maximum allowed file size in bytes.
        max_bytes: u64,
    },
    /// Failed to access, lock, read, or write the state file.
    #[error("failed to access state file: {0}")]
    Io(#[from] io::Error),
}

/// Persisted interaction counts for Haru. Dates use the `YYYY-MM-DD` format.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Most recent date Haru was visited (`YYYY-MM-DD`), or empty if never visited.
    #[serde(deserialize_with = "deserialize_last_seen")]
    pub last_seen: String,
    /// Number of pats recorded on `last_seen`.
    pub pats_today: u64,
    /// Number of feeds recorded on `last_seen`.
    pub feeds_today: u64,
    /// Total pats recorded across all days.
    pub total_pats: u64,
    /// Total feeds recorded across all days.
    pub total_feeds: u64,
}

impl State {
    /// Returns the updated state after applying `visit` on `today`.
    ///
    /// Resets daily counters when `today` differs from `last_seen` and increments the matching
    /// daily and total counters with saturation.
    #[must_use]
    pub fn record_visit(&self, today: &str, visit: VisitKind) -> Self {
        let (mut pats_today, mut feeds_today) = if self.last_seen == today {
            (self.pats_today, self.feeds_today)
        } else {
            (0, 0)
        };
        let (mut total_pats, mut total_feeds) = (self.total_pats, self.total_feeds);
        match visit {
            VisitKind::Pat => {
                pats_today = pats_today.saturating_add(1);
                total_pats = total_pats.saturating_add(1);
            }
            VisitKind::Feed => {
                feeds_today = feeds_today.saturating_add(1);
                total_feeds = total_feeds.saturating_add(1);
            }
            VisitKind::Summon => {}
        }

        Self {
            last_seen: today.to_owned(),
            pats_today,
            feeds_today,
            total_pats,
            total_feeds,
        }
    }

    /// Returns a read-only projection of this state for `today`.
    ///
    /// Zeroes `pats_today` and `feeds_today` when `last_seen` differs from `today` while
    /// preserving `last_seen`, `total_pats`, and `total_feeds`.
    #[must_use]
    pub fn for_day(&self, today: &str) -> Self {
        if self.last_seen == today {
            return self.clone();
        }

        Self {
            last_seen: self.last_seen.clone(),
            pats_today: 0,
            feeds_today: 0,
            total_pats: self.total_pats,
            total_feeds: self.total_feeds,
        }
    }

    /// Derives Haru's mood from today's pats and feeds.
    #[must_use]
    pub const fn mood(&self) -> Mood {
        match self.pats_today.saturating_add(self.feeds_today) {
            0 => Mood::Waiting,
            1..=3 => Mood::Happy,
            4..=9 => Mood::Purring,
            _ => Mood::Spoiled,
        }
    }

    /// Loads state from `path`.
    ///
    /// Returns [`State::default`] if the file does not exist or contains invalid JSON.
    ///
    /// # Errors
    ///
    /// Returns [`StateError::NotRegularFile`] if `path` is not a regular file (including symlinks,
    /// directories, and FIFOs), [`StateError::TooLarge`] if the file exceeds 64 KiB, or
    /// [`StateError::Io`] on other read failures.
    pub fn load(path: &Path) -> Result<Self, StateError> {
        match fs::symlink_metadata(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err.into()),
            Ok(meta) if !meta.is_file() => return Err(StateError::NotRegularFile),
            Ok(_) => {}
        }

        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(StateError::NotRegularFile);
        }

        let mut bytes = Vec::new();
        file.take(MAX_STATE_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_STATE_FILE_BYTES {
            return Err(StateError::TooLarge {
                max_bytes: MAX_STATE_FILE_BYTES,
            });
        }

        Ok(serde_json::from_slice(&bytes).unwrap_or_default())
    }

    /// Loads `path`, applies `visit` for `today`, and persists the updated state under an
    /// exclusive sibling lock file so concurrent visits do not overwrite one another.
    ///
    /// Does not write to `path` if loading the existing file fails.
    ///
    /// # Errors
    ///
    /// Returns an error if locking, loading, serializing, or saving fails.
    pub fn record_visit_at(path: &Path, today: &str, visit: VisitKind) -> Result<Self, StateError> {
        let parent = ensure_parent_dir(path)?;
        let _lock = acquire_lock(parent)?;
        let next = Self::load(path)?.record_visit(today, visit);
        next.save(path)?;

        Ok(next)
    }

    /// Atomically persists state to `path` via a sibling temporary file and rename.
    ///
    /// # Errors
    ///
    /// Returns [`StateError::Serialize`] if serialization fails, or [`StateError::Io`] if
    /// creating the parent directory, writing the temporary file, or renaming it fails.
    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        let text = serde_json::to_string_pretty(self)?;
        let parent = ensure_parent_dir(path)?;
        let tmp = parent.join(format!(
            ".state.json.{}.{}.tmp",
            process::id(),
            fastrand::u64(..)
        ));
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        let write_result = file.write_all(text.as_bytes());
        drop(file);
        let result = write_result.and_then(|()| fs::rename(&tmp, path));
        if let Err(err) = result {
            drop(fs::remove_file(&tmp));
            return Err(err.into());
        }

        Ok(())
    }
}

fn ensure_parent_dir(path: &Path) -> io::Result<&Path> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => {
            fs::create_dir_all(dir)?;
            Ok(dir)
        }
        _ => Ok(Path::new(".")),
    }
}

fn acquire_lock(parent: &Path) -> Result<File, StateError> {
    let lock_path = parent.join(STATE_LOCK_FILENAME);
    if matches!(fs::symlink_metadata(&lock_path), Ok(meta) if !meta.is_file()) {
        return Err(StateError::NotRegularFile);
    }

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    if !lock_file.metadata()?.is_file() {
        return Err(StateError::NotRegularFile);
    }

    lock_file.lock()?;

    Ok(lock_file)
}

fn deserialize_last_seen<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    if value.is_empty() || is_iso_date(&value) {
        Ok(value)
    } else {
        Ok(String::new())
    }
}

fn is_iso_date(value: &str) -> bool {
    let &[y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = value.as_bytes() else {
        return false;
    };
    let Some(year) = parse_digits(&[y0, y1, y2, y3]) else {
        return false;
    };
    let Some(month) = parse_digits(&[m0, m1]) else {
        return false;
    };
    let Some(day) = parse_digits(&[d0, d1]) else {
        return false;
    };
    let is_leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return false,
    };

    year > 0 && (1..=max_day).contains(&day)
}

fn parse_digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0_u32, |acc, &byte| {
        byte.is_ascii_digit()
            .then(|| acc * 10 + u32::from(byte - b'0'))
    })
}

/// Returns the path to `state.json`, or `None` if no suitable home or state directory exists.
///
/// Prefers `XDG_STATE_HOME` when it is set to a non-empty absolute path so callers can override
/// the state location consistently across platforms.
#[must_use]
pub fn state_file_path() -> Option<PathBuf> {
    let xdg_state_home = env::var_os("XDG_STATE_HOME");
    resolve_state_path(xdg_state_home.as_deref())
}

fn resolve_state_path(xdg_state_home: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(dir) = xdg_state_home
        && !dir.is_empty()
        && Path::new(dir).is_absolute()
    {
        return Some(Path::new(dir).join("haru").join("state.json"));
    }

    let dirs = ProjectDirs::from("cat", "haru", "haru")?;
    let dir = dirs.state_dir().unwrap_or_else(|| dirs.data_dir());
    Some(dir.join("state.json"))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn record_visit_handles_same_day_rollover_and_saturation() {
        let initial = State {
            last_seen: "2026-07-05".to_owned(),
            pats_today: 9,
            feeds_today: 4,
            total_pats: 20,
            total_feeds: 10,
        };

        let same_day = initial.record_visit("2026-07-05", VisitKind::Pat);
        assert_eq!(same_day.pats_today, 10);
        assert_eq!(same_day.feeds_today, 4);
        assert_eq!(same_day.total_pats, 21);
        assert_eq!(same_day.total_feeds, 10);

        let rolled_over = initial.record_visit("2026-07-06", VisitKind::Feed);
        assert_eq!(rolled_over.last_seen, "2026-07-06");
        assert_eq!(rolled_over.pats_today, 0);
        assert_eq!(rolled_over.feeds_today, 1);
        assert_eq!(rolled_over.total_pats, 20);
        assert_eq!(rolled_over.total_feeds, 11);

        let summoned = initial.record_visit("2026-07-06", VisitKind::Summon);
        assert_eq!(summoned.last_seen, "2026-07-06");
        assert_eq!(summoned.pats_today, 0);
        assert_eq!(summoned.feeds_today, 0);
        assert_eq!(summoned.total_pats, 20);
        assert_eq!(summoned.total_feeds, 10);

        let maxed = State {
            last_seen: "2026-07-06".to_owned(),
            pats_today: u64::MAX,
            feeds_today: u64::MAX,
            total_pats: u64::MAX,
            total_feeds: u64::MAX,
        };
        assert_eq!(maxed.record_visit("2026-07-06", VisitKind::Pat), maxed);
        assert_eq!(maxed.record_visit("2026-07-06", VisitKind::Feed), maxed);
    }

    #[test]
    fn for_day_projects_read_only_and_preserves_last_seen() {
        let seen = State {
            last_seen: "2026-07-05".to_owned(),
            pats_today: 5,
            feeds_today: 2,
            total_pats: 42,
            total_feeds: 9,
        };
        assert_eq!(seen.for_day("2026-07-05"), seen);
        assert_eq!(
            seen.for_day("2026-07-06"),
            State {
                last_seen: "2026-07-05".to_owned(),
                pats_today: 0,
                feeds_today: 0,
                total_pats: 42,
                total_feeds: 9,
            }
        );

        let never = State::default();
        assert_eq!(never.for_day("2026-07-06"), never);
    }

    #[test]
    fn mood_thresholds() {
        let mood = |pats: u64, feeds: u64| {
            State {
                pats_today: pats,
                feeds_today: feeds,
                ..State::default()
            }
            .mood()
        };

        assert_eq!(mood(0, 0), Mood::Waiting);
        assert_eq!(mood(1, 0), Mood::Happy);
        assert_eq!(mood(2, 1), Mood::Happy);
        assert_eq!(mood(3, 1), Mood::Purring);
        assert_eq!(mood(5, 4), Mood::Purring);
        assert_eq!(mood(6, 4), Mood::Spoiled);
        assert_eq!(mood(u64::MAX, u64::MAX), Mood::Spoiled);
    }

    #[test]
    fn save_and_load_round_trip_without_leftover_temp_files() {
        let dir = TempDir::new().unwrap();
        let nested = dir.path().join("nested");
        let path = nested.join("state.json");
        let state = State {
            last_seen: "2026-07-06".to_owned(),
            pats_today: 5,
            feeds_today: 1,
            total_pats: 42,
            total_feeds: 9,
        };

        state.save(&path).unwrap();
        assert_eq!(State::load(&path).unwrap(), state);

        let entries: Vec<_> = fs::read_dir(&nested)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsStr::new("state.json")]);
    }

    #[test]
    fn save_failure_cleans_up_temp_file() {
        let dir = TempDir::new().unwrap();
        let target_dir = dir.path().join("existing_dir");
        fs::create_dir(&target_dir).unwrap();

        let err = State::default().save(&target_dir).unwrap_err();
        assert!(matches!(err, StateError::Io(_)));

        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsStr::new("existing_dir")]);
    }

    #[test]
    fn load_handles_missing_malformed_partial_and_invalid_dates() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("missing.json");
        assert_eq!(State::load(&missing).unwrap(), State::default());

        let malformed = dir.path().join("malformed.json");
        fs::write(&malformed, "{not json").unwrap();
        assert_eq!(State::load(&malformed).unwrap(), State::default());

        let partial = dir.path().join("partial.json");
        fs::write(&partial, r#"{"total_pats": 7}"#).unwrap();
        assert_eq!(
            State::load(&partial).unwrap(),
            State {
                total_pats: 7,
                ..State::default()
            }
        );

        let escaped = dir.path().join("escaped.json");
        fs::write(
            &escaped,
            r#"{"last_seen": "2026-07-06\u001b[31m", "pats_today": 3, "total_pats": 5}"#,
        )
        .unwrap();
        assert_eq!(
            State::load(&escaped).unwrap(),
            State {
                last_seen: String::new(),
                pats_today: 3,
                total_pats: 5,
                ..State::default()
            }
        );

        for invalid in [
            "0000-01-01",
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-7-6",
        ] {
            let parsed: State =
                serde_json::from_str(&format!(r#"{{"last_seen": "{invalid}"}}"#)).unwrap();
            assert_eq!(parsed.last_seen, "", "expected {invalid} to be rejected");
        }
        let leap: State = serde_json::from_str(r#"{"last_seen": "2024-02-29"}"#).unwrap();
        assert_eq!(leap.last_seen, "2024-02-29");
    }

    #[test]
    fn load_and_record_visit_at_reject_oversized_and_non_regular_files() {
        let dir = TempDir::new().unwrap();

        let oversized = dir.path().join("oversized.json");
        let oversized_len = usize::try_from(MAX_STATE_FILE_BYTES + 1).unwrap();
        fs::write(&oversized, vec![b' '; oversized_len]).unwrap();
        assert!(matches!(
            State::load(&oversized),
            Err(StateError::TooLarge { .. })
        ));
        assert!(matches!(
            State::record_visit_at(&oversized, "2026-07-06", VisitKind::Pat),
            Err(StateError::TooLarge { .. })
        ));
        assert_eq!(
            fs::metadata(&oversized).unwrap().len(),
            MAX_STATE_FILE_BYTES + 1
        );

        let target_dir = dir.path().join("dir_target");
        fs::create_dir(&target_dir).unwrap();
        assert!(matches!(
            State::load(&target_dir),
            Err(StateError::NotRegularFile)
        ));

        #[cfg(unix)]
        {
            let real = dir.path().join("real.json");
            fs::write(&real, r#"{"total_pats": 9}"#).unwrap();
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(matches!(
                State::load(&link),
                Err(StateError::NotRegularFile)
            ));
            assert!(matches!(
                State::record_visit_at(&link, "2026-07-06", VisitKind::Pat),
                Err(StateError::NotRegularFile)
            ));
            assert_eq!(fs::read_to_string(&real).unwrap(), r#"{"total_pats": 9}"#);
        }
    }

    #[test]
    fn record_visit_at_serializes_concurrent_updates() {
        use std::thread;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("state.json");

        thread::scope(|scope| {
            for _ in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..10 {
                        State::record_visit_at(path, "2026-07-06", VisitKind::Pat).unwrap();
                    }
                });
            }
        });

        let saved = State::load(&path).unwrap();
        assert_eq!(saved.pats_today, 80);
        assert_eq!(saved.total_pats, 80);
    }

    #[test]
    fn resolve_state_path_handles_xdg_state_home() {
        let dir = TempDir::new().unwrap();
        let expected = dir.path().join("haru").join("state.json");
        assert_eq!(
            resolve_state_path(Some(dir.path().as_os_str())),
            Some(expected)
        );

        let fallback = resolve_state_path(None);
        assert_eq!(resolve_state_path(Some(OsStr::new(""))), fallback);
        assert_eq!(
            resolve_state_path(Some(OsStr::new("relative/state"))),
            fallback
        );
    }
}
