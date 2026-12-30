//! The rings as they change: one video that a thread of its own paints, from what it shows
//! to what it is to show. The picture is never taken away, so nothing flashes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use qxtui::Size;
use qxtui::terminal::pictures::{Frames, Wait};

use super::arcs::Arc;
use super::paint::{Dial, Slice, Window, paint};

/// Into a folder, or out of it.
const ZOOM: Duration = Duration::from_millis(220);
/// To the sizes a count brought: as long as the view waits between two of them.
pub(super) const GROW: Duration = Duration::from_millis(250);
/// To what the pointer is on.
pub(super) const LIGHT: Duration = Duration::from_millis(150);

/// A way through one layout: between all of it and what lies below one of its arcs.
pub(super) struct Way {
    pub slices: Vec<Slice>,
    pub arc: Arc,
    /// Towards them, or back to the whole.
    pub inwards: bool,
}

impl Way {
    fn window(&self, time: f64) -> Window {
        let part = eased(time);
        Window::towards(&self.arc, if self.inwards { part } else { 1.0 - part })
    }
}

/// Slow away and slow to stop.
fn eased(time: f64) -> f64 {
    let time = time.clamp(0.0, 1.0);
    time * time * (3.0 - 2.0 * time)
}

pub(super) enum Change {
    /// Over to the new slices in this long.
    Over(Duration),
    /// Through a folder first; the new slices are what it ends on.
    Zoom(Way),
}

struct Order {
    slices: Vec<Slice>,
    dial: Dial,
    change: Change,
}

/// The video the rings are drawn into.
trait Screen: Send + 'static {
    /// Asks for another size, which may take a rest to be there.
    fn resize(&mut self, size: Size);
    /// The size a picture put now is shown at.
    fn size(&self) -> Size;
    fn wait(&mut self, limit: Duration) -> Wait;
    fn put(&mut self, pixels: &[u8], stride: usize) -> bool;
}

impl Screen for Frames {
    fn resize(&mut self, size: Size) {
        Frames::resize(self, size);
    }

    fn size(&self) -> Size {
        Frames::size(self)
    }

    fn wait(&mut self, limit: Duration) -> Wait {
        Frames::wait(self, limit)
    }

    fn put(&mut self, pixels: &[u8], stride: usize) -> bool {
        Frames::put(self, pixels, stride)
    }
}

/// How long after a resize the video is looked at closely for its new size.
const SETTLING: Duration = Duration::from_secs(1);

/// The hand on the thread that paints. Dropped, the thread ends.
pub(super) struct Painter(Sender<Order>);

impl Painter {
    /// Puts the first picture into `frames` at once.
    pub fn start(frames: Frames, slices: Vec<Slice>, dial: Dial) -> Self {
        Self::on(frames, slices, dial)
    }

    fn on(mut frames: impl Screen, slices: Vec<Slice>, dial: Dial) -> Self {
        let drawn = put(&mut frames, &paint(&slices, dial, Window::WHOLE), dial);
        let (send, orders) = mpsc::channel();
        thread::spawn(move || run(frames, &orders, slices, dial, drawn));
        Self(send)
    }

    pub fn show(&self, slices: Vec<Slice>, dial: Dial, change: Change) {
        // the thread is only gone once the picture is
        let _ = self.0.send(Order { slices, dial, change });
    }
}

/// The size the picture is shown at, or None where it was not taken.
fn put(frames: &mut impl Screen, pixels: &[u8], dial: Dial) -> Option<Size> {
    let shown = frames.size();
    let taken = dial.width > 0 && dial.height > 0 && frames.put(pixels, dial.width as usize * 4);
    taken.then_some(shown)
}

/// What is on the way to the screen.
struct Motion {
    from: Vec<Slice>,
    zoom: Option<Way>,
    began: Instant,
    lasts: Duration,
}

impl Motion {
    fn time(&self) -> f64 {
        self.began.elapsed().as_secs_f64() / self.lasts.as_secs_f64().max(0.001)
    }

    /// The picture at this moment, on the way to `to`.
    fn pixels(&self, to: &[Slice], dial: Dial, time: f64) -> Vec<u8> {
        if let Some(way) = &self.zoom
            && time < 1.0
        {
            return paint(&way.slices, dial, way.window(time));
        }
        if time >= 1.0 {
            return paint(to, dial, Window::WHOLE);
        }
        match between(&self.from, to, eased(time) as f32) {
            Some(slices) => paint(&slices, dial, Window::WHOLE),
            // pieces that change places would cross each other: the one picture fades into the other
            None => {
                let mut pixels = paint(&self.from, dial, Window::WHOLE);
                fade(&mut pixels, &paint(to, dial, Window::WHOLE), eased(time));
                pixels
            }
        }
    }
}

