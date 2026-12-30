//! What a job makes of a file, before anything of it is on the screen.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use qxtui::core::Cancel;
use qxtui::text::markdown::Document;
use qxtui::text::syntax::Language;

use super::contents::Contents;
use super::kind::{self, Format, HEAD, Kind};
use super::pdf::{self, Paper};
use super::prose;
use super::text::{MOST, Text};
use super::thumbs::{Edge, Thumb, Thumbs};
use super::tool::Failed;
use super::view::{Facts, Types};

/// How much of a long text is shown at once; the rest follows.
const FIRST: usize = 1 << 20;

pub struct Looked {
    pub facts: Facts,
    pub body: Body,
}

pub enum Body {
    /// `whole` unless there is more of it to be read with [`rest`].
    Text {
        text: Arc<Text>,
        language: Option<Arc<Language>>,
        whole: bool,
    },
    Prose(Document),
    /// What a decoder has to open, and the small picture there is of it already.
    Media {
        format: Format,
        small: Option<Thumb>,
    },
    Paper {
        paper: Paper,
        contents: Option<Contents>,
        /// The small picture there is of its first page already.
        small: Option<Thumb>,
    },
    Nothing(&'static str),
}

pub fn look(
    path: &Path,
    types: &Types,
    thumbs: &Thumbs,
    cancel: &Cancel,
) -> Result<Looked, Failed> {
    let about = fs::metadata(path)?;
    let mime = types(path);
    let mut facts = Facts {
        path: path.to_owned(),
        kind: Kind::Empty,
        mime,
        size: about.len(),
        modified: about.modified().ok(),
        content: Vec::new(),
    };
    // a pipe or a device would never end, or do something
    if !about.is_file() {
        let what = if about.is_dir() { "A folder" } else { "Not a file with content" };
        return Ok(Looked { facts, body: Body::Nothing(what) });
    }
    let mut file = File::open(path)?;
    let mut bytes = Vec::with_capacity(HEAD);
    (&mut file).take(HEAD as u64).read_to_end(&mut bytes)?;
    facts.kind = Kind::of(&facts.mime, &bytes);
    let body = match facts.kind {
        Kind::Empty => Body::Nothing("Empty"),
        Kind::Text | Kind::Markdown | Kind::Html => {
            file.take((FIRST - HEAD) as u64).read_to_end(&mut bytes)?;
            let whole = bytes.len() < FIRST || about.len() <= FIRST as u64;
            if !whole && let Some(end) = bytes.iter().rposition(|&byte| byte == b'\n') {
                bytes.truncate(end + 1);
            }
            let text = Text::read(bytes);
            facts.content = said(&text, whole);
            if facts.kind == Kind::Markdown && whole {
                Body::Prose(prose::read(text.all()))
            } else {
                let name = path.file_name().unwrap_or_default();
                let language = kind::language(name, text.line(0));
                Body::Text { text: Arc::new(text), language, whole }
            }
        }
        Kind::Picture(format) | Kind::Video(format) | Kind::Sound(format) => {
            Body::Media { format, small: small(path, thumbs) }
        }
        Kind::Pdf => {
            let (paper, chapters) = thread::scope(|scope| {
                let chapters = scope.spawn(|| pdf::contents(path, cancel));
                (pdf::read(path, cancel), chapters.join())
            });
            let paper = paper?;
            facts.content = vec![counted(paper.pages.len(), "page")];
            facts.content.extend(paper.title.clone());
            // without its chapters it is as good to read
            let chapters = chapters.ok().and_then(Result::ok).unwrap_or_default();
            Body::Paper { paper, contents: Contents::new(chapters), small: small(path, thumbs) }
        }
        Kind::Epub | Kind::Archive | Kind::Font | Kind::Binary => {
            Body::Nothing("No preview for this kind of file")
        }
    };
    Ok(Looked { facts, body })
}

fn small(path: &Path, thumbs: &Thumbs) -> Option<Thumb> {
    [Edge::Large, Edge::Normal].into_iter().find_map(|edge| thumbs.cached(path, edge))
}

/// All of a long text, or as much of it as is ever shown, and what to say of it.
pub fn rest(path: &Path, cancel: &Cancel) -> Result<(Text, Vec<String>), Failed> {
    let mut file = File::open(path)?.take(MOST as u64 + 1);
    let mut bytes = Vec::new();
    while (&mut file).take(FIRST as u64 * 4).read_to_end(&mut bytes)? > 0 {
        if cancel.is_cancelled() {
            return Err(Failed::Cancelled);
        }
    }
    let whole = bytes.len() <= MOST;
    bytes.truncate(MOST);
    let text = Text::read(bytes);
    let said = said(&text, whole);
    Ok((text, said))
}

fn said(text: &Text, whole: bool) -> Vec<String> {
    let lines = counted(text.len(), "line");
    let first = if whole { lines } else { format!("the first {lines}") };
    std::iter::once(first).chain(text.encoding.map(str::to_owned)).collect()
}

fn counted(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-folders").join(name);
        _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn looked(path: &Path, mime: &'static str) -> Looked {
        let cache = path.parent().unwrap().join("cache");
        let types: Types = Arc::new(move |_: &Path| mime.to_owned());
        look(path, &types, &Thumbs::new(&cache), &Cancel::default()).unwrap()
    }

    #[test]
    fn a_long_text_comes_in_two_steps_and_the_first_ends_with_a_line() {
        let folder = folder("load-long");
        let path = folder.join("long.txt");
        let line = "some words that make a line\n";
        fs::write(&path, line.repeat(100_000)).unwrap();
        let Looked { facts, body } = looked(&path, "text/plain");
        let Body::Text { text, whole, .. } = body else { panic!("a text") };
        assert!(!whole && text.len() == FIRST / line.len());
        assert_eq!(text.line(text.len() - 1), line.trim_end());
        assert_eq!(facts.content, [format!("the first {} lines", text.len())]);
        let (text, said) = rest(&path, &Cancel::default()).unwrap();
        assert_eq!((text.len(), &said[..]), (100_000, &["100000 lines".to_owned()][..]));
        let given_up = Cancel::default();
        given_up.cancel();
        assert_eq!(rest(&path, &given_up).err(), Some(Failed::Cancelled));
    }

    #[test]
    fn each_kind_is_read_as_what_it_is() {
        let folder = folder("load-kinds");
        let file = |name: &str, content: &[u8]| {
            fs::write(folder.join(name), content).unwrap();
            folder.join(name)
        };
        let code = looked(&file("a.rs", b"fn main() {}\n"), "text/rust");
        assert!(matches!(code.body, Body::Text { language: Some(_), whole: true, .. }));
        let prose = looked(&file("a.md", b"# Hi\n"), "text/markdown");
        assert!(matches!(prose.body, Body::Prose(_)));
        let empty = looked(&file("none", b""), "text/plain");
        assert!(matches!(empty.body, Body::Nothing("Empty")));
        assert!(matches!(looked(&folder, "inode/directory").body, Body::Nothing("A folder")));
        // a name says nothing of what is read as a picture
        let fake = looked(&file("fake.png", b"just words\n"), "image/png");
        assert!(matches!(fake.body, Body::Text { .. }));
    }
}
