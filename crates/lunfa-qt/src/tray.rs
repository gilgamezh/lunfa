//! The tray icon: Lunfa's mark, with an unread badge drawn on it.
//!
//! The icons are SVG files in the QML resources, `qml/Lunfa/icons/tray*.svg`: none, 1 to 9,
//! and "9+". QML picks one by the name [`icon_file`] gives, and the tooltip carries the exact
//! count. Fixed files rather than one SVG built per count as a `data:` URL, because
//! `Qt.labs.platform`'s `SystemTrayIcon` applies a changed `data:` icon only once (Qt
//! 6.10.1, checked 08/12/2026 against a StatusNotifierWatcher); file and `qrc:` icons
//! update. Signal Desktop ships the same set as PNGs. At ~22 px, two digits wouldn't be
//! readable anyway.
//!
//! This module writes the files: `UPDATE_TRAY_ICONS=1 cargo test -p lunfa-qt tray` after
//! changing the drawing, and a test fails while they differ. The mark is a placeholder
//! until Lunfa has a real icon.

/// The most a tray badge counts; more shows as "9+".
const BADGE_CAP: u32 = 9;

/// Lunfa's accent (`Theme.qml`, light) and danger red: the icon doesn't follow the theme,
/// since panels can be light or dark whatever the window is.
#[cfg(test)]
const ACCENT: &str = "#2b7bd6";
#[cfg(test)]
const BADGE: &str = "#d23f37";

/// The icon for `unread` unread messages, relative to `Main.qml` (resolve it in QML).
pub(crate) fn icon_file(unread: u32) -> String {
    format!("icons/{}.svg", icon_name(unread))
}

fn icon_name(unread: u32) -> String {
    match unread {
        0 => String::from("tray"),
        n if n > BADGE_CAP => format!("tray-{BADGE_CAP}plus"),
        n => format!("tray-{n}"),
    }
}

/// The drawing; only the test that writes the files needs it.
#[cfg(test)]
fn icon_svg(unread: u32) -> String {
    let mark = format!(
        r##"<rect x="4" y="4" width="56" height="56" rx="14" fill="{ACCENT}"/><path d="M24 16v28h18" stroke="#ffffff" stroke-width="7" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"##
    );
    let badge = match unread {
        0 => String::new(),
        n => {
            let (text, size) = if n > BADGE_CAP {
                (format!("{BADGE_CAP}+"), 19)
            } else {
                (n.to_string(), 24)
            };
            format!(
                r##"<circle cx="45" cy="19" r="18" fill="{BADGE}" stroke="#ffffff" stroke-width="3"/><text x="45" y="{y}" font-family="sans-serif" font-size="{size}" font-weight="bold" fill="#ffffff" text-anchor="middle">{text}</text>"##,
                y = 19 + size * 7 / 20,
            )
        }
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 64 64\">{mark}{badge}</svg>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_badge_counts_to_nine_then_says_nine_plus() {
        assert_eq!(icon_file(0), "icons/tray.svg");
        assert_eq!(icon_file(3), "icons/tray-3.svg");
        assert_eq!(icon_file(9), "icons/tray-9.svg");
        assert_eq!(icon_file(10), "icons/tray-9plus.svg");
        assert_eq!(icon_file(u32::MAX), "icons/tray-9plus.svg");
        assert!(
            !icon_svg(0).contains("<circle"),
            "no badge when all is read"
        );
        assert!(icon_svg(3).contains(">3</text>"));
        assert!(icon_svg(10).contains(">9+</text>"));
    }

    /// The committed icons are what this module draws. `UPDATE_TRAY_ICONS=1` rewrites them.
    #[test]
    fn the_committed_icons_match_the_drawing() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/qml/Lunfa");
        let update = std::env::var_os("UPDATE_TRAY_ICONS").is_some();
        let mut stale = Vec::new();
        for unread in 0..=BADGE_CAP + 1 {
            let path = dir.join(icon_file(unread));
            let want = icon_svg(unread);
            if update {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &want).unwrap();
            } else if std::fs::read_to_string(&path)
                .ok()
                // A Windows checkout may turn the line ending into CRLF.
                .map(|text| text.replace("\r\n", "\n"))
                .as_deref()
                != Some(want.as_str())
            {
                stale.push(path.display().to_string());
            }
        }
        assert!(
            stale.is_empty(),
            "stale tray icons (run UPDATE_TRAY_ICONS=1 cargo test -p lunfa-qt tray): {stale:?}"
        );
    }
}
