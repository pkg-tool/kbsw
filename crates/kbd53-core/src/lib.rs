//! Keyboard layouts, word segmentation and dictionary-based text correction.

#![forbid(unsafe_code)]

pub mod buffer;
pub mod detector;
pub mod event;
pub mod layout;
pub mod replacement;
pub mod rules;

pub use buffer::{KeystrokeBuffer, Word};
pub use detector::{Decision, Detector};
pub use event::{EventKind, KeyEvent, ModState, RawKeyEvent};
pub use layout::{Layout, LayoutId, LayoutMap};
pub use replacement::{ReplacementPlan, ReplacementUnit};
pub use rules::best_layout_for_replacement_units;
