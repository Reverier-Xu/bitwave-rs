use std::collections::HashMap;

use woocraft::{load_locale, translate};

/// Locale tables embedded into the binary. Only the locales listed here are
/// shipped with the application; woocraft's own component strings continue to
/// use its built-in translations.
const LOCALES: [(&str, &str); 4] = [
  ("en_US", include_str!("../locales/en-US.toml")),
  ("zh_CN", include_str!("../locales/zh-CN.toml")),
  ("zh_TW", include_str!("../locales/zh-TW.toml")),
  ("ja_JP", include_str!("../locales/ja-JP.toml")),
];

/// Registers the application's translations with woocraft.
///
/// Call this after [`woocraft::init`], which detects the active locale from the
/// environment.
pub fn init() {
  for (locale, source) in LOCALES {
    let translations: HashMap<String, String> =
      toml::from_str(source).expect("embedded locale files must be flat string tables");
    load_locale(locale, translations);
  }
}

/// The locale tags this application ships, in menu order.
pub fn language_ids() -> impl Iterator<Item = &'static str> {
  LOCALES.into_iter().map(|(locale, _)| locale)
}

/// Translates an application key in the active locale.
pub fn t(key: &str) -> String {
  translate(key)
}
