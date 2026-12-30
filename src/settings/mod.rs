//! What can be set about views and behaviour, and the readable file it is kept in.
//!
//! The settings page is built from [`OPTIONS`], so it names none of them itself. The file may be
//! edited by hand: comments and lines that mean nothing here stay as they are.

mod file;
mod folders;

pub use file::Loaded;
pub use folders::{FolderView, Folders};

use std::collections::BTreeMap;

use crate::read::Sort;

/// A value that is one of a few, each with a word for the file and a few for the page.
pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [(Self, &'static str, &'static str)];

    fn word(self) -> &'static str {
        Self::ALL.iter().find(|one| one.0 == self).map_or("", |one| one.1)
    }

    fn from_word(word: &str) -> Option<Self> {
        Self::ALL.iter().find(|one| one.1 == word).map(|one| one.0)
    }
}

/// An enum that is a [`Choice`], its values in the order the page offers them.
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident($default:ident) {
        $($variant:ident = $word:literal $said:literal,)+
    }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant,)+
        }

        impl Default for $name {
            fn default() -> $name {
                $name::$default
            }
        }

        impl Choice for $name {
            const ALL: &'static [($name, &'static str, &'static str)] =
                &[$(($name::$variant, $word, $said),)+];
        }
    };
}

choice!(View(Details) {
    Details = "details" "Details",
    Compact = "compact" "Compact",
    Grid = "grid" "Grid",
    Gallery = "gallery" "Gallery",
    Columns = "columns" "Columns",
    Tree = "tree" "Tree",
});
choice!(GridSize(Medium) {
    Tiny = "tiny" "Tiny",
    Small = "small" "Small",
    Medium = "medium" "Medium",
    Large = "large" "Large",
    Huge = "huge" "Huge",
});
choice!(Rows(Normal) {
    Tight = "tight" "Tight",
    Normal = "normal" "Normal",
    Roomy = "roomy" "Roomy",
});
choice!(Preview(Off) {
    Off = "off" "Off",
    Right = "right" "Right",
    Below = "below" "Below",
});
choice!(Group(None) {
    None = "none" "Not grouped",
    Kind = "kind" "Kind",
    Date = "date" "Date",
    Size = "size" "Size",
    Letter = "letter" "First letter",
});
choice!(Sizes(Decimal) {
    Decimal = "decimal" "1.2 MB",
    Binary = "binary" "1.2 MiB",
    Bytes = "bytes" "Bytes",
});
choice!(Dates(Friendly) {
    Friendly = "friendly" "Today 12:44",
    Full = "full" "In full",
    Ago = "ago" "How long ago",
});
choice!(Clicks(Two) {
    Two = "double" "Two clicks",
    One = "single" "One click",
});
choice!(Enter(Open) {
    Open = "open" "Open",
    Rename = "rename" "Rename",
});
choice!(Space(Preview) {
    Preview = "preview" "Preview",
    Mark = "mark" "Mark",
});
choice!(Backspace(Up) {
    Up = "up" "Folder above",
    Back = "back" "Folder before",
});
choice!(Middle(Tab) {
    Tab = "tab" "Open in a new tab",
    Open = "open" "Open",
    Nothing = "nothing" "Nothing",
});
choice!(Opens(Here) {
    Here = "here" "Here",
    Tab = "tab" "In a new tab",
});
choice!(Start(Home) {
    Home = "home" "Home",
    Last = "last" "The last tabs",
    Folder = "folder" "A folder",
});
choice!(Drag(Ask) {
    Ask = "ask" "Ask",
    Move = "move" "Move",
    Copy = "copy" "Copy",
});
choice!(Keys(Files) {
    Files = "files" "files' own",
    Vi = "vi" "Like vi",
});

