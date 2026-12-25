//! Copying, moving, renaming and deleting files. Nothing here knows about windows, and everything here may block.
//!
//! The rules that keep files safe: a name that is taken is never written to unless the user agreed to it; a copy is
//! written under a temporary name and only gets its real one when it is complete; and after a move to another disk the
//! original goes away only when everything in it has been copied.

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::disk::Disk;

const NOFOLLOW: gio::FileQueryInfoFlags = gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verb {
    Copy,
    Move,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Answer {
    /// Overwrite a file, or put the contents of a folder into the one that is there.
    Replace,
    Skip,
    KeepBoth,
    Cancel,
}

/// A name that is already taken.
#[derive(Clone)]
pub struct Conflict {
    pub source: gio::File,
    pub target: gio::File,
    /// Both are folders.
    pub folders: bool,
    /// A file cannot replace a folder, nor the other way round.
    pub replaceable: bool,
}

#[derive(Clone, Default)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub name: String,
    /// Files and folders, while `done` and `total` count bytes.
    pub items_done: u64,
    pub items: u64,
    /// False while the total is still growing.
    pub counted: bool,
}

/// Whoever watches the work.
pub trait Watcher {
    fn progress(&self, progress: &Progress);
    /// The second value means: the same for all others of this kind.
    fn ask(&self, conflict: &Conflict) -> (Answer, bool);
}

/// The user cancelled, or going on makes no sense.
#[derive(Debug)]
pub struct Stopped;

/// Tells files apart even if they are reached by different paths.
type Id = (u32, u64);

/// What a file was like at some moment.
#[derive(Clone, PartialEq)]
struct Stamp {
    kind: gio::FileType,
    size: i64,
    modified: (u64, u32),
    id: Option<Id>,
}

impl Stamp {
    fn is_dir(&self) -> bool {
        self.kind == gio::FileType::Directory
    }
}

/// `None` if there is no such file. Links are looked at themselves, not at what they point to.
fn stamp(file: &gio::File) -> Result<Option<Stamp>, glib::Error> {
    let wanted = "standard::type,standard::size,time::modified,time::modified-usec,unix::device,unix::inode";
    let info = match file.query_info(wanted, NOFOLLOW, gio::Cancellable::NONE) {
        Ok(info) => info,
        Err(err) if err.matches(gio::IOErrorEnum::NotFound) => return Ok(None),
        Err(err) => return Err(err),
    };
    let id = info.has_attribute("unix::inode").then(|| (info.attribute_uint32("unix::device"), info.attribute_uint64("unix::inode")));
    Ok(Some(Stamp {
        kind: info.file_type(),
        size: info.has_attribute("standard::size").then(|| info.size()).unwrap_or_default(),
        modified: (info.attribute_uint64("time::modified"), info.attribute_uint32("time::modified-usec")),
        id,
    }))
}

fn is_same(a: &gio::File, b: &gio::File) -> bool {
    let id = |file| stamp(file).ok().flatten().and_then(|s| s.id);
    a.equal(b) || id(a).is_some_and(|a| id(b) == Some(a))
}

/// True if `folder` is `file` or somewhere below it, also by way of links and bind mounts.
pub fn is_inside(folder: &gio::File, file: &gio::File) -> bool {
    if folder.equal(file) || folder.has_prefix(file) {
        return true;
    }
    let (Ok(Some(outer)), Some(path)) = (stamp(file), folder.path()) else { return false };
    let Ok(path) = path.canonicalize() else { return false };
    outer.is_dir() && outer.id.is_some() && path.ancestors().any(|p| stamp(&gio::File::for_path(p)).ok().flatten().is_some_and(|s| s.id == outer.id))
}

pub fn same_disk(file: &gio::File, folder: &gio::File) -> bool {
    let device = |file: &gio::File, flags| {
        let info = file.query_info("id::filesystem", flags, gio::Cancellable::NONE).ok()?;
        info.attribute_string("id::filesystem")
    };
    let file = device(file, NOFOLLOW);
    file.is_some() && file == device(folder, gio::FileQueryInfoFlags::NONE)
}

enum Rename {
    /// Something has the new name already.
    Taken,
    /// The other place is on another disk, so this needs a copy.
    Elsewhere,
    Failed(String),
}

/// Gives a file another name or folder on the same disk. Without `replace` the system itself refuses names that are
/// taken, so nothing can slip in between a check and the renaming.
fn rename(from: &gio::File, to: &gio::File, replace: bool) -> Result<(), Rename> {
    let (Some(old), Some(new)) = (from.path(), to.path()) else {
        let mut flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE;
        if replace {
            flags |= gio::FileCopyFlags::OVERWRITE;
        }
        return from.move_(to, flags, gio::Cancellable::NONE, None).map_err(|err| match err.kind::<gio::IOErrorEnum>() {
            Some(gio::IOErrorEnum::Exists) => Rename::Taken,
            Some(gio::IOErrorEnum::NotSupported | gio::IOErrorEnum::WouldRecurse) => Rename::Elsewhere,
            _ => Rename::Failed(err.message().to_owned()),
        });
    };
    let explain = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::AlreadyExists => Rename::Taken,
        std::io::ErrorKind::CrossesDevices => Rename::Elsewhere,
        _ => Rename::Failed(message(&err)),
    };
    if replace {
        return std::fs::rename(old, new).map_err(explain);
    }
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    use rustix::io::Errno;
    match renameat_with(CWD, &old, CWD, &new, RenameFlags::NOREPLACE) {
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            // Some disks cannot promise it, so look first. Moving a folder into itself is refused here again.
            match std::fs::symlink_metadata(&new) {
                Ok(_) => Err(Rename::Taken),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => std::fs::rename(old, new).map_err(explain),
                Err(err) => Err(explain(err)),
            }
        }
        other => other.map_err(|err| explain(err.into())),
    }
}

