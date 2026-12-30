//! Pictures, video and sound, read by ffmpeg as a child process that writes to a pipe.
//!
//! What a file is comes from [`Kind::of`](super::kind::Kind::of), and ffmpeg is told to read it as
//! that and nothing else: left to guess it would follow a playlist to other files.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use qxtui::Size;
use qxtui::core::Cancel;
use qxtui::terminal::pictures::{Frames, Wait};

use super::kind::Format;
use super::tool::{self, Failed, Limits};

const UNREADABLE: &str = "no picture in it that ffmpeg can read";

/// What ffmpeg calls the reader of a format.
fn demuxer(format: Format) -> &'static str {
    match format {
        Format::Png => "png_pipe",
        Format::Jpeg => "jpeg_pipe",
        Format::Webp => "webp_pipe",
        Format::Bmp => "bmp_pipe",
        Format::Tiff => "tiff_pipe",
        Format::Ico => "ico",
        Format::Psd => "psd_pipe",
        Format::Jxl => "jpegxl_pipe",
        Format::Svg => "svg_pipe",
        Format::Gif => "gif",
        Format::Matroska => "matroska",
        Format::Mp4 | Format::Avif | Format::Heif => "mov",
        Format::Avi => "avi",
        Format::MpegTs => "mpegts",
        Format::Mp3 => "mp3",
        Format::Flac => "flac",
        Format::Wav => "wav",
        Format::Ogg => "ogg",
        Format::Aac => "aac",
    }
}

/// One decoding, which can be ended and paused from the frame thread.
#[derive(Default)]
pub struct Run {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    child: Option<Child>,
    stopped: bool,
    paused: bool,
    /// Seconds into the video of the frame shown last.
    at: f64,
}

impl Run {
    pub fn new(paused: bool, at: f64) -> Arc<Self> {
        let run = Self::default();
        {
            let mut state = run.state();
            state.paused = paused;
            state.at = at;
        }
        Arc::new(run)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the child at once, and whoever waits for this.
    pub fn stop(&self) {
        let mut state = self.state();
        state.stopped = true;
        end(state.child.take());
        self.changed.notify_all();
    }

    /// Answers whether it is paused now.
    pub fn toggle(&self) -> bool {
        let mut state = self.state();
        state.paused = !state.paused;
        self.changed.notify_all();
        state.paused
    }

    pub fn paused(&self) -> bool {
        self.state().paused
    }

    pub fn at(&self) -> f64 {
        self.state().at
    }

    /// Starts `command` as the child of this run and answers its output.
    fn start(&self, command: &mut Command) -> Result<ChildStdout, Failed> {
        let mut state = self.state();
        if state.stopped {
            return Err(Failed::Cancelled);
        }
        end(state.child.take());
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Failed::Missing("ffmpeg"),
                _ => Failed::Because(format!("ffmpeg: {error}")),
            })?;
        let out = child.stdout.take().expect("asked for a pipe");
        state.child = Some(child);
        Ok(out)
    }

    /// Takes in the child that has said all it had to.
    fn finish(&self) {
        let child = self.state().child.take();
        if let Some(mut child) = child {
            _ = child.wait();
        }
    }
}

fn end(child: Option<Child>) {
    if let Some(mut child) = child {
        _ = child.kill();
        _ = child.wait();
    }
}

/// `file:` keeps a name from being read as an option or as another protocol.
fn input(command: &mut Command, format: Format, path: &Path) {
    let mut url = OsString::from("file:");
    url.push(path);
    command.args(["-protocol_whitelist", "file", "-f", demuxer(format), "-i"]).arg(url);
}

/// What there is in a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// The moving picture, else the picture, else a song's cover.
    pub picture: Option<Look>,
    /// Seconds; `None` for what has no length.
    pub length: Option<f64>,
    pub sound: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// As it is to be seen: turned and stretched as the file says.
    pub width: f64,
    pub height: f64,
    /// Frames a second; `None` when it doesn't move.
    pub rate: Option<f64>,
}

fn ratio(text: &str, between: char) -> Option<f64> {
    let (a, b) = text.split_once(between)?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0.0 && b > 0.0).then(|| a / b)
}

