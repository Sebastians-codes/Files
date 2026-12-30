//! Every test works only in a folder of its own under the build folder, and no job is ever given
//! a path outside it: a guard that failed must not be able to cost anything.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use files::ops::{
    Answer, Control, Dirs, Event, History, Kind, New, Op, Rule, Summary, list_archive, plan_rename,
    run, trash_list,
};

struct Place {
    root: PathBuf,
    dirs: Dirs,
}

fn place(name: &str) -> Place {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("data")).unwrap();
    let dirs = Dirs { data: root.join("data"), mounts: Vec::new() };
    Place { root, dirs }
}

impl Place {
    fn at(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.at(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_else(|_| "(none)".into())
    }

    /// Does `op`, answering every question with `answer`.
    fn answering(&self, op: Op, answer: Answer) -> (Summary, usize) {
        let control = Control::default();
        let mut asked = 0;
        let summary = run(op, &self.dirs, &control, |event| {
            if !matches!(event, Event::Progress(_)) {
                asked += 1;
                control.answer(answer, false);
            }
        });
        (summary, asked)
    }

    fn done(&self, op: Op) -> Summary {
        let (summary, asked) = self.answering(op, Answer::Cancel);
        assert_eq!((asked, &summary.failed), (0, &Vec::new()));
        summary
    }

    /// Undoes or redoes, and takes what that did into the history.
    fn back(&self, history: &mut History, redo: bool) {
        let op = if redo { history.redo() } else { history.undo() };
        history.add(self.done(op.expect("something to do")).record);
    }

    /// Every folder, file and link under `name`, with what is in it.
    fn tree(&self, name: &str) -> Vec<String> {
        fn walk(path: &Path, under: &Path, out: &mut Vec<String>) {
            let meta = fs::symlink_metadata(path).unwrap();
            let name = path.strip_prefix(under).unwrap().display().to_string();
            if meta.is_dir() {
                out.push(format!("{name}/"));
                for entry in fs::read_dir(path).unwrap() {
                    walk(&entry.unwrap().path(), under, out);
                }
            } else if meta.is_symlink() {
                out.push(format!("{name} -> {}", fs::read_link(path).unwrap().display()));
            } else {
                out.push(format!("{name}={}", fs::read_to_string(path).unwrap()));
            }
        }
        let mut out = Vec::new();
        if fs::symlink_metadata(self.at(name)).is_ok() {
            walk(&self.at(name), &self.at(name), &mut out);
        }
        out.sort();
        out
    }
}

fn copy(sources: &[&PathBuf], into: &Path) -> Op {
    Op::Copy { sources: sources.iter().map(|&p| p.clone()).collect(), into: into.to_owned() }
}

fn moving(sources: &[&PathBuf], into: &Path) -> Op {
    Op::Move { sources: sources.iter().map(|&p| p.clone()).collect(), into: into.to_owned() }
}

#[test]
fn a_copy_takes_modes_times_and_links_as_they_are() {
    let p = place("copy");
    p.file("a/tool", "run");
    p.file("outside", "not to be followed");
    symlink(p.at("outside"), p.at("a/link")).unwrap();
    fs::set_permissions(p.at("a/tool"), fs::Permissions::from_mode(0o751)).unwrap();
    let into = p.folder("into");
    let summary = p.done(copy(&[&p.at("a")], &into));
    assert_eq!(p.tree("into/a"), p.tree("a"));
    let meta = |name| fs::metadata(p.at(name)).unwrap();
    assert_eq!(meta("into/a/tool").permissions().mode() & 0o777, 0o751);
    assert_eq!(meta("into/a/tool").modified().unwrap(), meta("a/tool").modified().unwrap());
    assert_eq!(meta("into/a").modified().unwrap(), meta("a").modified().unwrap());
    assert_eq!(summary.record.steps().len(), 1, "a folder is one step");
}

#[test]
fn a_copy_into_its_own_folder_gets_a_free_name() {
    let p = place("duplicate");
    let file = p.file("x.tar.gz", "1");
    let folder = p.folder("d.d");
    p.done(copy(&[&file, &folder], &p.root));
    p.done(copy(&[&file], &p.root));
    assert_eq!(p.read("x.tar (2).gz"), "1");
    assert_eq!(p.read("x.tar (3).gz"), "1");
    assert!(p.at("d.d (2)").is_dir());
}

#[test]
fn a_name_that_is_no_text_is_copied_byte_for_byte() {
    let p = place("bytes");
    let file = p.root.join(OsStr::from_bytes(b"\xff\n name"));
    fs::write(&file, "1").unwrap();
    let into = p.folder("into");
    p.done(copy(&[&file], &into));
    p.done(Op::Trash(vec![file.clone()]));
    assert!(into.join(file.file_name().unwrap()).exists());
    assert_eq!(trash_list(&p.dirs)[0].original, file);
}

#[test]
fn a_folder_cannot_go_into_itself_even_by_a_link() {
    let p = place("itself");
    let a = p.folder("a");
    p.folder("a/b");
    symlink(p.at("a/b"), p.at("way")).unwrap();
    for into in [p.at("a/b"), p.at("way"), a.clone()] {
        for op in [copy(&[&a], &into), moving(&[&a], &into)] {
            let (summary, _) = p.answering(op, Answer::Cancel);
            assert_eq!(summary.failed.len(), 1);
        }
    }
    assert_eq!(p.tree("a"), ["/", "b/"]);
}

#[test]
fn nothing_is_written_over_without_an_answer() {
    for (answer, there, beside) in [
        (Answer::Skip, "old", "(none)"),
        (Answer::Cancel, "old", "(none)"),
        (Answer::KeepBoth, "old", "new"),
        (Answer::Replace, "new", "(none)"),
    ] {
        for moves in [false, true] {
            let p = place("conflict");
            let source = p.file("from/f", "new");
            p.file("into/f", "old");
            let op = if moves { moving } else { copy };
            let (summary, asked) = p.answering(op(&[&source], &p.at("into")), answer);
            assert_eq!(asked, 1);
            assert_eq!((p.read("into/f"), p.read("into/f (2)")), (there.into(), beside.into()));
            let left = moves && matches!(answer, Answer::KeepBoth | Answer::Replace);
            assert_eq!(source.exists(), !left, "{answer:?} {moves}");
            // and all of it can be taken back, what was replaced too
            let mut history = History::default();
            history.add(summary.record);
            if history.undo_name().is_some() {
                p.back(&mut history, false);
                assert_eq!(p.tree("from"), ["/", "f=new"], "{answer:?} {moves}");
                assert_eq!(p.tree("into"), ["/", "f=old"], "{answer:?} {moves}");
                p.back(&mut history, true);
                assert_eq!(p.read("into/f"), there);
                assert_eq!(p.read("into/f (2)"), beside);
            }
        }
    }
}

#[test]
fn replace_all_said_of_files_does_not_replace_a_folder() {
    let p = place("for-all");
    let (a, b, d) = (p.file("from/a", "1"), p.file("from/b", "2"), p.folder("from/d"));
    p.file("into/a", "old");
    p.file("into/b", "old");
    p.file("into/d/keep", "k");
    let control = Control::default();
    let mut folders = Vec::new();
    run(copy(&[&a, &b, &d], &p.at("into")), &p.dirs, &control, |event| {
        if let Event::Conflict(conflict) = event {
            folders.push(conflict.folders);
            control.answer(if conflict.folders { Answer::Skip } else { Answer::Replace }, true);
        }
    });
    assert_eq!(folders, [false, true]);
    assert_eq!(p.tree("into"), ["/", "a=1", "b=2", "d/", "d/keep=k"]);
}

#[test]
fn merged_folders_keep_both_sides_and_undo_parts_them_again() {
    for moves in [false, true] {
        let p = place("merge");
        let source = p.folder("from/d");
        p.file("from/d/new", "n");
        p.file("from/d/sub/deep", "x");
        p.file("into/d/old", "o");
        let before = (p.tree("from"), p.tree("into"));
        let op = if moves { moving } else { copy };
        let (summary, _) = p.answering(op(&[&source], &p.at("into")), Answer::Merge);
        assert_eq!(p.tree("into/d"), ["/", "new=n", "old=o", "sub/", "sub/deep=x"]);
        assert_eq!(source.exists(), !moves);
        let after = (p.tree("from"), p.tree("into"));
        let mut history = History::default();
        history.add(summary.record);
        p.back(&mut history, false);
        assert_eq!((p.tree("from"), p.tree("into")), before);
        p.back(&mut history, true);
        assert_eq!((p.tree("from"), p.tree("into")), after);
    }
}

#[test]
fn trash_is_listed_restored_and_undone() {
    let p = place("trash");
    let (a, d) = (p.file("a b%.txt", "1"), p.folder("d"));
    p.file("d/in", "2");
    let second = p.file("other/a b%.txt", "3");
    let mut history = History::default();
    history.add(p.done(Op::Trash(vec![a.clone(), d.clone(), second.clone()])).record);
    assert!(!a.exists() && !d.exists() && !second.exists());
    let listed = trash_list(&p.dirs);
    let mut originals: Vec<_> = listed.iter().map(|item| item.original.clone()).collect();
    originals.sort();
    let mut expected = [a, d, second];
    expected.sort();
    assert_eq!(originals, expected);
    let info = fs::read_to_string(p.dirs.data.join("Trash/info/a b%.txt.trashinfo")).unwrap();
    assert!(info.starts_with("[Trash Info]\nPath=/") && info.contains("a%20b%25.txt\n"), "{info}");

    let read = || (p.read("a b%.txt"), p.read("d/in"), p.read("other/a b%.txt"));
    p.back(&mut history, false);
    assert_eq!(read(), ("1".into(), "2".into(), "3".into()));
    assert_eq!(trash_list(&p.dirs), []);
    p.back(&mut history, true);
    assert_eq!(trash_list(&p.dirs).len(), 3);

    let restored = p.done(Op::Restore(trash_list(&p.dirs)));
    assert_eq!(read(), ("1".into(), "2".into(), "3".into()));
    history.add(restored.record);
    p.back(&mut history, false);
    assert_eq!(trash_list(&p.dirs).len(), 3, "undoing a restore trashes again");

    p.done(Op::Purge(trash_list(&p.dirs)));
    assert_eq!(p.tree("data/Trash"), ["/", "files/", "info/"]);
}

#[test]
fn delete_never_follows_a_link() {
    let p = place("delete");
    p.file("keep/precious", "1");
    let d = p.folder("d");
    p.file("d/sub/f", "2");
    symlink(p.at("keep"), p.at("d/link")).unwrap();
    symlink(p.at("keep"), p.at("direct")).unwrap();
    let summary = p.done(Op::Delete(vec![d.clone(), p.at("direct")]));
    assert!(!d.exists() && fs::symlink_metadata(p.at("direct")).is_err());
    assert_eq!(p.read("keep/precious"), "1");
    assert!(summary.record.steps().is_empty());
}

#[test]
fn what_cannot_be_done_is_asked_about_and_named() {
    let p = place("problem");
    let (summary, asked) = p.answering(Op::Trash(vec![p.at("missing")]), Answer::Skip);
    assert_eq!((asked, summary.failed.len()), (1, 1));
}

#[test]
fn a_cancelled_copy_leaves_no_half_file() {
    let p = place("cancel");
    let big = p.at("big");
    fs::write(&big, vec![7u8; 32 << 20]).unwrap();
    let into = p.folder("into");
    let control = Control::default();
    control.cancel();
    let summary = run(copy(&[&big], &into), &p.dirs, &control, |_| {});
    assert!(summary.cancelled);
    assert_eq!(p.tree("into"), ["/"]);
}

#[test]
fn a_copy_that_was_cut_off_is_taken_up_and_a_wrong_part_is_not() {
    let p = place("resume");
    let source = p.file("f", "0123456789");
    for (number, part) in ["01234", "XXXXX", "0123456789 and more"].iter().enumerate() {
        let into = p.folder(&format!("into{number}"));
        fs::write(into.join(".f.files-part"), part).unwrap();
        p.done(copy(&[&source], &into));
        assert_eq!(p.tree(&format!("into{number}")), ["/", "f=0123456789"]);
    }
}

#[test]
fn make_builds_the_way_and_undo_takes_back_only_what_is_still_empty() {
    let p = place("make");
    let mut history = History::default();
    history.add(p.done(Op::Make { path: p.at("x/y/f"), what: New::File }).record);
    assert_eq!(p.tree("x"), ["/", "y/", "y/f="]);
    p.back(&mut history, false);
    assert_eq!(p.tree("x"), Vec::<String>::new());
    p.back(&mut history, true);
    fs::write(p.at("x/y/f"), "written since").unwrap();
    p.back(&mut history, false);
    assert!(!p.at("x/y/f").exists());
    assert!(trash_list(&p.dirs).iter().any(|item| item.original == p.at("x/y/f")));
    let taken = Op::Make { path: p.at("data"), what: New::Folder };
    let (summary, _) = p.answering(taken, Answer::Skip);
    assert_eq!(summary.failed.len(), 1);
}

#[test]
fn names_swap_and_undo() {
    let p = place("rename");
    let (a, b) = (p.file("a", "A"), p.file("b", "B"));
    let c = p.file("c", "C");
    let mut history = History::default();
    let renames = vec![(a, "b".into()), (b, "a".into()), (c, "d".into())];
    history.add(p.done(Op::Rename(renames)).record);
    let read = || (p.read("a"), p.read("b"), p.read("c"), p.read("d"));
    assert_eq!(read(), ("B".into(), "A".into(), "(none)".into(), "C".into()));
    p.back(&mut history, false);
    assert_eq!(read(), ("A".into(), "B".into(), "C".into(), "(none)".into()));
    p.back(&mut history, true);
    assert_eq!(read(), ("B".into(), "A".into(), "(none)".into(), "C".into()));
}

#[test]
fn a_rename_that_is_skipped_leaves_the_old_name() {
    let p = place("rename-skip");
    let (a, b) = (p.file("d/a", "A"), p.file("d/b", "B"));
    p.file("d/z", "Z");
    let (_, asked) = p.answering(Op::Rename(vec![(a, "b".into()), (b, "z".into())]), Answer::Skip);
    assert!(asked > 0);
    assert_eq!(p.tree("d"), ["/", "a=A", "b=B", "z=Z"]);
}

#[test]
fn the_plan_shows_what_many_renames_would_do() {
    let p = place("plan");
    let paths = vec![p.file("IMG_1.JPG", ""), p.file("IMG_2.JPG", "")];
    let rule = Rule {
        find: "IMG_".into(),
        template: "trip {n:3}{ext}".into(),
        start: 7,
        ..Rule::default()
    };
    let names: Vec<_> = plan_rename(&paths, &rule).into_iter().map(|r| r.to).collect();
    assert_eq!(names, ["trip 007.JPG", "trip 008.JPG"]);
    let same = Rule { template: "x{nope}".into(), ..Rule::default() };
    let plan = plan_rename(&paths, &same);
    assert_eq!(plan[0].to, "x{nope}");
    assert!(plan.iter().all(|r| r.problem.is_some()));
}

#[test]
fn permissions_are_changed_through_a_tree_and_back() {
    let p = place("mode");
    let d = p.folder("d");
    p.file("d/f", "1");
    let mode = |name| fs::metadata(p.at(name)).unwrap().permissions().mode() & 0o777;
    let before = (mode("d"), mode("d/f"));
    let mut history = History::default();
    let op = Op::SetMode { paths: vec![d], set: 0, clear: 0o077, recursive: true };
    history.add(p.done(op).record);
    assert_eq!((mode("d") & 0o077, mode("d/f") & 0o077), (0, 0));
    p.back(&mut history, false);
    assert_eq!((mode("d"), mode("d/f")), before);
}

fn extract(archive: &Path, into: &Path, only: &[&str]) -> Op {
    let only = only.iter().map(PathBuf::from).collect();
    Op::Extract { archive: archive.to_owned(), into: into.to_owned(), only, passphrase: None }
}

#[test]
fn an_archive_is_made_listed_and_taken_out_again() {
    for kind in ["zip", "tar.gz", "7z"] {
        let p = place("archive");
        let d = p.folder("d");
        p.file("d/in", "1");
        let odd = p.file("-a [1]*", "2");
        let archive = p.at(&format!("both.{kind}"));
        let mut history = History::default();
        let op = Op::Compress { sources: vec![d, odd], archive: archive.clone() };
        history.add(p.done(op).record);
        let listed = list_archive(&archive).unwrap();
        let file = listed.iter().find(|m| m.path.ends_with("in")).unwrap();
        assert_eq!((file.kind, file.len), (Kind::File, 1), "{kind}: {listed:?}");

        let into = p.folder("out");
        history.add(p.done(extract(&archive, &into, &[])).record);
        assert_eq!(p.tree("out"), ["/", "both/", "both/-a [1]*=2", "both/d/", "both/d/in=1"]);
        p.back(&mut history, false);
        assert_eq!(p.tree("out"), ["/"], "{kind}");
        p.back(&mut history, false);
        assert!(!archive.exists(), "{kind}");
        p.back(&mut history, true);
        assert!(archive.exists(), "{kind}");
    }
}

#[test]
fn taking_out_of_an_archive_writes_over_nothing_unasked() {
    let p = place("archive-conflict");
    let f = p.file("from/f", "new");
    let archive = p.at("a.zip");
    p.done(Op::Compress { sources: vec![f], archive: archive.clone() });
    p.file("out/f", "old");
    let (summary, asked) = p.answering(extract(&archive, &p.at("out"), &[]), Answer::Skip);
    assert_eq!((asked, summary.record.steps().len()), (1, 0));
    assert_eq!(p.tree("out"), ["/", "f=old"]);
    p.done(extract(&archive, &p.folder("one"), &["f"]));
    assert_eq!(p.tree("one"), ["/", "f=new"]);
}
