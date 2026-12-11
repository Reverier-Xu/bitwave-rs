//! Built-in lyrics providers.
//!
//! The registry does not know these modules exist; they are only named in
//! [`crate::lyrics::register_builtin`].

mod embedded;
mod local;
mod netease;

pub use embedded::EmbeddedLyricsProvider;
pub use local::LocalLyricsProvider;
pub use netease::NeteaseLyricsProvider;