pub fn probe(path: &Path, format: Format, cancel: &Cancel) -> Result<Info, Failed> {
    let entries = "stream=codec_type,width,height,sample_aspect_ratio,avg_frame_rate\
                   :stream_disposition=attached_pic:stream_side_data=rotation\
                   :frame_side_data=rotation\
                   :format=duration:format_tags=title,artist,album";
    let arguments = |command: &mut Command| {
        // a photo's turn is on its frame, not on its stream
        command.args(["-v", "error", "-read_intervals", "%+#1"]);
        command.args(["-show_entries", entries, "-of", "default"]);
        input(command, format, path);
    };
    let limits = Limits { bytes: 1 << 20, ..Limits::default() };
    let said = tool::output("ffprobe", arguments, limits, cancel)?;
    Ok(read_probe(&String::from_utf8_lossy(&said), format))
}

/// ffprobe writes a part per stream and one for the whole file, a `key=value` a line.
fn read_probe(said: &str, format: Format) -> Info {
    let mut info = Info::default();
    for part in said.split("[/STREAM]") {
        let value = |key: &str| {
            let mut values = part.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('='));
            values.next().map(str::trim).filter(|v| !v.is_empty() && *v != "N/A")
        };
        let number = |key| value(key).and_then(|v| v.parse::<f64>().ok());
        match value("codec_type") {
            Some("audio") => info.sound = true,
            Some("video") => {
                let cover = value("DISPOSITION:attached_pic") == Some("1");
                let moves = info.picture.is_some_and(|picture| picture.rate.is_some());
                let (Some(mut width), Some(mut height)) = (number("width"), number("height"))
                else {
                    continue;
                };
                if moves || (cover && info.picture.is_some()) || width < 1.0 || height < 1.0 {
                    continue;
                }
                width *= value("sample_aspect_ratio").and_then(|v| ratio(v, ':')).unwrap_or(1.0);
                if number("rotation").is_some_and(|t| (t.abs() % 180.0 - 90.0).abs() < 1.0) {
                    std::mem::swap(&mut width, &mut height);
                }
                let rate = value("avg_frame_rate").and_then(|v| ratio(v, '/')).unwrap_or(25.0);
                let rate = (!cover && moving(format)).then_some(rate);
                info.picture = Some(Look { width, height, rate });
            }
            _ => {
                info.length = number("duration").filter(|_| moving(format) || info.sound);
                let tag = |key| value(key).map(str::to_owned);
                info.title = tag("TAG:title").or_else(|| tag("TAG:TITLE"));
                info.artist = tag("TAG:artist").or_else(|| tag("TAG:ARTIST"));
                info.album = tag("TAG:album").or_else(|| tag("TAG:ALBUM"));
            }
        }
    }
    info
}

fn moving(format: Format) -> bool {
    use Format::{Avi, Gif, Matroska, Mp4, MpegTs, Ogg};
    matches!(format, Avi | Gif | Matroska | MpegTs | Mp4 | Ogg)
}

/// Where a picture goes: the cells it takes, the pixels made for them, and how many of those
/// the picture itself covers. The rest is see-through.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub cells: Size,
    pub pixels: Size,
    pub image: Size,
}

pub fn fit(look: &Look, room: Size, cell: Size, limit: Option<Size>) -> Fit {
    let cell = if cell.w > 0 && cell.h > 0 { cell } else { Size::new(8, 16) };
    let (wide, high) = (f64::from(room.w * cell.w), f64::from(room.h * cell.h));
    let scale = (wide / look.width).min(high / look.height);
    let image = (look.width * scale, look.height * scale);
    let cells = Size::new(
        ((image.0 / f64::from(cell.w) - 0.01).ceil() as i32).clamp(1, room.w.max(1)),
        ((image.1 / f64::from(cell.h) - 0.01).ceil() as i32).clamp(1, room.h.max(1)),
    );
    let pixels = (f64::from(cells.w * cell.w), f64::from(cells.h * cell.h));
    let shrink = limit.map_or(1.0, |most| {
        (f64::from(most.w) / pixels.0).min(f64::from(most.h) / pixels.1).min(1.0)
    });
    let whole = |v: f64| ((v * shrink) as i32).max(1);
    let image = Size::new(whole(image.0), whole(image.1));
    Fit {
        cells,
        pixels: Size::new(whole(pixels.0).max(image.w), whole(pixels.1).max(image.h)),
        image,
    }
}

