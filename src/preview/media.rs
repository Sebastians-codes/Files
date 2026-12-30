//! Pictures, video and sound, read by ffmpeg as a child process that writes to a pipe.
//!
//! What a file is comes from [`Kind::of`](super::kind::Kind::of), and ffmpeg is told to read it as
//! that and nothing else: left to guess it would follow a playlist to other files.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use qxtui::Size;
use qxtui::core::Cancel;

use super::header;
use super::kind::Format;
use super::tool::{self, Failed, Limits};

pub(super) const UNREADABLE: &str = "no picture in it that ffmpeg can read";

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

/// Has a photo read at a half, a quarter or an eighth of its size, as long as that is not less than
/// `least`: most of the work of reading a JPEG is left out then.
fn lighter(command: &mut Command, format: Format, look: &Look, least: (f64, f64)) {
    let times = (look.width / least.0).min(look.height / least.1);
    if format == Format::Jpeg && times >= 2.0 {
        command.args(["-lowres", &(times.log2() as u32).min(3).to_string()]);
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
    /// What there is to say of its sound, a name and a value each.
    pub details: Vec<(&'static str, String)>,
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
    match header::look(path, format) {
        Some(look) => Ok(Info { picture: Some(look), ..Info::default() }),
        None => ask_ffprobe(path, format, cancel),
    }
}

pub(super) fn ask_ffprobe(path: &Path, format: Format, cancel: &Cancel) -> Result<Info, Failed> {
    let entries = "stream=codec_type,width,height,sample_aspect_ratio,avg_frame_rate,\
                   codec_name,sample_rate,channels,bits_per_raw_sample,bits_per_sample\
                   :stream_disposition=attached_pic:stream_side_data=rotation\
                   :frame_side_data=rotation\
                   :stream_tags=title,artist,album,track,date,genre\
                   :format=duration,bit_rate:format_tags=title,artist,album,track,date,genre";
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
    let (mut made, mut heard) = (Vec::new(), Vec::new());
    let mut tags = Tags::default();
    for part in said.split("[/STREAM]") {
        let value = |key: &str| {
            let mut values = part.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('='));
            values.next().map(str::trim).filter(|v| !v.is_empty() && *v != "N/A")
        };
        let number = |key| value(key).and_then(|v| v.parse::<f64>().ok());
        match value("codec_type") {
            Some("audio") if info.sound => {}
            Some("audio") => {
                info.sound = true;
                (made, heard) = sound(value);
                // Ogg has them on the stream
                tags.read(value);
            }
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
                tags.read(value);
                let rate = number("bit_rate").filter(|rate| *rate >= 1000.0);
                made.extend(rate.map(|rate| format!("{:.0} kb/s", rate / 1000.0)));
            }
        }
    }
    if info.sound {
        let words = |words: Vec<String>| Some(words.join(" · ")).filter(|words| !words.is_empty());
        let named = NAMES.iter().zip(&tags.0).map(|((name, _), value)| (*name, value.clone()));
        let all = named.chain([("Format", words(made)), ("Sound", words(heard))]);
        info.details = all.filter_map(|(name, value)| Some((name, value?))).collect();
    }
    let [title, artist, album, ..] = tags.0;
    (info.title, info.artist, info.album) = (title, artist, album);
    info
}

/// The tags shown, by the names people and files have for them.
const NAMES: [(&str, &str); 6] = [
    ("Title", "title"),
    ("Artist", "artist"),
    ("Album", "album"),
    ("Track", "track"),
    ("Year", "date"),
    ("Genre", "genre"),
];

#[derive(Default)]
struct Tags([Option<String>; NAMES.len()]);

impl Tags {
    fn read<'a>(&mut self, value: impl Fn(&str) -> Option<&'a str>) {
        for ((_, key), tag) in NAMES.iter().zip(&mut self.0) {
            let read = value(&format!("TAG:{key}"));
            let read = read.or_else(|| value(&format!("TAG:{}", key.to_uppercase())));
            if let Some(read) = read {
                // a name may hold anything, also what would move the cursor
                *tag = Some(read.chars().filter(|c| !c.is_control()).collect());
            }
        }
    }
}

