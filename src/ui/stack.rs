//! Z-stack container for video overlays.
//!
//! Every child occupies the same bounds as the stack and is painted in
//! insertion order, so later children sit above earlier ones.

use woocraft::gpui::{Div, IntoElement, ParentElement as _, Styled as _, div};

/// A full-size layer stack.
pub struct Stack {
  root: Div,
}

impl Default for Stack {
  fn default() -> Self {
    Self {
      root: div().relative().size_full(),
    }
  }
}

impl Stack {
  /// Creates an empty stack.
  pub fn new() -> Self {
    Self::default()
  }

  /// Adds a layer above the existing children.
  pub fn child(mut self, child: impl IntoElement) -> Self {
    self.root = self
      .root
      .child(div().absolute().top_0().left_0().size_full().child(child));
    self
  }
}

impl IntoElement for Stack {
  type Element = Div;

  fn into_element(self) -> Self::Element {
    self.root
  }
}