/// ffmpeg writing frames of `fit.pixels`, four bytes a pixel, the picture in their middle.
fn decoder(format: Format, path: &Path, fit: Fit, from: f64, rate: Option<f64>) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error"]);
    if from > 0.0 {
        // half a frame early: rounding must not step past the frame wanted
        let from = (from - rate.map_or(0.0, |rate| 0.5 / rate)).max(0.0);
        command.args(["-ss", &format!("{from:.3}")]);
    }
    input(&mut command, format, path);
    let steady = rate.map_or_else(String::new, |rate| format!("fps={rate:.4},"));
    let filter = format!(
        "{steady}scale={}:{},format=rgba,pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black@0",
        fit.image.w, fit.image.h, fit.pixels.w, fit.pixels.h
    );
    command.args(["-map", "0:v:0", "-vf", &filter]);
    if rate.is_none() {
        command.args(["-frames:v", "1"]);
    }
    command.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    command
}

/// A PNG of the picture, a frame of the video or the song's cover, `side` pixels at most and
/// never larger than it is.
pub fn small(
    path: &Path,
    format: Format,
    side: i32,
    limits: Limits,
    cancel: &Cancel,
) -> Result<Vec<u8>, Failed> {
    let filter = format!(
        "scale='min(iw,{side})':'min(ih,{side})':force_original_aspect_ratio=decrease,format=rgba"
    );
    let shot = |from: Option<&str>| {
        let arguments = |command: &mut Command| {
            command.args(["-nostdin", "-v", "error"]);
            if let Some(from) = from {
                command.args(["-ss", from]);
            }
            input(command, format, path);
            command.args(["-map", "0:v:0", "-vf", &filter, "-frames:v", "1"]);
            command.args(["-f", "image2pipe", "-c:v", "png", "pipe:1"]);
        };
        let png = tool::output("ffmpeg", arguments, limits, cancel)?;
        if png.is_empty() { Err(Failed::Because(UNREADABLE.into())) } else { Ok(png) }
    };
    if moving(format) && format != Format::Gif {
        // many begin in black; one that is shorter has its first frame
        match shot(Some("3")) {
            Err(Failed::Because(_)) => {}
            other => return other,
        }
    }
    shot(None)
}

/// The PNG's middle filling `size`, four bytes a pixel.
pub fn cover(png: Arc<[u8]>, size: Size, cancel: &Cancel) -> Result<Vec<u8>, Failed> {
    let Size { w, h } = size;
    let filter =
        format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},format=rgba");
    let arguments = |command: &mut Command| {
        command.args(["-v", "error", "-protocol_whitelist", "pipe", "-f", "png_pipe"]);
        command.args(["-i", "pipe:0", "-vf", &filter, "-frames:v", "1"]);
        command.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    };
    let limits = Limits { bytes: bytes(size), ..Limits::default() };
    let pixels = tool::piped("ffmpeg", arguments, png, limits, cancel)?;
    if pixels.len() == bytes(size) { Ok(pixels) } else { Err(Failed::Because(UNREADABLE.into())) }
}

fn bytes(size: Size) -> usize {
    size.w as usize * size.h as usize * 4
}

pub fn still(run: &Run, format: Format, path: &Path, fit: Fit) -> Result<Vec<u8>, Failed> {
    let mut out = run.start(&mut decoder(format, path, fit, 0.0, None))?;
    let mut pixels = vec![0; bytes(fit.pixels)];
    let read = out.read_exact(&mut pixels);
    run.finish();
    read.map_err(|_| Failed::Because(UNREADABLE.into()))?;
    Ok(pixels)
}

