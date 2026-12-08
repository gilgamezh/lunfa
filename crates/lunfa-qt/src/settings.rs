//! The window's own preferences, kept in `<data root>/ui-settings.json`.
//!
//! Only the notification privacy level for now. Nothing in it is secret, and it's the same
//! for every server and account, so it sits at the data root, beside the per-server
//! directories (`lunfa_core::storage`). Once the app database exists (#28), settings move
//! there.
//!
//! Reading happens once at startup, before the window. Writing happens on a thread of its
//! own ([`Saver`]): slots run on the Qt thread and must not do I/O
//! (research/qt-bridges-best-practices.md §5).

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::notify::Privacy;

/// The file's name inside the data root.
pub(crate) const FILE_NAME: &str = "ui-settings.json";

/// What the file holds. Unknown keys are ignored and missing ones take their defaults, so
/// an older or newer Lunfa can read it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct UiSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notification_privacy: Option<String>,
}

/// The privacy level saved in `path`, or the default when there is none. A file that
/// can't be read or parsed is logged and ignored: the window must start either way.
pub(crate) fn load_privacy(path: &Path) -> Privacy {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Privacy::default(),
        Err(err) => {
            tracing::warn!(error = %err, "could not read the window settings; using defaults");
            return Privacy::default();
        }
    };
    let settings: UiSettings = match serde_json::from_str(&text) {
        Ok(settings) => settings,
        Err(err) => {
            tracing::warn!(error = %err, "the window settings are not valid; using defaults");
            return Privacy::default();
        }
    };
    match settings.notification_privacy.as_deref() {
        None => Privacy::default(),
        Some(name) => Privacy::from_name(name).unwrap_or_else(|| {
            tracing::warn!("unknown notification privacy level in the settings; using the default");
            Privacy::default()
        }),
    }
}

/// Writes `privacy` to `path`, keeping the other settings it knows. Writes a temporary file and
/// renames it over the old one, so a crash leaves the old file or the new, never half.
fn save_privacy(path: &Path, privacy: Privacy) -> Result<()> {
    let mut settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<UiSettings>(&text).ok())
        .unwrap_or_default();
    settings.notification_privacy = Some(privacy.as_str().to_owned());
    let text = serde_json::to_string_pretty(&settings).context("encoding the settings")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Saves settings on its own thread. Dropping it lets the thread finish the queued saves
/// and end.
#[derive(Debug)]
pub(crate) struct Saver {
    tx: mpsc::Sender<Privacy>,
}

impl Saver {
    /// Starts the thread that writes to `path`.
    ///
    /// # Errors
    ///
    /// When the thread can't be started.
    pub(crate) fn start(path: PathBuf) -> Result<(Self, std::thread::JoinHandle<()>)> {
        let (tx, rx) = mpsc::channel::<Privacy>();
        let thread = std::thread::Builder::new()
            .name("lunfa-settings".to_owned())
            .spawn(move || {
                while let Ok(mut privacy) = rx.recv() {
                    // Only the newest of a burst of changes matters.
                    while let Ok(newer) = rx.try_recv() {
                        privacy = newer;
                    }
                    if let Err(err) = save_privacy(&path, privacy) {
                        tracing::warn!("could not save the window settings: {err:#}");
                    }
                }
            })
            .context("could not start the settings thread")?;
        Ok((Self { tx }, thread))
    }

    /// Queues a save. Never blocks.
    pub(crate) fn save(&self, privacy: Privacy) {
        if self.tx.send(privacy).is_err() {
            tracing::warn!("the settings thread is gone; the setting was not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_level_is_read_back_over_an_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        assert_eq!(load_privacy(&path), Privacy::NameAndMessage, "no file yet");
        std::fs::write(&path, r#"{"future_key": 1}"#).unwrap();
        save_privacy(&path, Privacy::NameOnly).unwrap();
        assert_eq!(load_privacy(&path), Privacy::NameOnly);
        // UiSettings doesn't know `future_key`, so it isn't kept; reading still works.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"name_only\""), "{text}");
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn a_bad_file_or_level_falls_back_to_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load_privacy(&path), Privacy::default());
        std::fs::write(&path, r#"{"notification_privacy": "loud"}"#).unwrap();
        assert_eq!(load_privacy(&path), Privacy::default());
        // A bad file is replaced by the next save.
        save_privacy(&path, Privacy::Nothing).unwrap();
        assert_eq!(load_privacy(&path), Privacy::Nothing);
    }

    #[test]
    fn the_saver_writes_the_newest_level_and_ends_when_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(FILE_NAME);
        let (saver, thread) = Saver::start(path.clone()).unwrap();
        saver.save(Privacy::NameOnly);
        saver.save(Privacy::Nothing);
        drop(saver);
        thread.join().unwrap();
        assert_eq!(load_privacy(&path), Privacy::Nothing);
    }
}
