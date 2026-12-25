//! What the lists show: reading folders, searching, and the words for dates, sizes and types.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::rc::Rc;

use futures_channel::mpsc::UnboundedSender;
use gtk::prelude::*;
use gtk::{gio, glib};
use snowy_ui::plain;

const WANTED: &str = "standard::name,standard::display-name,standard::type,standard::size,standard::is-hidden,standard::is-backup,\
    standard::is-symlink,standard::content-type,standard::icon,standard::target-uri,time::modified,access::can-execute,\
    trash::orig-path,trash::deletion-date";
/// More results than this help nobody.
const MOST_RESULTS: usize = 5000;

/// One file as a list shows it. Made on another thread, so the icon is still text.
#[derive(Clone, PartialEq)]
pub struct Meta {
    pub file: File,
    pub name: String,
    pub is_dir: bool,
    pub hidden: bool,
    pub link: bool,
    pub executable: bool,
    pub size: u64,
    /// Seconds since 1970; when it was deleted for things in the trash.
    pub modified: i64,
    pub content: String,
    pub kind: String,
    pub icon: String,
    /// Where it was before it was deleted.
    pub origin: Option<PathBuf>,
    /// Where a shortcut in the network leads.
    pub target: Option<String>,
}

/// A file that is compared by its address.
#[derive(Clone, Debug)]
pub struct File(pub gio::File);

impl PartialEq for File {
    fn eq(&self, other: &Self) -> bool {
        self.0.equal(&other.0)
    }
}

impl Meta {
    fn new(file: gio::File, info: &gio::FileInfo) -> Self {
        // A disk that went away leaves files without a type.
        let has_type = info.has_attribute("standard::type");
        let is_dir = has_type && (matches!(info.file_type(), gio::FileType::Directory | gio::FileType::Mountable)
            || (info.file_type() == gio::FileType::Shortcut && info.has_attribute("standard::target-uri")));
        let name = info.display_name().to_string();
        let mut content = info.content_type().unwrap_or_default().to_string();
        if content == "application/x-zerosize" {
            // An empty text file is still for the text editor.
            content = gio::content_type_guess(Some(name.as_str()), &[]).0.into();
        }
        let deleted = info.deletion_date().map(|d| d.to_unix());
        let flag = |name| info.has_attribute(name) && info.boolean(name);
        Self {
            kind: if is_dir { "File folder".into() } else { kind(&name) },
            is_dir,
            hidden: flag("standard::is-hidden") || flag("standard::is-backup"),
            link: flag("standard::is-symlink"),
            executable: flag("access::can-execute"),
            size: if info.has_attribute("standard::size") && !is_dir { info.size().max(0) as u64 } else { 0 },
            modified: deleted.unwrap_or(info.attribute_uint64("time::modified") as i64),
            content,
            icon: info.icon().and_then(|i| i.to_string()).unwrap_or_default().into(),
            origin: info.attribute_byte_string("trash::orig-path").map(|p| PathBuf::from(p.as_str())),
            target: info.attribute_string("standard::target-uri").map(Into::into),
            file: File(file),
            name,
        }
    }

    pub fn gicon(&self) -> gio::Icon {
        gio::Icon::for_string(&self.icon).unwrap_or_else(|_| gio::ThemedIcon::new("text-x-generic").upcast())
    }

    pub fn uri(&self) -> String {
        self.file.0.uri().into()
    }

    /// Where opening a folder leads.
    pub fn destination(&self) -> gio::File {
        self.target.as_deref().map_or_else(|| self.file.0.clone(), gio::File::for_uri)
    }
}

/// A row of a list: the file, and its name in a form that is quick to compare.
pub struct Row {
    pub meta: Rc<Meta>,
    key: glib::FilenameCollationKey,
}

impl Row {
    pub fn new(meta: Meta) -> glib::BoxedAnyObject {
        let key = glib::FilenameCollationKey::from(meta.name.to_lowercase());
        glib::BoxedAnyObject::new(Self { meta: Rc::new(meta), key })
    }
}

/// The file behind an object of a list.
pub fn meta(object: &impl IsA<glib::Object>) -> Option<Rc<Meta>> {
    Some(object.dynamic_cast_ref::<glib::BoxedAnyObject>()?.borrow::<Row>().meta.clone())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Name,
    Date,
    Type,
    Size,
    Folder,
}

