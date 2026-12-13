mod actions;
mod app;
mod assets;
mod i18n;
pub mod library;
pub mod lyrics;
pub mod media;
mod probe;
mod ui;

use woocraft::{
  CombinedSource, EmbeddedSource, Theme, TitleBar,
  gpui::{App, Bounds, KeyBinding, NoAction, Size as GpuiSize, WindowBounds, WindowOptions, px},
  init, register_icon,
};

use crate::actions::{
  NextTrack, PlayPause, PreviousTrack, Quit, TogglePlaybackMode, ToggleQueue, ToggleSettings,
  ToggleSidebar,
};

fn main() {
  let assets = CombinedSource::new()
    .with(woocraft::Assets)
    .with(EmbeddedSource::<assets::Assets>::new());

  woocraft::gpui_platform::application()
    .with_assets(assets)
    .run(|cx: &mut App| {
      init(cx);
      i18n::init();
      TitleBar::set_languages_override(i18n::language_ids(), cx);
      Theme::set_mode(cx.window_appearance().into(), cx);
      register_icon(assets::APP_ICON, "icons/bitwave.svg");

      let startup = app::StartupOptions::from_args();
      cx.bind_keys([
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-q", Quit, None),
        // Transport shortcuts. They are global, then explicitly unbound in
        // the editor context so a focused search field or dialog input keeps
        // Space and the Ctrl combinations for text editing.
        KeyBinding::new("space", PlayPause, None),
        KeyBinding::new("ctrl-left", PreviousTrack, None),
        KeyBinding::new("ctrl-right", NextTrack, None),
        KeyBinding::new("ctrl-u", ToggleQueue, None),
        KeyBinding::new("ctrl-m", TogglePlaybackMode, None),
        KeyBinding::new("ctrl-,", ToggleSettings, None),
        KeyBinding::new("space", NoAction, Some("editor")),
        KeyBinding::new("ctrl-left", NoAction, Some("editor")),
        KeyBinding::new("ctrl-right", NoAction, Some("editor")),
        KeyBinding::new("ctrl-u", NoAction, Some("editor")),
        KeyBinding::new("ctrl-m", NoAction, Some("editor")),
        KeyBinding::new("ctrl-,", NoAction, Some("editor")),
      ]);
      cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
      cx.activate(true);

      let bounds = Bounds::centered(None, GpuiSize::new(px(1100.), px(720.)), cx);
      cx.spawn(async move |cx| {
        let window = cx
          .open_window(
            WindowOptions {
              window_bounds: Some(WindowBounds::Windowed(bounds)),
              ..TitleBar::window_options()
            },
            move |window, cx| app::BitWaveWindow::new(window, cx, startup),
          )
          .await
          .expect("failed to open the Bit Wave window");

        window
          .update(cx, |_, window, _| {
            window.activate_window();
            window.set_window_title(&i18n::t("app.title"));
          })
          .expect("failed to initialize the Bit Wave window");
      })
      .detach();
    });
}