/// The text of an error without Rust's "(os error 2)".
fn message(err: &std::io::Error) -> String {
    let text = err.to_string();
    text.split(" (os error").next().unwrap_or_default().to_owned()
}

/// "a.txt" becomes "a (2).txt", or "a - Copy.txt" for a copy beside the original.
fn numbered(name: &OsStr, folder: bool, copy: bool, number: u32) -> OsString {
    let path = Path::new(name);
    let (mut stem, mut end) = (name.to_owned(), OsString::new());
    if let (false, Some(first), Some(extension)) = (folder, path.file_stem(), path.extension()) {
        stem = first.to_owned();
        end.push(".");
        end.push(extension);
        // Endings like .tar.gz belong together.
        if let Some(first) = stem.to_str().and_then(|s| s.strip_suffix(".tar")).filter(|s| !s.is_empty()).map(OsString::from) {
            stem = first;
            end = [OsStr::new(".tar"), &end].into_iter().collect();
        }
    }
    if copy {
        stem.push(" - Copy");
    }
    if number > 1 {
        stem.push(format!(" ({number})"));
    }
    stem.push(end);
    stem
}

/// A name beside `wanted` that nothing has yet.
fn free_name(wanted: &gio::File, is_folder: bool, copy: bool) -> Result<gio::File, String> {
    let (Some(folder), Some(name)) = (wanted.parent(), wanted.basename()) else { return Err("This place has no name.".into()) };
    for number in if copy { 1 } else { 2 }..10_000 {
        let candidate = folder.child(numbered(name.as_os_str(), is_folder, copy, number));
        if stamp(&candidate).map_err(|e| e.message().to_owned())?.is_none() {
            return Ok(candidate);
        }
    }
    Err("There are too many files with this name.".into())
}

pub fn name_of(file: &gio::File) -> String {
    file.basename().map_or_else(|| file.parse_name().into(), |n| n.to_string_lossy().into_owned())
}

pub struct Engine<'a> {
    watcher: &'a dyn Watcher,
    cancel: &'a gio::Cancellable,
    progress: Progress,
    /// Answers given for all files and for all folders.
    remembered: [Option<Answer>; 2],
    /// Folders made here, which must not be copied again if they turn up inside a source.
    made: HashSet<Id>,
    /// Where the last item ended up.
    placed: Option<gio::File>,
    /// Where files come from and go to.
    disks: Vec<Disk>,
    /// When the disks were last looked at, and how many errors there were then.
    looked: (Instant, usize),
    /// How many errors there were when a file last arrived.
    sound: usize,
    /// The one thing to say if the work makes no sense anymore.
    pub broken: Option<String>,
    pub errors: Vec<String>,
    /// The new files and folders, for selecting them.
    pub created: Vec<gio::File>,
}

/// What came of one item at one name.
enum Step {
    /// True if nothing was left behind by an error.
    Done(bool),
    /// The name was taken in the meantime.
    Again,
}

type Originals = Vec<(gio::File, Stamp)>;

impl<'a> Engine<'a> {
    pub fn new(watcher: &'a dyn Watcher, cancel: &'a gio::Cancellable) -> Self {
        Self {
            watcher,
            cancel,
            progress: Progress::default(),
            remembered: [None; 2],
            made: HashSet::new(),
            placed: None,
            disks: Vec::new(),
            looked: (Instant::now(), 0),
            sound: 0,
            broken: None,
            errors: Vec::new(),
            created: Vec::new(),
        }
    }

    fn check(&self) -> Result<(), Stopped> {
        if self.cancel.is_cancelled() { Err(Stopped) } else { Ok(()) }
    }

    fn fail(&mut self, file: &gio::File, why: &str) -> bool {
        self.errors.push(format!("“{}”: {why}", name_of(file)));
        false
    }

    /// Stops the work if one of its disks is gone, instead of failing for every single file.
    fn look_at_disks(&mut self, last: bool) -> Result<(), Stopped> {
        let failing = self.errors.len() > self.looked.1;
        if !failing && !last && self.looked.0.elapsed() < Duration::from_secs(1) {
            return Ok(());
        }
        if last && self.errors.len() > self.sound && !self.disks.iter().any(Disk::is_gone) {
            // Errors can come a moment before the disk is taken off the list.
            std::thread::sleep(Duration::from_millis(400));
        }
        self.looked = (Instant::now(), self.errors.len());
        let Some(disk) = self.disks.iter().find(|d| d.is_gone()) else { return Ok(()) };
        // These all say the same.
        self.errors.truncate(self.sound);
        let Progress { items_done, items, .. } = self.progress;
        let far = if items > 0 { format!(" after {} of {items} items", items_done.min(items)) } else { String::new() };
        self.broken = Some(format!(
            "“{}” was disconnected, so the work stopped{far}. The last items may be missing or incomplete there. Connect it again and repeat the action; files that are complete can be skipped.",
            disk.name
        ));
        Err(Stopped)
    }

    /// Takes something that will not be copied out of the numbers.
    fn uncount(&mut self, file: &gio::File) -> Result<(), Stopped> {
        let (bytes, items) = self.measure(file)?;
        self.progress.total = self.progress.total.saturating_sub(bytes);
        self.progress.items = self.progress.items.saturating_sub(items);
        Ok(())
    }

