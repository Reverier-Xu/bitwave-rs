//! Async lyrics provider registry.
//!
//! Providers are registered dynamically and ordered by descending priority.
//! The registry is the only place that iterates providers; callers never match
//! on a provider kind or hold a hard-coded list. Adding a provider means
//! registering it, nothing else.

use std::{future::Future, pin::Pin};

use anyhow::Result;

use super::{Lyrics, LyricsRequest};

/// A boxed provider future. Providers are dyn-compatible without requiring an
/// async-trait dependency.
pub type ProviderFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<Lyrics>>> + Send + 'a>>;

/// A lyrics source.
///
/// `accepts` should be cheap and synchronous; the actual I/O belongs in
/// `fetch`, which is awaited by the registry off the UI thread.
pub trait LyricsProvider: Send + Sync {
  /// Display name shown as the lyric source, e.g. `LRC`, `Embedded`, or a
  /// service name. The UI treats it as opaque text.
  fn name(&self) -> &'static str;

  /// Higher priorities are queried first.
  fn priority(&self) -> i32;

  /// Whether this provider could handle the request. Returning `true` is only
  /// a hint; `fetch` may still return `Ok(None)` so the registry falls
  /// through to the next provider.
  fn accepts(&self, request: &LyricsRequest) -> bool;

  /// Fetches lyrics without blocking the UI thread.
  fn fetch<'a>(&'a self, request: &'a LyricsRequest) -> ProviderFuture<'a>;
}

/// A dynamic, priority-ordered set of providers.
#[derive(Default)]
pub struct LyricsRegistry {
  providers: Vec<Box<dyn LyricsProvider>>,
}

impl LyricsRegistry {
  pub fn new() -> Self {
    Self::default()
  }

  /// Registers a provider and keeps the registry ordered by priority.
  pub fn register(&mut self, provider: impl LyricsProvider + 'static) {
    self.providers.push(Box::new(provider));
    // Stable sort: providers with equal priority keep registration order.
    self
      .providers
      .sort_by_key(|provider| std::cmp::Reverse(provider.priority()));
  }

  /// Tries providers in priority order until one returns lyrics.
  ///
  /// `Ok(None)` means every provider answered and none had lyrics; an error
  /// means at least one source could not be consulted, which the UI shows as a
  /// load failure instead of pretending the track has no lyrics.
  pub async fn resolve(&self, request: &LyricsRequest) -> Result<Option<Lyrics>> {
    let mut failure: Option<anyhow::Error> = None;
    for provider in &self.providers {
      if !provider.accepts(request) {
        continue;
      }
      match provider.fetch(request).await {
        Ok(Some(lyrics)) => return Ok(Some(lyrics)),
        Ok(None) => {}
        Err(error) => {
          tracing::warn!(
            provider = provider.name(),
            %error,
            "lyrics provider failed; trying the next provider"
          );
          failure = Some(error.context(format!("{} lyrics request failed", provider.name())));
        }
      }
    }
    match failure {
      Some(error) => Err(error),
      None => Ok(None),
    }
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::{LyricsProvider, LyricsRegistry, ProviderFuture};
  use crate::lyrics::{Lyrics, LyricsRequest};

  struct Mock {
    name: &'static str,
    priority: i32,
    accepted: bool,
    result: Option<&'static str>,
    fail: bool,
  }

  impl LyricsProvider for Mock {
    fn name(&self) -> &'static str {
      self.name
    }

    fn priority(&self) -> i32 {
      self.priority
    }

    fn accepts(&self, _: &LyricsRequest) -> bool {
      self.accepted
    }

    fn fetch<'a>(&'a self, _: &'a LyricsRequest) -> ProviderFuture<'a> {
      Box::pin(async move {
        if self.fail {
          anyhow::bail!("mock failure");
        }
        Ok(
          self
            .result
            .map(|_| Lyrics::parse("[00:01.00]Found", None, self.name).expect("mock lyrics")),
        )
      })
    }
  }

  fn request() -> LyricsRequest {
    LyricsRequest {
      path: PathBuf::from("/tmp/song.flac"),
      title: Some("Song".into()),
      artist: Some("Artist".into()),
      album: None,
    }
  }

  #[test]
  fn higher_priority_wins() {
    let mut registry = LyricsRegistry::new();
    registry.register(Mock {
      name: "low",
      priority: 1,
      accepted: true,
      result: Some("low"),
      fail: false,
    });
    registry.register(Mock {
      name: "high",
      priority: 10,
      accepted: true,
      result: Some("high"),
      fail: false,
    });
    let lyrics = smol::block_on(registry.resolve(&request()))
      .expect("resolution")
      .expect("lyrics");
    assert_eq!(lyrics.source(), "high");
  }

  #[test]
  fn falls_through_missing_and_failed_providers() {
    let mut registry = LyricsRegistry::new();
    registry.register(Mock {
      name: "missing",
      priority: 30,
      accepted: true,
      result: None,
      fail: false,
    });
    registry.register(Mock {
      name: "broken",
      priority: 20,
      accepted: true,
      result: None,
      fail: true,
    });
    registry.register(Mock {
      name: "fallback",
      priority: 10,
      accepted: true,
      result: Some("fallback"),
      fail: false,
    });
    let lyrics = smol::block_on(registry.resolve(&request()))
      .expect("resolution")
      .expect("fallback");
    assert_eq!(lyrics.source(), "fallback");
  }

  #[test]
  fn skips_providers_that_do_not_accept() {
    let mut registry = LyricsRegistry::new();
    registry.register(Mock {
      name: "unrelated",
      priority: 30,
      accepted: false,
      result: Some("unrelated"),
      fail: false,
    });
    registry.register(Mock {
      name: "accepted",
      priority: 10,
      accepted: true,
      result: Some("accepted"),
      fail: false,
    });
    let lyrics = smol::block_on(registry.resolve(&request()))
      .expect("resolution")
      .expect("accepted");
    assert_eq!(lyrics.source(), "accepted");
  }

  #[test]
  fn reports_a_failure_when_no_provider_could_be_consulted() {
    let mut registry = LyricsRegistry::new();
    registry.register(Mock {
      name: "broken",
      priority: 10,
      accepted: true,
      result: None,
      fail: true,
    });
    let result = smol::block_on(registry.resolve(&request()));
    assert!(result.is_err());
  }
}
