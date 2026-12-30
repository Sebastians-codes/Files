//! What a file is, as far as its name tells: the word, the sign and the colour it is shown with.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use qxtui::Color;
use qxtui::core::canvas::Sign;
use qxtui::core::theme::Theme;
use qxtui::text::syntax::TokenKind;

use crate::read;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Picture,
    Video,
    Sound,
    Archive,
    Code,
    Pdf,
    Text,
    Settings,
    File,
    /// A link that leads nowhere.
    Broken,
    /// A pipe, socket or device.
    Special,
}

impl Kind {
    pub fn of(kind: read::Kind, name: &OsStr) -> Kind {
        match kind {
            read::Kind::Folder => return Kind::Folder,
            read::Kind::Broken => return Kind::Broken,
            read::Kind::Pipe | read::Kind::Socket | read::Kind::Block | read::Kind::Char => {
                return Kind::Special;
            }
            read::Kind::File | read::Kind::Unknown => {}
        }
        let name = name.as_bytes();
        let ending = match name.iter().rposition(|&b| b == b'.') {
            Some(at) if at > 0 && name.len() - at <= 8 => name[at + 1..].to_ascii_lowercase(),
            _ => return Kind::File,
        };
        match ending.as_slice() {
            b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"svg" | b"avif" | b"bmp" | b"heic" => {
                Kind::Picture
            }
            b"mp4" | b"mkv" | b"webm" | b"mov" | b"avi" | b"m4v" => Kind::Video,
            b"mp3" | b"flac" | b"ogg" | b"opus" | b"wav" | b"m4a" => Kind::Sound,
            b"zip" | b"tar" | b"gz" | b"xz" | b"zst" | b"bz2" | b"7z" | b"rar" => Kind::Archive,
            b"pdf" => Kind::Pdf,
            b"md" | b"txt" | b"log" => Kind::Text,
            b"rs" | b"c" | b"h" | b"cpp" | b"cs" | b"py" | b"js" | b"ts" | b"go" | b"java"
            | b"lua" | b"sh" | b"html" | b"css" => Kind::Code,
            b"toml" | b"json" | b"yaml" | b"yml" | b"ini" | b"conf" | b"xml" => Kind::Settings,
            _ => Kind::File,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::Picture => "Picture",
            Kind::Video => "Video",
            Kind::Sound => "Audio",
            Kind::Archive => "Archive",
            Kind::Code => "Code",
            Kind::Pdf => "PDF",
            Kind::Text => "Text",
            Kind::Settings => "Settings",
            Kind::File => "File",
            Kind::Broken => "Broken link",
            Kind::Special => "Special",
        }
    }

    pub fn sign(self) -> Sign {
        match self {
            Kind::Folder => Sign::Folder,
            Kind::Picture => Sign::Picture,
            Kind::Video => Sign::Film,
            Kind::Sound => Sign::Music,
            Kind::Archive => Sign::Archive,
            Kind::Code => Sign::Code,
            Kind::Pdf => Sign::Pdf,
            Kind::Text => Sign::Text,
            Kind::Settings => Sign::Settings,
            Kind::Broken => Sign::Warning,
            Kind::File | Kind::Special => Sign::File,
        }
    }

    /// Where the cell is too small for the sign: a character of its own for each.
    pub fn letter(self) -> &'static str {
        match self {
            Kind::Folder => "■",
            Kind::Picture => "▨",
            Kind::Video => "▶",
            Kind::Sound => "♪",
            Kind::Archive => "▣",
            Kind::Code => "λ",
            Kind::Pdf => "¶",
            Kind::Text => "≡",
            Kind::Settings => "*",
            Kind::File => "·",
            Kind::Broken => "!",
            Kind::Special => "◇",
        }
    }

    pub fn colour(self, theme: &Theme) -> Color {
        match self {
            Kind::Folder => theme.accent,
            Kind::Picture => theme.success,
            Kind::Video => theme.syntax_color(TokenKind::Function),
            Kind::Sound => theme.warning,
            Kind::Archive => theme.syntax_color(TokenKind::Keyword),
            Kind::Code => theme.syntax_color(TokenKind::Type),
            Kind::Pdf | Kind::Broken => theme.danger,
            Kind::Text => theme.text,
            Kind::Settings | Kind::File | Kind::Special => theme.dim,
        }
    }
}
