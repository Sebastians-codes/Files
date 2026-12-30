//! Reading folders: sorting, filtering, watching, sizes and search.
//!
//! [`Folder::open`] reads a folder on threads of its own and keeps it up to date until it is
//! dropped. Each time there is something new to show it calls `send` with a [`Shown`]: the rows
//! as they are to be drawn, sorted and filtered already. The window only swaps the one it has:
//!
//! ```no_run
//! # use files::read::{Folder, Look, Shown};
//! # struct Msg(Shown);
//! # fn post(_: Msg) {}
//! let folder = Folder::open("/usr/bin", Look::default(), |shown| post(Msg(shown)));
//! folder.set_look(Look { filter: "zip".into(), ..Look::default() });
//! ```
//!
//! With QxTui, `send` is `let sender = ui.sender(); move |s| sender.post(Msg::Shown(pane, s))`.

mod entry;
mod folder;
mod key;
mod look;
mod stat;
mod watch;

pub use entry::{Entry, Facts, Id, Kind};
pub use folder::{Folder, Shown, State};
pub use look::{Filter, Look, Sort};
pub(crate) use watch::{Watch, watch as watch_folder};
