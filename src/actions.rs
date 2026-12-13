//! Application actions shared by the title-bar menu and keyboard bindings.

use woocraft::{gpui, gpui::actions};

actions!(
  bitwave,
  [
    OpenMedia,
    ToggleSidebar,
    Quit,
    ToggleQueue,
    TogglePlaybackMode,
    PreviousTrack,
    PlayPause,
    NextTrack,
    ToggleSettings,
  ]
);

#[cfg(test)]
mod tests {
  use super::PlayPause;
  use woocraft::gpui::{KeyBinding, KeyContext, Keymap, Keystroke, NoAction};

  #[test]
  fn transport_shortcuts_leave_text_editing_alone() {
    let bindings = [
      KeyBinding::new("space", PlayPause, None),
      KeyBinding::new("space", NoAction, Some("editor")),
    ];
    let mut keymap = Keymap::default();
    keymap.add_bindings(bindings);
    let space = Keystroke::parse("space").unwrap();
    for key in [
      "space",
      "ctrl-left",
      "ctrl-right",
      "ctrl-u",
      "ctrl-m",
      "ctrl-,",
    ] {
      assert!(Keystroke::parse(key).is_ok(), "{key} parses as a keystroke");
    }

    let editor = [KeyContext::parse("editor").unwrap()];
    assert!(
      keymap
        .bindings_for_input(std::slice::from_ref(&space), &editor)
        .0
        .is_empty(),
      "Space must reach the focused text input"
    );

    let app = [KeyContext::parse("BitWave").unwrap()];
    assert_eq!(
      keymap
        .bindings_for_input(std::slice::from_ref(&space), &app)
        .0
        .len(),
      1,
      "Space toggles playback outside text editing"
    );
  }
}
