//! Showing a file without opening it, and thumbnails.
//!
//! [`Preview`] is a widget that shows any file: tell it which with [`Preview::show`], and which
//! ones may come next with [`Preview::ahead`]. It reads and decodes in jobs of its own, so
//! nothing here waits on a disk. [`Thumbs`] makes the small pictures of a list or a grid, for
//! jobs of the app's; they are shared with the desktop's other programs.

mod alone;
pub mod code;
mod find;
mod header;
pub mod kind;
mod load;
pub mod media;
pub mod play;
mod prose;
pub mod scroll;
mod stage;
pub mod text;
pub mod thumbs;
pub mod tool;
mod view;

pub use alone::view;
pub use kind::Kind;
pub use thumbs::{Edge, Thumb, Thumbs};
pub use tool::Failed;
pub use view::{Facts, Preview, PreviewEvent, Types};