/// How a stream of sound is written, and what it holds: how often and how finely it was
/// measured, for how many ears.
fn sound<'a>(value: impl Fn(&str) -> Option<&'a str>) -> (Vec<String>, Vec<String>) {
    let codec = value("codec_name").map(|codec| match codec {
        codec if codec.starts_with("pcm_") => "PCM".to_owned(),
        "vorbis" => "Vorbis".to_owned(),
        "opus" => "Opus".to_owned(),
        codec => codec.to_uppercase(),
    });
    let rate = value("sample_rate").and_then(|rate| rate.parse::<f64>().ok());
    let rate = rate.map(|rate| format!("{} kHz", (rate / 100.0).round() / 10.0));
    let bits = value("bits_per_raw_sample").filter(|bits| *bits != "0");
    let bits = bits.or_else(|| value("bits_per_sample").filter(|bits| *bits != "0"));
    let bits = bits.map(|bits| format!("{bits} bit"));
    let channels = value("channels").map(|channels| match channels {
        "1" => "mono".to_owned(),
        "2" => "stereo".to_owned(),
        "6" => "5.1".to_owned(),
        "8" => "7.1".to_owned(),
        many => format!("{many} channels"),
    });
    (codec.into_iter().collect(), [rate, bits, channels].into_iter().flatten().collect())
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

/// Fits a picture into `room` cells, with at most as many pixels as `limit` where that is given.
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

/// ffmpeg writing frames of `fit.pixels`, four bytes a pixel, the picture in their middle: from
/// `from` seconds on so many a second, or only one.
pub(super) fn decoder(
    format: Format,
    path: &Path,
    look: Option<&Look>,
    fit: Fit,
    from: f64,
    rate: Option<f64>,
) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error"]);
    if from > 0.0 {
        // half a frame early: rounding must not step past the frame wanted
        let from = (from - rate.map_or(0.0, |rate| 0.5 / rate)).max(0.0);
        command.args(["-ss", &format!("{from:.3}")]);
    }
    if format == Format::Gif && rate.is_some() {
        // as often as the file says, mostly for ever
        command.args(["-ignore_loop", "0"]);
    }
    if let Some(look) = look {
        let least = (f64::from(fit.image.w), f64::from(fit.image.h));
        lighter(&mut command, format, look, least);
    }
    input(&mut command, format, path);
    let steady = rate.map_or_else(String::new, |rate| format!("fps={rate:.4}:start_time=0,"));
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

/// ffmpeg writing the sound from `from` seconds on: two channels of 16 bits, 48000 times a
/// second.
pub(super) fn hearer(format: Format, path: &Path, from: f64) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error"]);
    if from > 0.0 {
        command.args(["-ss", &format!("{from:.3}")]);
    }
    input(&mut command, format, path);
    // sound that begins after the picture has silence put before it
    command.args(["-map", "0:a:0", "-vn", "-af", "aresample=async=1:first_pts=0"]);
    command.args(["-f", "s16le", "-ac", "2", "-ar", "48000", "pipe:1"]);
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
    let look = header::look(path, format);
    let shot = |from: Option<&str>| {
        let arguments = |command: &mut Command| {
            command.args(["-nostdin", "-v", "error"]);
            if let Some(from) = from {
                command.args(["-ss", from]);
            }
            if let Some(look) = &look {
                let shrink = (f64::from(side) / look.width.max(look.height)).min(1.0);
                lighter(command, format, look, (look.width * shrink, look.height * shrink));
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

/// The picture's pixels for `fit`, of a video the frame at `at` seconds.
pub fn still(
    path: &Path,
    format: Format,
    look: &Look,
    fit: Fit,
    at: f64,
    cancel: &Cancel,
) -> Result<Vec<u8>, Failed> {
    let bytes = fit.pixels.w as usize * fit.pixels.h as usize * 4;
    let command =
        |command: &mut Command| *command = decoder(format, path, Some(look), fit, at, None);
    let mut pixels = tool::output("ffmpeg", command, Limits::default(), cancel)?;
    if pixels.len() < bytes {
        return Err(Failed::Because(UNREADABLE.into()));
    }
    pixels.truncate(bytes);
    Ok(pixels)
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
        let said = "[STREAM]\ncodec_name=flac\ncodec_type=audio\nsample_rate=44100\n\
                    channels=2\nbits_per_sample=0\nbits_per_raw_sample=24\n[/STREAM]\n\
                    [STREAM]\ncodec_type=video\nTAG:title=The cover\nwidth=600\nheight=600\nsample_aspect_ratio=N/A\navg_frame_rate=0/0\n\
                    DISPOSITION:attached_pic=1\n[/STREAM]\n\
                    [FORMAT]\nduration=200.1\nbit_rate=912345\nTAG:ARTIST=Her\n[/FORMAT]\n";
        let info = read_probe(said, Format::Flac);
        assert_eq!(info.picture, Some(Look { width: 600.0, height: 600.0, rate: None }));
        assert_eq!((info.length, info.artist.as_deref()), (Some(200.1), Some("Her")));
        let made = ("Format", "FLAC · 912 kb/s".to_owned());
        let heard = ("Sound", "44.1 kHz · 24 bit · stereo".to_owned());
        let details = [("Artist", "Her".to_owned()), made, heard];
        assert_eq!((info.title, &info.details[..]), (None, &details[..]));

        let said = "[STREAM]\ncodec_type=video\nwidth=40\nheight=30\navg_frame_rate=25/1\n\
                    [/STREAM]\n[FORMAT]\nduration=0.040000\n[/FORMAT]\n";
        let info = read_probe(said, Format::Png);
        assert_eq!(info.picture, Some(Look { width: 40.0, height: 30.0, rate: None }));
        assert_eq!(info.length, None);
    }

    #[test]
    fn a_picture_fills_the_room_one_way_and_keeps_its_shape() {
        let look = Look { width: 200.0, height: 100.0, rate: None };
        let fit = fit(&look, Size::new(40, 40), Size::new(10, 20), None);
        assert_eq!(fit.cells, Size::new(40, 10));
        assert_eq!((fit.pixels, fit.image), (Size::new(400, 200), Size::new(400, 200)));
    }
}