/// Hands `frames` the video at its own pace until it ends or the run is stopped.
pub fn play(
    run: &Run,
    format: Format,
    path: &Path,
    fit: Fit,
    rate: f64,
    mut frames: Frames,
) -> Result<(), Failed> {
    let from = run.at();
    let mut out = run.start(&mut decoder(format, path, fit, from, Some(rate)))?;
    let step = Duration::from_secs_f64(1.0 / rate);
    let stride = fit.pixels.w as usize * 4;
    let mut next = vec![0; bytes(fit.pixels)];
    let mut shown = next.clone();
    let (mut count, mut unshown) = (0u32, false);
    let mut due = Instant::now();
    let mut put = due;
    loop {
        if out.read_exact(&mut next).is_err() {
            break;
        }
        std::mem::swap(&mut next, &mut shown);
        let mut state = run.state();
        loop {
            if state.stopped {
                return Ok(());
            }
            let now = Instant::now();
            if now >= due {
                break;
            }
            state = run
                .changed
                .wait_timeout(state, due - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.at = from + f64::from(count) / rate;
        let paused = state.paused;
        drop(state);
        let now = Instant::now();
        // a frame that is late is left out, but never all of them
        unshown = true;
        if paused || now < due + step * 2 || now - put > Duration::from_millis(100) {
            unshown = !frames.put(&shown, stride);
            put = now;
        }
        count += 1;
        due += step;
        if now > due + Duration::from_millis(500) {
            due = now;
        }
        if run.paused() {
            insist(run, &mut frames, &shown, stride, &mut unshown);
            let mut state = run.state();
            while state.paused && !state.stopped {
                state = run.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            due = Instant::now();
        }
    }
    run.finish();
    insist(run, &mut frames, &shown, stride, &mut unshown);
    if count == 0 && from == 0.0 {
        return Err(Failed::Because(UNREADABLE.into()));
    }
    Ok(())
}

/// The frame that stays on the screen has to get there.
fn insist(run: &Run, frames: &mut Frames, pixels: &[u8], stride: usize, unshown: &mut bool) {
    while *unshown && !run.state().stopped {
        if frames.wait(Duration::from_millis(20)) == Wait::Over {
            return;
        }
        *unshown = !frames.put(pixels, stride);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_is_seen_as_it_is_turned() {
        let said = "[STREAM]\ncodec_type=video\nwidth=1920\nheight=1080\n\
                    sample_aspect_ratio=1:1\navg_frame_rate=30000/1001\n\
                    DISPOSITION:attached_pic=0\n[SIDE_DATA]\nrotation=-90\n[/SIDE_DATA]\n\
                    [/STREAM]\n[STREAM]\ncodec_type=audio\navg_frame_rate=0/0\n[/STREAM]\n\
                    [FORMAT]\nduration=12.500000\nTAG:title=Sea\n[/FORMAT]\n";
        let info = read_probe(said, Format::Mp4);
        let look = info.picture.expect("a picture");
        assert_eq!((look.width, look.height), (1080.0, 1920.0));
        assert!((look.rate.expect("it moves") - 29.97).abs() < 0.01);
        assert_eq!((info.length, info.sound), (Some(12.5), true));
        assert_eq!(info.title.as_deref(), Some("Sea"));
    }

    #[test]
    fn a_cover_does_not_move_and_a_picture_has_no_length() {
        let said = "[STREAM]\ncodec_type=audio\n[/STREAM]\n[STREAM]\ncodec_type=video\n\
                    width=600\nheight=600\nsample_aspect_ratio=N/A\navg_frame_rate=0/0\n\
                    DISPOSITION:attached_pic=1\n[/STREAM]\n\
                    [FORMAT]\nduration=200.1\nTAG:ARTIST=Her\n[/FORMAT]\n";
        let info = read_probe(said, Format::Flac);
        assert_eq!(info.picture, Some(Look { width: 600.0, height: 600.0, rate: None }));
        assert_eq!((info.length, info.artist.as_deref()), (Some(200.1), Some("Her")));

        let said = "[STREAM]\ncodec_type=video\nwidth=40\nheight=30\navg_frame_rate=25/1\n\
                    [/STREAM]\n[FORMAT]\nduration=0.040000\n[/FORMAT]\n";
        let info = read_probe(said, Format::Png);
        assert_eq!(info.picture, Some(Look { width: 40.0, height: 30.0, rate: None }));
        assert_eq!(info.length, None);
    }

    #[test]
    fn a_small_picture_fills_the_size_asked_for() {
        let red = |command: &mut Command| {
            command.args(["-v", "error", "-f", "lavfi", "-i", "color=c=red:s=8x2"]);
            command.args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);
        };
        let png = tool::output("ffmpeg", red, Limits::default(), &Cancel::default()).unwrap();
        let pixels = cover(png.into(), Size::new(6, 4), &Cancel::default()).unwrap();
        assert_eq!(pixels.len(), 6 * 4 * 4);
        assert!(pixels[0] > 200 && pixels[1] < 40 && pixels[3] == 255);
        let broken = cover([1, 2, 3].into(), Size::new(6, 4), &Cancel::default());
        assert!(broken.is_err());
    }

    #[test]
    fn a_picture_fills_the_room_one_way_and_keeps_its_shape() {
        let look = Look { width: 200.0, height: 100.0, rate: None };
        let fit = fit(&look, Size::new(40, 40), Size::new(10, 20), None);
        assert_eq!(fit.cells, Size::new(40, 10));
        assert_eq!((fit.pixels, fit.image), (Size::new(400, 200), Size::new(400, 200)));
    }
}