fn run(
    mut frames: impl Screen,
    orders: &Receiver<Order>,
    mut to: Vec<Slice>,
    mut dial: Dial,
    mut drawn: Option<Size>,
) {
    let mut motion: Option<Motion> = None;
    let mut resized: Option<Instant> = None;
    loop {
        let order = match &motion {
            None => {
                let settling = resized.is_some_and(|at| at.elapsed() < SETTLING);
                let rest = Duration::from_millis(if settling { 20 } else { 500 });
                match orders.recv_timeout(rest) {
                    Ok(order) => Some(order),
                    Err(RecvTimeoutError::Disconnected) => return,
                    // a terminal that lost the frame gets it again
                    Err(RecvTimeoutError::Timeout) => {
                        match frames.wait(Duration::ZERO) {
                            Wait::Over => return,
                            // what was drawn went into a video of the old size, scaled
                            Wait::Draw if drawn != Some(frames.size()) => {
                                let pixels = paint(&to, dial, Window::WHOLE);
                                drawn = put(&mut frames, &pixels, dial);
                            }
                            _ => {}
                        }
                        continue;
                    }
                }
            }
            Some(_) => match orders.try_recv() {
                Ok(order) => Some(order),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            },
        };
        if let Some(order) = order {
            if order.dial != dial {
                dial = order.dial;
                frames.resize(Size::new(dial.width, dial.height));
                resized = Some(Instant::now());
                to = order.slices;
                motion = Some(Motion {
                    from: to.clone(),
                    zoom: None,
                    began: Instant::now(),
                    lasts: Duration::ZERO,
                });
                continue;
            }
            match (order.change, &mut motion) {
                // news while going through a folder only changes where it ends
                (Change::Over(_), Some(m)) if m.zoom.is_some() && m.time() < 1.0 => {}
                (Change::Over(lasts), m) => {
                    let from = match m {
                        Some(m) if m.zoom.is_none() => {
                            let time = m.time();
                            match between(&m.from, &to, eased(time) as f32) {
                                Some(now) if time < 1.0 => now,
                                _ => to.clone(),
                            }
                        }
                        _ => to.clone(),
                    };
                    *m = Some(Motion { from, zoom: None, began: Instant::now(), lasts });
                }
                (Change::Zoom(way), m) => {
                    let from = to.clone();
                    *m = Some(Motion { from, zoom: Some(way), began: Instant::now(), lasts: ZOOM });
                }
            }
            to = order.slices;
        }
        let Some(m) = &motion else { continue };
        match frames.wait(Duration::from_millis(8)) {
            Wait::Over => return,
            Wait::Draw => {}
            Wait::Hidden | Wait::Late => continue,
        }
        let time = m.time();
        drawn = put(&mut frames, &m.pixels(&to, dial, time), dial);
        if time >= 1.0 {
            motion = None;
        }
    }
}

