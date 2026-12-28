//! Floating ACP file changes inbox, live-disk diff comparison, similarity
//! filtering, and external editor launch resolution.

mod input;
pub mod model;
mod render;
#[cfg(test)]
mod tests;
pub mod ui;

pub use ui::{
    BarSummary, CellRole, ChangesInbox, EditLaunch, FileMode, InboxAction, InboxSpan,
    RenderedInbox,
};
