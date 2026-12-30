//! The rings on their way from one folder to another: painted at half size by a thread of
//! their own, straight into a video.

use std::thread;
use std::time::{Duration, Instant};

use qxtui::Size;
use qxtui::terminal::pictures::{Frames, Wait};

use super::arcs::Arc;
use super::paint::{Dial, Window, paint};

pub(super) const LASTS: Duration = Duration::from_millis(220);

/// A way through one layout: between all of it and what lies below one of its arcs.
pub(super) struct Way {
    pub arcs: Vec<Arc>,
    pub colours: Vec<[u8; 3]>,
    /// The arc whose pieces fill the circle at one end.
    pub arc: Arc,
    /// Towards them, or back to the whole.
    pub inwards: bool,
}

impl Way {
    pub fn window(&self, time: f64) -> Window {
        let time = time.clamp(0.0, 1.0);
        // slow away and slow to stop
        let eased = time * time * (3.0 - 2.0 * time);
        Window::towards(&self.arc, if self.inwards { eased } else { 1.0 - eased })
    }

    fn pixels(&self, dial: Dial, time: f64) -> Vec<u8> {
        paint(&self.arcs, &self.colours, dial, self.window(time))
    }
}

/// Half as large in both directions, in the same place.
pub(super) fn half(dial: Dial) -> Dial {
    Dial {
        width: dial.width / 2,
        height: dial.height / 2,
        middle: dial.middle / 2.0,
        ring: dial.ring / 2.0,
        scale: dial.scale / 2.0,
    }
}

/// Puts the way's first frame into `frames` and the rest from a thread of its own, which
/// ends with the way or when the video is dropped.
pub(super) fn run(mut frames: Frames, way: Way, dial: Dial) {
    let size = Size::new(dial.width, dial.height);
    let stride = size.w as usize * 4;
    frames.put(&way.pixels(dial, 0.0), stride);
    thread::spawn(move || {
        let from = Instant::now();
        // a terminal that shows nothing must not keep the thread
        while from.elapsed() < LASTS * 3 {
            match frames.wait(Duration::from_millis(8)) {
                Wait::Over => return,
                Wait::Draw => {}
                Wait::Hidden | Wait::Late => continue,
            }
            let time = from.elapsed().as_secs_f64() / LASTS.as_secs_f64();
            frames.put(&way.pixels(dial, time), stride);
            if time >= 1.0 {
                return;
            }
        }
    });
}