    /// Copies or moves files and folders into a folder.
    pub fn transfer(&mut self, verb: Verb, sources: &[gio::File], folder: &gio::File) -> Result<(), Stopped> {
        let mut disks: Vec<_> = sources.iter().chain([folder]).filter_map(Disk::of).collect();
        disks.dedup();
        self.disks = disks;
        for source in sources {
            if verb == Verb::Copy || !same_disk(source, folder) {
                self.count(source)?;
            }
        }
        self.progress.counted = true;
        for source in sources {
            self.check()?;
            let Some(name) = source.basename() else {
                self.fail(source, "This cannot be copied.");
                continue;
            };
            let is_folder = matches!(stamp(source), Ok(Some(s)) if s.is_dir());
            if is_folder && is_inside(folder, source) {
                self.fail(source, "The destination folder is the same as this folder or inside it.");
                continue;
            }
            let mut target = folder.child(&name);
            if is_same(source, &target) {
                if verb == Verb::Move {
                    continue;
                }
                match free_name(&target, is_folder, true) {
                    Ok(free) => target = free,
                    Err(why) => {
                        self.fail(source, &why);
                        continue;
                    }
                }
            }
            self.top(verb, source, target)?;
        }
        self.look_at_disks(true)
    }

    /// Puts things from the trash back where they came from.
    pub fn restore(&mut self, items: &[(gio::File, PathBuf)]) -> Result<(), Stopped> {
        self.progress.counted = true;
        for (source, origin) in items {
            self.check()?;
            if let Some(Err(err)) = origin.parent().map(std::fs::create_dir_all) {
                self.fail(source, &message(&err));
                continue;
            }
            self.top(Verb::Move, source, gio::File::for_path(origin))?;
        }
        Ok(())
    }

    fn top(&mut self, verb: Verb, source: &gio::File, target: gio::File) -> Result<(), Stopped> {
        let mut originals = Vec::new();
        self.placed = None;
        let folder = target.parent();
        let whole = self.put(verb, source, target, &mut originals)?;
        self.created.extend(self.placed.take());
        if verb == Verb::Move && whole && !originals.is_empty() {
            // The copies must be on the disk, not only in the memory, before anything is deleted.
            if let Some(Err(err)) = folder.and_then(|f| f.path()).map(|f| sync(&f)) {
                self.fail(source, &format!("The original was kept, since the copy may not be safe yet: {}", message(&err)));
                return Ok(());
            }
            for (file, before) in originals {
                self.remove_original(&file, &before);
            }
        }
        Ok(())
    }

    /// Adds a file or a folder and everything in it to the numbers, and shows them while they grow.
    fn count(&mut self, file: &gio::File) -> Result<(), Stopped> {
        self.check()?;
        if let Ok(Some(found)) = stamp(file) {
            self.progress.items += 1;
            if found.is_dir() {
                self.watcher.progress(&self.progress);
                // Folders that cannot be read are reported when it is their turn.
                for child in children(file).unwrap_or_default() {
                    self.count(&child)?;
                }
            } else {
                self.progress.total += found.size.max(0) as u64;
            }
        }
        Ok(())
    }

    /// Bytes and items in a file or in everything below a folder.
    fn measure(&self, file: &gio::File) -> Result<(u64, u64), Stopped> {
        self.check()?;
        Ok(match stamp(file) {
            Ok(Some(s)) if s.is_dir() => {
                let mut sum = (0, 1);
                for child in children(file).unwrap_or_default() {
                    let (bytes, items) = self.measure(&child)?;
                    sum = (sum.0 + bytes, sum.1 + items);
                }
                sum
            }
            Ok(Some(s)) => (s.size.max(0) as u64, 1),
            _ => (0, 0),
        })
    }

    /// Brings one file or folder to `target`. Returns false if something could not be copied; the originals that are
    /// no longer needed are then left alone.
    fn put(&mut self, verb: Verb, source: &gio::File, mut target: gio::File, originals: &mut Originals) -> Result<bool, Stopped> {
        let mut agreed = false;
        loop {
            self.check()?;
            self.look_at_disks(false)?;
            let from = match stamp(source) {
                Ok(Some(from)) => from,
                Ok(None) => return Ok(self.fail(source, "This file is no longer there.")),
                Err(err) => return Ok(self.fail(source, err.message())),
            };
            let to = match stamp(&target) {
                Ok(to) => to,
                Err(err) => return Ok(self.fail(source, err.message())),
            };
            if let Some(to) = &to {
                if source.equal(&target) || (from.id.is_some() && from.id == to.id) {
                    return Ok(true);
                }
                let replaceable = from.is_dir() == to.is_dir();
                if !(agreed && replaceable) {
                    let conflict = Conflict { source: source.clone(), target: target.clone(), folders: from.is_dir() && to.is_dir(), replaceable };
                    match self.ask(&conflict)? {
                        Answer::Replace => agreed = true,
                        Answer::Skip | Answer::Cancel => {
                            self.placed = None;
                            self.uncount(source)?;
                            return Ok(true);
                        }
                        Answer::KeepBoth => match free_name(&target, from.is_dir(), false) {
                            Ok(free) => (target, agreed) = (free, false),
                            Err(why) => return Ok(self.fail(source, &why)),
                        },
                    }
                    // Asking takes a while, so look at both again.
                    continue;
                }
            }
            let step = if from.is_dir() {
                self.folder(verb, source, &from, &target, to.is_some(), originals)?
            } else {
                self.file(verb, source, &from, &target, to.is_some(), originals)?
            };
            if let Step::Done(whole) = step {
                self.progress.items_done += 1;
                if whole {
                    self.sound = self.errors.len();
                }
                self.placed = Some(target).filter(|_| whole || from.is_dir());
                return Ok(whole);
            }
        }
    }

    fn ask(&mut self, conflict: &Conflict) -> Result<Answer, Stopped> {
        let class = usize::from(conflict.folders);
        if let Some(answer) = self.remembered[class].filter(|a| conflict.replaceable || *a != Answer::Replace) {
            return Ok(answer);
        }
        let (answer, always) = self.watcher.ask(conflict);
        if answer == Answer::Cancel {
            return Err(Stopped);
        }
        if always {
            self.remembered[class] = Some(answer);
        }
        Ok(answer)
    }

