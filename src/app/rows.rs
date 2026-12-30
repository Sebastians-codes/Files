//! What a click does in either view of the folder.

use qxtui::Point;
use qxtui::core::Cx;
use qxtui::terminal::MouseEvent;

use super::Files;
use super::model::Take;
use crate::settings;

/// A press on the entry `at`, or beside all of them. Answers whether it did something.
pub fn press(cx: &mut Cx<'_, Files, ()>, event: &MouseEvent, at: Option<usize>) -> bool {
    match (event.button, at) {
        (0, Some(at)) => {
            let how = match () {
                () if event.ctrl && event.shift => Take::AddRange,
                () if event.ctrl => Take::Toggle,
                () if event.shift => Take::Range,
                () => Take::One,
            };
            cx.app.listing_mut().take(at, how);
            let plain = !event.ctrl && !event.shift;
            if plain && cx.app.settings.clicks == settings::Clicks::One {
                cx.app.enter(&mut cx.ui);
            }
        }
        (1, Some(at)) => {
            let listing = cx.app.listing_mut();
            listing.point(at);
            cx.app.middle(&mut cx.ui);
        }
        (0, None) => cx.app.listing_mut().deselect(),
        (2, at) => {
            let listing = cx.app.listing_mut();
            match at {
                // a click on what is picked is about all of it
                Some(at) if listing.is_selected(at) => {
                    listing.point(at);
                }
                Some(at) => listing.take(at, Take::One),
                None => listing.deselect(),
            }
            cx.app.menu(&mut cx.ui, Point::new(event.x, event.y), at.is_some());
        }
        (8, _) => cx.app.back(&mut cx.ui),
        (9, _) => cx.app.forward(&mut cx.ui),
        _ => return false,
    }
    true
}
