use super::*;

#[test]
fn shortcuts_change_from_the_settings_screen_and_are_saved() {
    let mut rig = Rig::demo();
    let saved = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&saved);
    rig.hub.on_settings_changed(Box::new(move |change| {
        if let Change::Shortcuts(overrides) = change {
            log.borrow_mut().push(overrides);
        }
    }));
    let (ctrl, shift) = (0x0400_0000, 0x0200_0000);
    let next = rig
        .hub
        .shortcut_ids
        .iter()
        .position(|id| id == "next_chat")
        .unwrap();
    // Ctrl held alone: still waiting.
    assert!(
        !rig.hub
            .press_shortcut_keys("next_chat".into(), 0x0100_0021, ctrl)
    );
    // A plain letter would type: refused, with why.
    assert!(rig.hub.press_shortcut_keys("next_chat".into(), 0x4b, shift));
    assert!(rig.hub.shortcut_note.contains("Ctrl or Alt"));
    assert!(saved.borrow().is_empty());
    // Ctrl+K: taken from search, which says so.
    assert!(rig.hub.press_shortcut_keys("next_chat".into(), 0x4b, ctrl));
    assert_eq!(rig.hub.shortcut_keys[next], "Ctrl+K");
    assert!(
        rig.hub.shortcut_note.contains("Search chats"),
        "{}",
        rig.hub.shortcut_note
    );
    assert_eq!(
        saved
            .borrow()
            .last()
            .unwrap()
            .get("next_chat")
            .map(String::as_str),
        Some("Ctrl+K")
    );
    rig.hub.turn_off_shortcut("close".into());
    assert_eq!(
        saved
            .borrow()
            .last()
            .unwrap()
            .get("close")
            .map(String::as_str),
        Some("")
    );
    rig.hub.reset_all_shortcuts();
    assert!(saved.borrow().last().unwrap().is_empty());
    assert_eq!(rig.hub.shortcut_keys, rig.hub.shortcut_defaults);
    rig.settle();
    rig.finish();
}