impl Choice for Sort {
    const ALL: &'static [(Sort, &'static str, &'static str)] = &[
        (Sort::Name, "name", "Name"),
        (Sort::Size, "size", "Size"),
        (Sort::Modified, "modified", "Date"),
        (Sort::Extension, "kind", "Kind"),
        (Sort::Accessed, "accessed", "Last read"),
        (Sort::Created, "created", "Made"),
        (Sort::Owner, "owner", "Owner"),
        (Sort::Mode, "permissions", "Permissions"),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub view: View,
    pub grid_size: GridSize,
    pub rows: Rows,
    pub preview: Preview,
    pub cursor_details: bool,
    pub thumbnails: bool,
    /// In MB; larger files get no picture. 0: no limit.
    pub thumbnail_limit: u32,
    pub git: bool,
    pub grid_for_pictures: bool,
    pub sort: Sort,
    pub descending: bool,
    pub folders_first: bool,
    pub group: Group,
    pub hidden: bool,
    pub endings: bool,
    pub sizes: Sizes,
    pub dates: Dates,
    /// The columns after the name, in order, each `name` or `name:width`.
    pub columns: String,
    pub clicks: Clicks,
    pub enter: Enter,
    pub space: Space,
    pub backspace: Backspace,
    pub middle: Middle,
    pub opens: Opens,
    pub start: Start,
    pub start_folder: String,
    pub ask_trash: bool,
    pub drag: Drag,
    pub split: bool,
    pub follow_links: bool,
    pub keys: Keys,
    pub folder_views: bool,
    /// Keys of one's own, by the command's name: `key.rename = f2`.
    pub bound: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            view: View::default(),
            grid_size: GridSize::default(),
            rows: Rows::default(),
            preview: Preview::default(),
            cursor_details: true,
            thumbnails: true,
            thumbnail_limit: 100,
            git: true,
            grid_for_pictures: false,
            sort: Sort::Name,
            descending: false,
            folders_first: true,
            group: Group::default(),
            hidden: false,
            endings: true,
            sizes: Sizes::default(),
            dates: Dates::default(),
            columns: "size,modified,kind".to_owned(),
            clicks: Clicks::default(),
            enter: Enter::default(),
            space: Space::default(),
            backspace: Backspace::default(),
            middle: Middle::default(),
            opens: Opens::default(),
            start: Start::default(),
            start_folder: String::new(),
            ask_trash: false,
            drag: Drag::default(),
            split: false,
            follow_links: true,
            keys: Keys::default(),
            folder_views: true,
            bound: BTreeMap::new(),
        }
    }
}

/// What a setting's value can be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Values {
    /// `on` or `off`.
    Switch,
    /// Word for the file, words for the page.
    Choice(Vec<(&'static str, &'static str)>),
    Number,
    Text,
}

/// One setting, as the page shows it and the file holds it.
pub struct Setting {
    /// Its name in the file.
    pub name: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub values: fn() -> Values,
    pub get: fn(&Settings) -> String,
    /// False, and nothing changed, for a value it can't have.
    pub set: fn(&mut Settings, &str) -> bool,
}

impl Setting {
    pub fn reset(&self, settings: &mut Settings) {
        (self.set)(settings, &(self.get)(&Settings::default()));
    }
}

fn words<T: Choice>() -> Values {
    Values::Choice(T::ALL.iter().map(|one| (one.1, one.2)).collect())
}

fn put<T>(into: &mut T, value: Option<T>) -> bool {
    value.map(|value| *into = value).is_some()
}

fn switch(word: &str) -> Option<bool> {
    match word {
        "on" | "yes" | "true" => Some(true),
        "off" | "no" | "false" => Some(false),
        _ => None,
    }
}

macro_rules! setting {
    (choice $group:literal, $name:literal, $title:literal, $field:ident: $type:ty) => {
        Setting {
            name: $name,
            group: $group,
            title: $title,
            values: words::<$type>,
            get: |s| s.$field.word().to_owned(),
            set: |s, word| put(&mut s.$field, <$type>::from_word(word)),
        }
    };
    (switch $group:literal, $name:literal, $title:literal, $field:ident) => {
        Setting {
            name: $name,
            group: $group,
            title: $title,
            values: || Values::Switch,
            get: |s| if s.$field { "on" } else { "off" }.to_owned(),
            set: |s, word| put(&mut s.$field, switch(word)),
        }
    };
}