/// Folders always come first, and equal files are ordered by name.
pub fn compare(a: &Row, b: &Row, sort: Sort, descending: bool) -> Ordering {
    let (x, y) = (&a.meta, &b.meta);
    let order = match sort {
        Sort::Name => Ordering::Equal,
        Sort::Date => x.modified.cmp(&y.modified),
        Sort::Type => x.kind.cmp(&y.kind),
        Sort::Size => x.size.cmp(&y.size),
        Sort::Folder => x.file.0.parent().map(|p| p.parse_name()).cmp(&y.file.0.parent().map(|p| p.parse_name())),
    };
    let order = order.then_with(|| a.key.cmp(&b.key));
    y.is_dir.cmp(&x.is_dir).then(if descending { order.reverse() } else { order })
}

/// Reads a folder. Blocks.
pub fn list(folder: &gio::File, cancel: &gio::Cancellable) -> Result<Vec<Meta>, glib::Error> {
    let all = folder.enumerate_children(WANTED, gio::FileQueryInfoFlags::NONE, Some(cancel))?;
    let mut files = Vec::new();
    while let Some(info) = all.next_file(Some(cancel))? {
        files.push(Meta::new(all.child(&info), &info));
    }
    Ok(files)
}

/// Looks at one file. Blocks.
pub fn look(file: &gio::File) -> Result<Meta, glib::Error> {
    let info = file.query_info(WANTED, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)?;
    Ok(Meta::new(file.clone(), &info))
}

pub fn matches(name: &str, query: &str) -> bool {
    let name = plain(name);
    plain(query).split_whitespace().all(|word| name.contains(word))
}

/// Looks for names below a folder and sends what it finds in batches, nearest folders first. Blocks.
pub fn search(root: gio::File, query: &str, hidden: bool, found: &UnboundedSender<Vec<Meta>>, cancel: &gio::Cancellable) {
    let mut waiting = std::collections::VecDeque::from([root]);
    let (mut batch, mut count, mut sent) = (Vec::new(), 0, std::time::Instant::now());
    while let Some(folder) = waiting.pop_front() {
        // These are not files, and endless.
        if cancel.is_cancelled() || folder.path().is_some_and(|p| p.starts_with("/proc") || p.starts_with("/sys")) {
            continue;
        }
        // A folder that cannot be read has nothing to find.
        let Ok(all) = folder.enumerate_children(WANTED, gio::FileQueryInfoFlags::NONE, Some(cancel)) else { continue };
        while let Ok(Some(info)) = all.next_file(Some(cancel)) {
            let meta = Meta::new(all.child(&info), &info);
            if meta.hidden && !hidden {
                continue;
            }
            // A link could lead round in circles.
            if meta.is_dir && !meta.link && meta.target.is_none() {
                waiting.push_back(meta.file.0.clone());
            }
            if matches(&meta.name, query) {
                batch.push(meta);
                count += 1;
            }
            if count >= MOST_RESULTS {
                break;
            }
        }
        let end = count >= MOST_RESULTS;
        if !batch.is_empty() && (end || sent.elapsed().as_millis() > 150) {
            sent = std::time::Instant::now();
            if found.unbounded_send(std::mem::take(&mut batch)).is_err() {
                return;
            }
        }
        if end {
            return;
        }
    }
    // Nobody is listening any more if this fails.
    found.unbounded_send(batch).ok();
}

fn kind(name: &str) -> String {
    let extension = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() && extension.len() < 12 && !extension.contains(' ') => extension,
        _ => return "File".into(),
    };
    match extension.to_lowercase().as_str() {
        "desktop" => "Shortcut".into(),
        "txt" => "Text Document".into(),
        "zip" => "Compressed (zipped) Folder".into(),
        _ => format!("{} File", extension.to_uppercase()),
    }
}

fn comma() -> bool {
    thread_local!(static COMMA: bool = glib::format_size(1500).contains(','));
    COMMA.with(|c| *c)
}