    fn folder(&mut self, verb: Verb, source: &gio::File, from: &Stamp, target: &gio::File, exists: bool, originals: &mut Originals) -> Result<Step, Stopped> {
        if from.id.is_some_and(|id| self.made.contains(&id)) {
            return Ok(Step::Done(true));
        }
        if !exists {
            if verb == Verb::Move {
                match rename(source, target, false) {
                    Ok(()) => return Ok(Step::Done(true)),
                    Err(Rename::Taken) => return Ok(Step::Again),
                    Err(Rename::Elsewhere) => {}
                    Err(Rename::Failed(why)) => return Ok(Step::Done(self.fail(source, &why))),
                }
            }
            match make_folder(target) {
                Ok(()) => {}
                Err(err) if err.matches(gio::IOErrorEnum::Exists) => return Ok(Step::Again),
                Err(err) => return Ok(Step::Done(self.fail(source, err.message()))),
            }
            self.made.extend(stamp(target).ok().flatten().and_then(|s| s.id));
        }
        let inside = match children(source) {
            Ok(inside) => inside,
            Err(err) => return Ok(Step::Done(self.fail(source, err.message()))),
        };
        let mut whole = true;
        for child in inside {
            let Some(name) = child.basename() else { continue };
            whole &= self.put(verb, &child, target.child(name), originals)?;
        }
        if !exists {
            // Last, since it may take away the right to write. Disks without permissions refuse it, which is no loss.
            source.copy_attributes(target, gio::FileCopyFlags::ALL_METADATA | gio::FileCopyFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE).ok();
        }
        if verb == Verb::Move {
            originals.push((source.clone(), from.clone()));
        }
        Ok(Step::Done(whole))
    }