/// The slices `part` of the way from one set to the other: each piece slides to its new
/// place, a new one opens and a gone one closes. None where pieces would pass each other.
fn between(from: &[Slice], to: &[Slice], part: f32) -> Option<Vec<Slice>> {
    let old: std::collections::HashMap<u64, usize> =
        from.iter().enumerate().map(|(n, s)| (s.id, n)).collect();
    // which old piece each new one was, in an order that must have stayed
    let mut kept: Vec<Option<usize>> = vec![None; from.len()];
    let mut was = Vec::with_capacity(to.len());
    let mut last = (0, 0);
    for (m, new) in to.iter().enumerate() {
        let n = old.get(&new.id).copied().filter(|&n| from[n].ring == new.ring);
        if let Some(n) = n {
            if (new.ring, n) < last {
                return None;
            }
            last = (new.ring, n);
            kept[n] = Some(m);
        }
        was.push(n);
    }
    let shut = |slice: &Slice, at: f64| Slice {
        from: at,
        to: at,
        push: [0.0; 2],
        raised: 0.0,
        ..slice.clone()
    };
    let mut out = Vec::with_capacity(to.len());
    for (m, new) in to.iter().enumerate() {
        let start = match was[m] {
            Some(n) => from[n].clone(),
            None => {
                // it opens before the next that stays, behind all that close
                let next = (m + 1..to.len()).take_while(|&k| to[k].ring == new.ring);
                let next = next.filter_map(|k| was[k]).next().map(|n| from[n].from);
                let end = || from.iter().rfind(|o| o.ring == new.ring).map(|o| o.to);
                shut(new, next.or_else(end).unwrap_or(new.from))
            }
        };
        out.push(start.towards(new, part));
    }
    for (n, gone) in from.iter().enumerate().filter(|(n, _)| kept[*n].is_none()) {
        // it closes behind the one that stays before it
        let before = (0..n).rev().take_while(|&k| from[k].ring == gone.ring);
        let before = before.filter_map(|k| kept[k]).next().map(|m| to[m].to);
        let start = || to.iter().find(|s| s.ring == gone.ring).map(|s| s.from);
        let at = before.or_else(start).unwrap_or(gone.from);
        out.push(gone.towards(&shut(gone, at), part));
    }
    out.sort_by(|a, b| a.ring.cmp(&b.ring).then(a.from.total_cmp(&b.from)));
    Some(out)
}

/// `pixels` turned `part` of the way into `into`, weighed by how solid each is.
fn fade(pixels: &mut [u8], into: &[u8], part: f64) {
    let part = (part * 256.0) as u32;
    for (a, b) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(into.as_chunks::<4>().0) {
        let (from, to) = (u32::from(a[3]) * (256 - part), u32::from(b[3]) * part);
        let both = from + to;
        if both == 0 {
            continue;
        }
        for c in 0..3 {
            a[c] = ((u32::from(a[c]) * from + u32::from(b[c]) * to) / both) as u8;
        }
        a[3] = (both >> 8) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(id: u64, from: f64, to: f64) -> Slice {
        Slice { id, ring: 0, from, to, colour: [200, 100, 0], push: [0.0; 2], raised: 0.0 }
    }

    /// A video that takes a new size only after a rest, and notes what it was put at.
    struct Slow {
        size: Size,
        asked: Option<(Size, Instant)>,
        /// The size shown at and the picture's own, in bytes a row, of each put.
        puts: Sender<(Size, usize)>,
    }

    impl Screen for Slow {
        fn resize(&mut self, size: Size) {
            self.asked = Some((size, Instant::now()));
        }

        fn size(&self) -> Size {
            self.size
        }

        fn wait(&mut self, limit: Duration) -> Wait {
            thread::sleep(limit);
            if let Some((size, at)) = self.asked
                && at.elapsed() >= Duration::from_millis(100)
            {
                (self.size, self.asked) = (size, None);
            }
            Wait::Draw
        }

        fn put(&mut self, _pixels: &[u8], stride: usize) -> bool {
            self.puts.send((self.size, stride)).is_ok()
        }
    }

    #[test]
    fn after_a_resize_the_rings_are_drawn_again_once_the_video_has_the_size() {
        let (puts, taken) = mpsc::channel();
        let (old, new) = (Dial::fit(200, 200), Dial::fit(300, 300));
        let screen = Slow { size: Size::new(200, 200), asked: None, puts };
        let painter = Painter::on(screen, Vec::new(), old);
        painter.show(Vec::new(), new, Change::Over(LIGHT));
        let sharp = (Size::new(300, 300), 300 * 4);
        let wait = Duration::from_secs(5);
        while taken.recv_timeout(wait).expect("a picture of the new size") != sharp {}
    }

    #[test]
    fn pieces_slide_open_and_close_but_never_pass_each_other() {
        let old = [slice(1, 0.0, 0.5), slice(2, 0.5, 1.0)];
        let new = [slice(1, 0.0, 0.7), slice(3, 0.7, 1.0)];
        let half = between(&old, &new, 0.5).unwrap();
        let at = |id| half.iter().find(|s| s.id == id).map(|s| (s.from, s.to)).unwrap();
        assert_eq!(at(1), (0.0, 0.6));
        assert_eq!(at(2), (0.6, 0.85), "closes behind the one before it");
        assert_eq!(at(3), (0.85, 1.0), "opens behind what closes");
        let swapped = [slice(2, 0.0, 0.5), slice(1, 0.5, 1.0)];
        assert_eq!(between(&old, &swapped, 0.5), None);
    }
}