/// Three digits like Windows, with the decimal sign of the user's language.
pub fn size(bytes: u64) -> String {
    let text = size_with_point(bytes);
    if comma() { text.replace('.', ",") } else { text }
}

fn size_with_point(bytes: u64) -> String {
    if bytes < 1024 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let (mut value, mut unit) = (bytes as f64 / 1024.0, 0);
    while value >= 999.5 && unit < 4 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if value < 9.995 { 2 } else if value < 99.95 { 1 } else { 0 };
    format!("{value:.digits$} {}", ["KB", "MB", "GB", "TB", "PB"][unit])
}

/// Date and time as the user's language writes them.
pub fn date(seconds: i64) -> String {
    let Ok(time) = glib::DateTime::from_unix_local(seconds) else { return String::new() };
    if seconds == 0 {
        return String::new();
    }
    // The full time of the language tells whether it counts to 12 or to 24.
    let afternoon = glib::DateTime::from_local(2000, 1, 1, 15, 0, 0.0).and_then(|t| t.format("%X"));
    let to_24 = afternoon.is_ok_and(|t| t.contains("15"));
    time.format(if to_24 { "%x %H:%M" } else { "%x %-I:%M %p" }).map(Into::into).unwrap_or_default()
}

pub fn items(count: u32) -> String {
    if count == 1 { "1 item".into() } else { format!("{count} items") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, is_dir: bool, size: u64) -> glib::BoxedAnyObject {
        Row::new(Meta {
            file: File(gio::File::for_path(format!("/x/{name}"))),
            name: name.into(),
            is_dir,
            hidden: false,
            link: false,
            executable: false,
            size,
            modified: 0,
            content: String::new(),
            kind: kind(name),
            icon: String::new(),
            origin: None,
            target: None,
        })
    }

    #[test]
    fn sizes_have_three_digits() {
        let sizes = [0, 1, 1023, 2263, 22_630, 226_300, 1_048_000, 5 << 30, 3 << 40].map(size_with_point);
        assert_eq!(sizes, ["0 bytes", "1 byte", "1023 bytes", "2.21 KB", "22.1 KB", "221 KB", "1.00 MB", "5.00 GB", "3.00 TB"]);
    }

    #[test]
    fn types_come_from_the_ending() {
        let kinds = ["a.PNG", "b.txt", "Makefile", ".bashrc", "x.desktop", "Dr. No"].map(kind);
        assert_eq!(kinds, ["PNG File", "Text Document", "File", "File", "Shortcut", "File"]);
    }

    #[test]
    fn folders_come_first_in_every_order() {
        let rows = [row("b10", false, 5), row("B2", false, 9), row("z", true, 0), row("a", false, 9)];
        let order = |sort, descending| {
            let mut names: Vec<_> = rows.iter().map(|r| r.borrow::<Row>()).collect();
            names.sort_by(|a, b| compare(a, b, sort, descending));
            names.iter().map(|r| r.meta.name.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(order(Sort::Name, false), "z a B2 b10");
        assert_eq!(order(Sort::Name, true), "z b10 B2 a");
        assert_eq!(order(Sort::Size, false), "z b10 a B2");
    }

    #[test]
    fn names_are_found_by_words_in_any_case() {
        assert!(matches("İstanbul Tatil.JPG", "tatil ist"));
        assert!(matches("IŞIK.txt", "ışık") && !matches("a.txt", "b"));
    }

    #[test]
    fn search_goes_into_folders() {
        let root = std::env::temp_dir().join(format!("snowy-explorer-search-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join(".secret")).unwrap();
        for name in ["a/b/find me", "find.txt", ".secret/find", "other"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        std::os::unix::fs::symlink(&root, root.join("a/loop")).unwrap();
        let run = |hidden| {
            let (sender, mut receiver) = futures_channel::mpsc::unbounded();
            search(gio::File::for_path(&root), "FIND", hidden, &sender, &gio::Cancellable::new());
            drop(sender);
            let mut names = Vec::new();
            while let Ok(batch) = receiver.try_recv() {
                names.extend(batch.into_iter().map(|m| m.name));
            }
            names
        };
        let (visible, all) = (run(false), run(true));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(visible, ["find.txt", "find me"]);
        assert_eq!(all.len(), 3);
    }
}