    fn file(&mut self, verb: Verb, source: &gio::File, from: &Stamp, target: &gio::File, exists: bool, originals: &mut Originals) -> Result<Step, Stopped> {
        self.progress.name = name_of(source);
        self.watcher.progress(&self.progress);
        if verb == Verb::Move {
            match rename(source, target, exists) {
                Ok(()) => return Ok(Step::Done(true)),
                Err(Rename::Taken) => return Ok(Step::Again),
                Err(Rename::Elsewhere) => {}
                Err(Rename::Failed(why)) => return Ok(Step::Done(self.fail(source, &why))),
            }
        }
        if !matches!(from.kind, gio::FileType::Regular | gio::FileType::SymbolicLink) {
            return Ok(Step::Done(self.fail(source, "Special files cannot be copied.")));
        }
        let Some(folder) = target.parent() else { return Ok(Step::Done(self.fail(source, "This place has no name."))) };
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let part = folder.child(format!(".snowy-copy-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));

        let before = self.progress.done;
        let copied = {
            let (watcher, shown) = (self.watcher, Cell::new(self.progress.clone()));
            let mut report = |done: i64, _: i64| {
                let mut progress = shown.take();
                progress.done = before + done.max(0) as u64;
                watcher.progress(&progress);
                shown.set(progress);
            };
            let flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA;
            source.copy(&part, flags, Some(self.cancel), Some(&mut report))
        };
        self.progress.done = before + from.size.max(0) as u64;
        if let Err(err) = copied {
            if !err.matches(gio::IOErrorEnum::Exists) {
                // GIO usually took the unfinished copy away already.
                part.delete(gio::Cancellable::NONE).ok();
            }
            if err.matches(gio::IOErrorEnum::Cancelled) {
                return Err(Stopped);
            }
            self.fail(source, err.message());
            // The rest would not fit either.
            return if err.matches(gio::IOErrorEnum::NoSpace) { Err(Stopped) } else { Ok(Step::Done(false)) };
        }
        if verb == Verb::Move {
            if let Err(why) = arrived(&part, from) {
                part.delete(gio::Cancellable::NONE).ok();
                return Ok(Step::Done(self.fail(source, &why)));
            }
        }
        match rename(&part, target, exists) {
            Ok(()) => {}
            Err(problem) => {
                part.delete(gio::Cancellable::NONE).ok();
                self.progress.done = before;
                return Ok(match problem {
                    Rename::Taken => Step::Again,
                    Rename::Elsewhere => Step::Done(self.fail(source, "The copy could not get its name.")),
                    Rename::Failed(why) => Step::Done(self.fail(source, &why)),
                });
            }
        }
        if verb == Verb::Move {
            originals.push((source.clone(), from.clone()));
        }
        Ok(Step::Done(true))
    }

    /// The last step of a move to another disk.
    fn remove_original(&mut self, file: &gio::File, before: &Stamp) {
        if !before.is_dir() {
            match stamp(file) {
                Ok(Some(now)) if now == *before => {}
                Ok(None) => return,
                _ => {
                    self.fail(file, "It changed while it was copied, so the original was kept.");
                    return;
                }
            }
        }
        if let Err(err) = file.delete(gio::Cancellable::NONE) {
            // A folder may still hold files that were skipped or are new.
            if !err.matches(gio::IOErrorEnum::NotEmpty) {
                self.fail(file, err.message());
            }
        }
    }

    /// Puts files into the trash.
    pub fn trash(&mut self, files: &[gio::File]) -> Result<(), Stopped> {
        self.each(files, |engine, file| {
            if let Err(err) = file.trash(Some(engine.cancel)) {
                engine.fail(file, err.message());
            }
            Ok(())
        })
    }

    /// Deletes files and folders for good.
    pub fn delete(&mut self, files: &[gio::File]) -> Result<(), Stopped> {
        self.each(files, |engine, file| engine.delete_one(file).map(drop))
    }

    fn each(&mut self, files: &[gio::File], mut action: impl FnMut(&mut Self, &gio::File) -> Result<(), Stopped>) -> Result<(), Stopped> {
        self.progress.total = files.len() as u64;
        self.progress.counted = true;
        for file in files {
            self.check()?;
            self.progress.name = name_of(file);
            self.watcher.progress(&self.progress);
            action(self, file)?;
            self.progress.done += 1;
        }
        Ok(())
    }

    fn delete_one(&mut self, file: &gio::File) -> Result<bool, Stopped> {
        self.check()?;
        // The trash deletes whole folders by itself, and only that way. A link is deleted, not what it points to.
        if !file.has_uri_scheme("trash") && matches!(stamp(file), Ok(Some(s)) if s.is_dir()) {
            let inside = match children(file) {
                Ok(inside) => inside,
                Err(err) => return Ok(self.fail(file, err.message())),
            };
            let mut whole = true;
            for child in inside {
                whole &= self.delete_one(&child)?;
            }
            if !whole {
                return Ok(false);
            }
        }
        Ok(match file.delete(gio::Cancellable::NONE) {
            Ok(()) => true,
            Err(err) => self.fail(file, err.message()),
        })
    }
}

/// Writes everything to the disk that a folder is on.
fn sync(folder: &Path) -> std::io::Result<()> {
    Ok(rustix::fs::syncfs(std::fs::File::open(folder)?)?)
}

/// Makes sure a copy is complete before its original is deleted.
fn arrived(copy: &gio::File, original: &Stamp) -> Result<(), String> {
    let now = stamp(copy).map_err(|e| e.message().to_owned())?;
    if now.is_none_or(|now| now.kind != original.kind || (now.kind == gio::FileType::Regular && now.size != original.size)) {
        return Err("The copy is not complete, so the original was kept.".into());
    }
    Ok(())
}

fn children(folder: &gio::File) -> Result<Vec<gio::File>, glib::Error> {
    let all = folder.enumerate_children("standard::name", NOFOLLOW, gio::Cancellable::NONE)?;
    let mut files = Vec::new();
    while let Some(info) = all.next_file(gio::Cancellable::NONE)? {
        files.push(all.child(&info));
    }
    Ok(files)
}

/// Only for the user at first: a private folder must not be readable while it is being filled.
fn make_folder(folder: &gio::File) -> Result<(), glib::Error> {
    use std::os::unix::fs::DirBuilderExt;
    match folder.path() {
        Some(path) => std::fs::DirBuilder::new().mode(0o700).create(path).map_err(|err| {
            let kind = if err.kind() == std::io::ErrorKind::AlreadyExists { gio::IOErrorEnum::Exists } else { gio::IOErrorEnum::Failed };
            glib::Error::new(kind, &message(&err))
        }),
        None => folder.make_directory(gio::Cancellable::NONE),
    }
}

/// Why a name cannot be used, if so.
pub fn name_problem(name: &str) -> Option<&'static str> {
    match name {
        "" => Some("Type a name."),
        "." | ".." => Some("This name is reserved."),
        _ if name.contains(['/', '\0']) => Some("A name cannot contain a slash."),
        _ if name.len() > 255 => Some("This name is too long."),
        _ => None,
    }
}

/// Gives a file another name in its folder.
pub fn rename_to(file: &gio::File, name: &str) -> Result<gio::File, String> {
    if let Some(problem) = name_problem(name) {
        return Err(problem.into());
    }
    let target = file.parent().ok_or("This cannot be renamed.")?.child(name);
    if target.equal(file) {
        return Ok(target);
    }
    // Where "a" and "A" are the same name, changing one into the other is no conflict.
    let only_case = name.to_lowercase() == name_of(file).to_lowercase() && is_same(file, &target);
    match rename(file, &target, only_case) {
        Ok(()) => Ok(target),
        Err(Rename::Taken) => Err("There is already a file or folder with this name.".into()),
        Err(Rename::Elsewhere) => file.set_display_name(name, gio::Cancellable::NONE).map_err(|e| e.message().to_owned()),
        Err(Rename::Failed(why)) => Err(why),
    }
}

/// Makes an empty folder or text file under the first free name.
pub fn create(folder: &gio::File, name: &str, is_folder: bool) -> Result<gio::File, String> {
    for number in 1..10_000 {
        let file = folder.child(numbered(OsStr::new(name), is_folder, false, number));
        let made = if is_folder {
            file.make_directory(gio::Cancellable::NONE)
        } else {
            file.create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE).and_then(|s| s.close(gio::Cancellable::NONE))
        };
        match made {
            Ok(()) => return Ok(file),
            Err(err) if err.matches(gio::IOErrorEnum::Exists) => {}
            Err(err) => return Err(err.message().to_owned()),
        }
    }
    Err("There are too many files with this name.".into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    use super::*;

    /// A folder that goes away with the test.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            Self::at(&std::env::temp_dir())
        }