/// Settings, and values of one, that nothing obeys yet: the page leaves them out, so that nobody
/// turns a switch without effect. The file takes them all the same.
pub const NOT_YET: &[(&str, Option<&str>)] = &[
    ("view", Some("compact")),
    ("view", Some("gallery")),
    ("view", Some("columns")),
    ("view", Some("tree")),
    ("rows", None),
    ("cursor-details", None),
    ("git", None),
    ("grid-for-pictures", None),
    ("group", None),
    ("endings", None),
    ("columns", None),
    ("open", None),
    ("middle-click", None),
    ("drag", None),
    ("split", None),
    ("follow-links", None),
    ("keys", None),
    ("preview", Some("below")),
    ("start", Some("last")),
];

pub const OPTIONS: &[Setting] = &[
    setting!(choice "Views", "view", "View", view: View),
    setting!(choice "Views", "grid-size", "Size in the grid", grid_size: GridSize),
    setting!(choice "Views", "rows", "Row height", rows: Rows),
    setting!(choice "Views", "preview", "Preview", preview: Preview),
    setting!(switch "Views", "cursor-details", "Details of the file under the cursor", cursor_details),
    setting!(switch "Views", "thumbnails", "Thumbnails", thumbnails),
    Setting {
        name: "thumbnail-limit",
        group: "Views",
        title: "No thumbnail for files over (MB, 0: no limit)",
        values: || Values::Number,
        get: |s| s.thumbnail_limit.to_string(),
        set: |s, word| put(&mut s.thumbnail_limit, word.parse().ok()),
    },
    setting!(switch "Views", "git", "Git state", git),
    setting!(switch "Views", "grid-for-pictures", "Grid for folders of pictures", grid_for_pictures),
    setting!(switch "Views", "folder-views", "Each folder keeps its own view", folder_views),
    setting!(choice "List", "sort", "Sort by", sort: Sort),
    setting!(switch "List", "descending", "Sort backwards", descending),
    setting!(switch "List", "folders-first", "Folders first", folders_first),
    setting!(choice "List", "group", "Groups", group: Group),
    setting!(switch "List", "hidden", "Hidden files", hidden),
    setting!(switch "List", "endings", "Endings of names", endings),
    setting!(choice "List", "sizes", "Sizes", sizes: Sizes),
    setting!(choice "List", "dates", "Dates", dates: Dates),
    Setting {
        name: "columns",
        group: "List",
        title: "Columns",
        values: || Values::Text,
        get: |s| s.columns.clone(),
        set: |s, word| put(&mut s.columns, Some(word.to_owned())),
    },
    setting!(choice "Behaviour", "open", "Open with", clicks: Clicks),
    setting!(choice "Behaviour", "enter", "Enter", enter: Enter),
    setting!(choice "Behaviour", "space", "Space", space: Space),
    setting!(choice "Behaviour", "backspace", "Backspace", backspace: Backspace),
    setting!(choice "Behaviour", "middle-click", "Middle click", middle: Middle),
    setting!(choice "Behaviour", "folders", "Open folders", opens: Opens),
    setting!(choice "Behaviour", "start", "Start with", start: Start),
    Setting {
        name: "start-folder",
        group: "Behaviour",
        title: "Folder to start in",
        values: || Values::Text,
        get: |s| s.start_folder.clone(),
        set: |s, word| put(&mut s.start_folder, Some(word.to_owned())),
    },
    setting!(switch "Behaviour", "ask-trash", "Ask before moving to the trash", ask_trash),
    setting!(choice "Behaviour", "drag", "Dragging", drag: Drag),
    setting!(switch "Behaviour", "split", "Two folders side by side", split),
    setting!(switch "Behaviour", "follow-links", "Follow links to folders", follow_links),
    setting!(choice "Behaviour", "keys", "Keys", keys: Keys),
];
