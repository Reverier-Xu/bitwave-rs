mod actions;
mod app;
mod assets;
mod i18n;
pub mod library;
pub mod lyrics;
mod media;
mod theme;
mod ui;

use woocraft::{
  CombinedSource, EmbeddedSource, TitleBar,
  gpui::{App, Bounds, KeyBinding, Size as GpuiSize, WindowBounds, WindowOptions, px},
  init, register_icon,
};

use crate::actions::{Quit, ToggleSidebar};

fn main() {
  let assets = CombinedSource::new()
    .with(woocraft::Assets)
    .with(EmbeddedSource::<assets::Assets>::new());

  woocraft::gpui_platform::application()
    .with_assets(assets)
    .run(|cx: &mut App| {
      init(cx);
      i18n::init();
      theme::apply_system(cx);
      register_icon("bitwave", "icons/bitwave.svg");

      let startup = app::StartupOptions::from_args();
      cx.bind_keys([
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-q", Quit, None),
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