        fn at(place: &Path) -> Self {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let path = place.join(format!("snowy-explorer-test-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        /// Writes files and, for names ending in a slash, makes folders.
        fn with(self, files: &[(&str, &str)]) -> Self {
            for (name, text) in files {
                let path = self.0.join(name);
                fs::create_dir_all(if name.ends_with('/') { &path } else { path.parent().unwrap() }).unwrap();
                if !name.ends_with('/') {
                    fs::write(path, text).unwrap();
                }
            }
            self
        }

        fn file(&self, name: &str) -> gio::File {
            gio::File::for_path(self.0.join(name))
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
        }

        fn has(&self, name: &str) -> bool {
            self.0.join(name).symlink_metadata().is_ok()
        }

        fn names(&self, name: &str) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.0.join(name)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// Answers questions from a list; a question too many fails the test.
    #[derive(Default)]
    struct Script {
        answers: RefCell<Vec<(Answer, bool)>>,
        asked: Cell<u32>,
        on_progress: Option<Box<dyn Fn(&Progress)>>,
    }

    impl Script {
        fn new(answers: &[(Answer, bool)]) -> Self {
            Self { answers: RefCell::new(answers.iter().rev().copied().collect()), ..Default::default() }
        }
    }

    impl Watcher for Script {
        fn progress(&self, progress: &Progress) {
            if let Some(hook) = &self.on_progress {
                hook(progress);
            }
        }

        fn ask(&self, conflict: &Conflict) -> (Answer, bool) {
            self.asked.set(self.asked.get() + 1);
            self.answers.borrow_mut().pop().unwrap_or_else(|| panic!("asked about {}", name_of(&conflict.target)))
        }
    }

    fn transfer(verb: Verb, script: &Script, sources: &[gio::File], folder: &gio::File) -> Vec<String> {
        let cancel = gio::Cancellable::new();
        let mut engine = Engine::new(script, &cancel);
        engine.transfer(verb, sources, folder).expect("stopped");
        engine.errors
    }

    /// Two folders on different disks.
    fn two_disks() -> (Temp, Temp) {
        let (a, b) = (Temp::new(), Temp::at(Path::new("/dev/shm")));
        assert_ne!(fs::metadata(&a.0).unwrap().dev(), fs::metadata(&b.0).unwrap().dev(), "the tests need /dev/shm to be another disk");
        (a, b)
    }

    #[test]
    fn new_names_keep_the_ending() {
        let name = |name: &str, folder, copy, number| numbered(OsStr::new(name), folder, copy, number).into_string().unwrap();
        assert_eq!(name("a.txt", false, true, 1), "a - Copy.txt");
        assert_eq!(name("a.txt", false, true, 2), "a - Copy (2).txt");
        assert_eq!(name("a.tar.gz", false, false, 2), "a (2).tar.gz");
        assert_eq!(name("v1.2", true, false, 3), "v1.2 (3)");
        assert_eq!(name(".bashrc", false, false, 2), ".bashrc (2)");
        assert_eq!(name("a", false, false, 1), "a");
    }

    #[test]
    fn copies_a_tree_with_links_times_and_rights() {
        let t = Temp::new().with(&[("a/x.txt", "x"), ("a/deep/y.txt", "y"), ("b/", "")]);
        symlink("x.txt", t.0.join("a/link")).unwrap();
        fs::set_permissions(t.0.join("a/x.txt"), fs::Permissions::from_mode(0o640)).unwrap();
        fs::set_permissions(t.0.join("a/deep"), fs::Permissions::from_mode(0o555)).unwrap();
        fs::File::options().write(true).open(t.0.join("a/x.txt")).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        assert!(transfer(Verb::Copy, &Script::default(), &[t.file("a")], &t.file("b")).is_empty());
        assert_eq!((t.read("b/a/x.txt"), t.read("b/a/deep/y.txt")), ("x".into(), "y".into()));
        assert_eq!(fs::read_link(t.0.join("b/a/link")).unwrap(), Path::new("x.txt"));
        let copy = fs::metadata(t.0.join("b/a/x.txt")).unwrap();
        assert_eq!((copy.mode() & 0o777, copy.mtime()), (0o640, 1_000_000));
        assert_eq!(fs::metadata(t.0.join("b/a/deep")).unwrap().mode() & 0o777, 0o555);
        assert_eq!(t.read("a/x.txt"), "x");
        for deep in ["a/deep", "b/a/deep"] {
            fs::set_permissions(t.0.join(deep), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn copying_leaves_empty_folders_where_they_are() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/x", "x"), ("d/empty/", ""), ("d/deep/empty/", "")]);
        assert!(transfer(Verb::Copy, &Script::default(), &[a.file("d")], &b.file("")).is_empty());
        for t in [&a, &b] {
            assert!(t.has("d/empty") && t.has("d/deep/empty") && t.has("d/x"));
        }
    }

    #[test]
    fn a_copy_beside_the_original_gets_a_new_name() {
        let t = Temp::new().with(&[("a.txt", "a")]);
        for _ in 0..2 {
            assert!(transfer(Verb::Copy, &Script::default(), &[t.file("a.txt")], &t.file("")).is_empty());
        }
        assert_eq!(t.names(""), ["a - Copy (2).txt", "a - Copy.txt", "a.txt"]);
        // Moving to where it is does nothing.
        assert!(transfer(Verb::Move, &Script::default(), &[t.file("a.txt")], &t.file("")).is_empty());
        assert_eq!(t.read("a.txt"), "a");
    }

    #[test]
    fn a_taken_name_is_asked_about() {
        for verb in [Verb::Copy, Verb::Move] {
            let t = Temp::new().with(&[("a.txt", "new"), ("b/a.txt", "old")]);
            transfer(verb, &Script::new(&[(Answer::Skip, false)]), &[t.file("a.txt")], &t.file("b"));
            assert_eq!((t.read("a.txt"), t.read("b/a.txt")), ("new".into(), "old".into()));
            transfer(verb, &Script::new(&[(Answer::KeepBoth, false)]), &[t.file("a.txt")], &t.file("b"));
            assert_eq!((t.read("b/a (2).txt"), t.read("b/a.txt")), ("new".into(), "old".into()));
            assert_eq!(t.has("a.txt"), verb == Verb::Copy);
            fs::write(t.0.join("a.txt"), "new").unwrap();
            transfer(verb, &Script::new(&[(Answer::Replace, false)]), &[t.file("a.txt")], &t.file("b"));
            assert_eq!(t.read("b/a.txt"), "new");
            assert_eq!(t.has("a.txt"), verb == Verb::Copy);
            assert_eq!(t.names("b"), ["a (2).txt", "a.txt"]);
        }
    }

    #[test]
    fn one_answer_can_count_for_all() {
        let t = Temp::new().with(&[("a", "1"), ("b", "2"), ("to/a", "x"), ("to/b", "y")]);
        let script = Script::new(&[(Answer::Skip, true)]);
        transfer(Verb::Copy, &script, &[t.file("a"), t.file("b")], &t.file("to"));
        assert_eq!((t.read("to/a"), t.read("to/b"), script.asked.get()), ("x".into(), "y".into(), 1));
    }

    #[test]
    fn a_file_never_replaces_a_folder() {
        let t = Temp::new().with(&[("a", "file"), ("to/a/keep", "keep"), ("d/a/in", "in"), ("to2/a", "file2")]);
        // "Replace" is not possible here, so the question comes again.
        let script = Script::new(&[(Answer::Replace, true), (Answer::KeepBoth, false)]);
        transfer(Verb::Move, &script, &[t.file("a")], &t.file("to"));
        assert_eq!((t.read("to/a/keep"), t.read("to/a (2)")), ("keep".into(), "file".into()));
        transfer(Verb::Move, &Script::new(&[(Answer::Skip, false)]), &[t.file("d/a")], &t.file("to2"));
        assert_eq!((t.read("to2/a"), t.read("d/a/in")), ("file2".into(), "in".into()));
    }

    #[test]
    fn folders_are_merged_and_files_in_them_asked_about() {
        let t = Temp::new().with(&[("d/one", "1"), ("d/two", "2"), ("to/d/two", "old"), ("to/d/three", "3")]);
        let script = Script::new(&[(Answer::Replace, false), (Answer::Skip, false)]);
        transfer(Verb::Move, &script, &[t.file("d")], &t.file("to"));
        assert_eq!(t.names("to/d"), ["one", "three", "two"]);
        assert_eq!((t.read("to/d/two"), t.read("d/two")), ("old".into(), "2".into()));
        assert_eq!(t.names("d"), ["two"]);
    }

    #[test]
    fn a_folder_does_not_go_into_itself() {
        let t = Temp::new().with(&[("d/in/x", "x")]);
        symlink("d/in", t.0.join("link")).unwrap();
        for verb in [Verb::Copy, Verb::Move] {
            for folder in ["d", "d/in", "link"] {
                assert_eq!(transfer(verb, &Script::default(), &[t.file("d")], &t.file(folder)).len(), 1, "{verb:?} to {folder}");
            }
        }
        assert_eq!(t.read("d/in/x"), "x");
        assert_eq!((t.names(""), t.names("d/in")), (vec!["d".to_owned(), "link".into()], vec!["x".to_owned()]));
        // A folder with a similar name is something else.
        fs::create_dir(t.0.join("d2")).unwrap();
        assert!(transfer(Verb::Copy, &Script::default(), &[t.file("d")], &t.file("d2")).is_empty());
    }

    #[test]
    fn a_file_reached_by_two_paths_is_not_replaced_by_itself() {
        let t = Temp::new().with(&[("d/a", "a"), ("other/", "")]);
        symlink("d", t.0.join("same")).unwrap();
        assert!(transfer(Verb::Move, &Script::default(), &[t.file("d/a")], &t.file("same")).is_empty());
        assert_eq!(t.read("d/a"), "a");
        fs::hard_link(t.0.join("d/a"), t.0.join("other/a")).unwrap();
        assert!(transfer(Verb::Move, &Script::default(), &[t.file("d/a")], &t.file("other")).is_empty());
        assert_eq!((t.read("d/a"), t.read("other/a")), ("a".into(), "a".into()));
    }

    #[test]
    fn moves_to_another_disk() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/x", "x"), ("d/deep/y", "y"), ("f", "new")]);
        let b = b.with(&[("f", "old")]);
        symlink("/etc", a.0.join("d/link")).unwrap();
        assert!(transfer(Verb::Move, &Script::new(&[(Answer::Replace, false)]), &[a.file("d"), a.file("f")], &b.file("")).is_empty());
        assert_eq!((b.read("d/x"), b.read("d/deep/y"), b.read("f")), ("x".into(), "y".into(), "new".into()));
        assert_eq!(fs::read_link(b.0.join("d/link")).unwrap(), Path::new("/etc"));
        assert!(Path::new("/etc").exists() && a.names("").is_empty());
        assert_eq!(b.names(""), ["d", "f"]);
    }

    #[test]
    fn nothing_is_deleted_if_a_part_cannot_be_copied() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/a", "a"), ("d/z", "z")]);
        rustix::fs::mknodat(rustix::fs::CWD, a.0.join("d/pipe"), rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR, 0).unwrap();
        assert_eq!(transfer(Verb::Move, &Script::default(), &[a.file("d")], &b.file("")).len(), 1);
        assert_eq!(a.names("d"), ["a", "pipe", "z"]);
        assert_eq!((a.read("d/a"), a.read("d/z")), ("a".into(), "z".into()));
    }

    #[test]
    fn skipped_files_stay_when_moving_to_another_disk() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/one", "1"), ("d/two", "2")]);
        let b = b.with(&[("d/two", "old")]);
        transfer(Verb::Move, &Script::new(&[(Answer::Replace, false), (Answer::Skip, false)]), &[a.file("d")], &b.file(""));
        assert_eq!((a.names("d"), a.read("d/two")), (vec!["two".to_owned()], "2".into()));
        assert_eq!((b.read("d/one"), b.read("d/two")), ("1".into(), "old".into()));
    }

    #[test]
    fn a_lost_disk_is_told_once() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/1", "x"), ("d/2", "x"), ("d/3", "x")]);
        let gone = a.0.join("d/2");
        // The second file fails, and by then the disk is not there.
        fs::remove_file(&gone).unwrap();
        std::os::unix::fs::symlink("nowhere", &gone).unwrap();
        let script = Script::default();
        let cancel = gio::Cancellable::new();
        let mut engine = Engine::new(&script, &cancel);
        engine.transfer(Verb::Copy, &[a.file("d")], &b.file("")).unwrap();
        assert!(engine.broken.is_none());
        engine.disks = vec![Disk::unplugged()];
        engine.errors = vec!["one".into(), "two".into()];
        engine.sound = 1;
        assert!(engine.look_at_disks(false).is_err());
        assert_eq!(engine.errors, ["one"]);
        assert!(engine.broken.unwrap().contains("“Stick” was disconnected"));
    }

    #[test]
    fn everything_is_counted() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/1", "xx"), ("d/e/2", "xxx")]);
        let last = std::rc::Rc::new(RefCell::new(Progress::default()));
        let script = Script { on_progress: Some(Box::new({ let last = last.clone(); move |p| last.borrow_mut().clone_from(p) })), ..Default::default() };
        let cancel = gio::Cancellable::new();
        let mut engine = Engine::new(&script, &cancel);
        engine.transfer(Verb::Copy, &[a.file("d")], &b.file("")).unwrap();
        let end = engine.progress.clone();
        assert_eq!((end.done, end.total, end.items_done, end.items, end.counted), (5, 5, 4, 4, true));
        // What is skipped no longer counts.
        let script = Script::new(&[(Answer::Replace, true), (Answer::Skip, true)]);
        let mut engine = Engine::new(&script, &cancel);
        engine.transfer(Verb::Copy, &[a.file("d")], &b.file("")).unwrap();
        assert_eq!((engine.progress.done, engine.progress.total), (0, 0));
        assert!(last.borrow().counted);
    }

    #[test]
    fn cancelling_leaves_originals_and_no_unfinished_files() {
        let (a, b) = two_disks();
        let a = a.with(&[("d/a", "a")]);
        fs::write(a.0.join("d/big"), vec![7; 40 << 20]).unwrap();
        let cancel = gio::Cancellable::new();
        let hook = cancel.clone();
        let script = Script { on_progress: Some(Box::new(move |p| if p.done > 1 << 20 { hook.cancel() })), ..Default::default() };
        assert!(Engine::new(&script, &cancel).transfer(Verb::Move, &[a.file("d")], &b.file("")).is_err());
        assert_eq!(a.names("d"), ["a", "big"]);
        assert_eq!(fs::metadata(a.0.join("d/big")).unwrap().len(), 40 << 20);
        assert!(!b.has("d/big") && b.names("d").iter().all(|n| n == "a"));
    }

    #[test]
    fn a_failed_replacement_keeps_the_old_file() {
        let t = Temp::new().with(&[("a", "new"), ("to/a", "old")]);
        fs::set_permissions(t.0.join("a"), fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(transfer(Verb::Copy, &Script::new(&[(Answer::Replace, false)]), &[t.file("a")], &t.file("to")).len(), 1);
        assert_eq!((t.read("to/a"), t.names("to")), ("old".into(), vec!["a".to_owned()]));
    }

    #[test]
    fn a_name_taken_in_the_meantime_is_noticed() {
        let t = Temp::new().with(&[("a", "a"), ("b", "b")]);
        assert!(matches!(rename(&t.file("a"), &t.file("b"), false), Err(Rename::Taken)));
        assert_eq!(rename_to(&t.file("a"), "b").unwrap_err(), "There is already a file or folder with this name.");
        assert_eq!((t.read("a"), t.read("b")), ("a".into(), "b".into()));
        // The copy finds its name taken only when it is done.
        let late = t.0.join("to/a");
        fs::create_dir(t.0.join("to")).unwrap();
        let script = Script {
            on_progress: Some(Box::new(move |p| if p.done > 0 && !late.exists() { fs::write(&late, "late").unwrap() })),
            ..Script::new(&[(Answer::KeepBoth, false)])
        };
        transfer(Verb::Copy, &script, &[t.file("a")], &t.file("to"));
        assert_eq!((t.read("to/a"), t.read("to/a (2)")), ("late".into(), "a".into()));
    }

    #[test]
    fn renames_and_creates() {
        let t = Temp::new().with(&[("a", "a")]);
        for bad in ["", ".", "..", "x/y"] {
            assert!(rename_to(&t.file("a"), bad).is_err());
        }
        assert!(rename_to(&t.file("a"), "A").is_ok() && t.has("A"));
        for (folder, names) in [(true, ["New folder", "New folder (2)"]), (false, ["New.txt", "New (2).txt"])] {
            for name in names {
                assert_eq!(name_of(&create(&t.file(""), names[0], folder).unwrap()), name);
            }
        }
    }

    #[test]
    fn deleting_a_folder_spares_what_its_links_point_to() {
        let t = Temp::new().with(&[("d/deep/x", "x"), ("keep/y", "y"), ("other", "o")]);
        symlink(t.0.join("keep"), t.0.join("d/link")).unwrap();
        symlink(t.0.join("keep"), t.0.join("link")).unwrap();
        let (script, cancel) = (Script::default(), gio::Cancellable::new());
        let mut engine = Engine::new(&script, &cancel);
        engine.delete(&[t.file("d"), t.file("link")]).unwrap();
        assert!(engine.errors.is_empty(), "{:?}", engine.errors);
        assert_eq!((t.names(""), t.read("keep/y")), (vec!["keep".to_owned(), "other".into()], "y".into()));
    }
}
