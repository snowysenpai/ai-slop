//! Small pictures of pictures: from the cache that all desktops share if it is there, otherwise made here. Never on
//! the thread that draws the window.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};

use futures_channel::oneshot;
use gtk::gdk::{self, gdk_pixbuf::Pixbuf};
use gtk::prelude::*;
use gtk::glib;

use crate::files::Meta;

/// Pictures above this size are not worth the memory.
const LARGEST: u64 = 100 << 20;
/// How many finished pictures are kept.
const KEPT: usize = 400;

struct Job {
    path: PathBuf,
    uri: String,
    modified: i64,
    pixels: i32,
    is_image: bool,
    wanted: Arc<AtomicBool>,
    reply: oneshot::Sender<Option<gdk::Texture>>,
}

/// Dropping it means the picture is no longer needed.
pub struct Ticket(Arc<AtomicBool>);

impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

type Queue = (Mutex<Vec<Job>>, Condvar);
static QUEUE: LazyLock<Arc<Queue>> = LazyLock::new(|| {
    let queue = Arc::new(Queue::default());
    for _ in 0..2 {
        let queue = queue.clone();
        std::thread::spawn(move || work(&queue));
    }
    queue
});

fn lock(queue: &Queue) -> MutexGuard<'_, Vec<Job>> {
    queue.0.lock().unwrap_or_else(PoisonError::into_inner)
}

fn work(queue: &Queue) {
    loop {
        let mut jobs = lock(queue);
        // The newest first: that is what the user is looking at.
        let job = loop {
            match jobs.pop() {
                Some(job) if job.wanted.load(Ordering::Relaxed) => break job,
                Some(_) => {}
                None => jobs = queue.1.wait(jobs).unwrap_or_else(PoisonError::into_inner),
            }
        };
        drop(jobs);
        let picture = cached(&glib::user_cache_dir().join("thumbnails"), &job.uri, job.modified, job.pixels)
            .or_else(|| if job.is_image { load(&job.path, job.pixels) } else { None });
        // Nobody waits any more if this fails.
        job.reply.send(picture.map(|p| gdk::Texture::for_pixbuf(&p))).ok();
    }
}

fn load(path: &Path, pixels: i32) -> Option<Pixbuf> {
    // Damaged or unknown pictures keep the icon of their type.
    let picture = Pixbuf::from_file_at_scale(path, pixels, pixels, true).ok()?;
    picture.apply_embedded_orientation().or(Some(picture))
}

/// A picture made by some other program, unless the file has changed since.
fn cached(folder: &Path, uri: &str, modified: i64, pixels: i32) -> Option<Pixbuf> {
    let name = format!("{}.png", glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri)?);
    [("normal", 128), ("large", 256), ("x-large", 512)].into_iter().filter(|(_, size)| *size >= pixels).find_map(|(size, _)| {
        let path = folder.join(size).join(&name);
        // Most files have none, and asking the loader is slower.
        let picture = path.exists().then(|| Pixbuf::from_file(&path).ok())??;
        (picture.option("tEXt::Thumb::MTime")?.parse() == Ok(modified)).then_some(picture)
    })
}

type Known = HashMap<(String, i64, i32), Option<gdk::Texture>>;
thread_local!(static DONE: RefCell<Known> = RefCell::default());

/// Calls back with a picture of the file, now or later, if there is one.
pub fn request(meta: &Meta, pixels: i32, show: impl FnOnce(&gdk::Texture) + 'static) -> Option<Ticket> {
    let is_image = meta.content.starts_with("image/") && meta.size <= LARGEST;
    let possible = is_image || meta.content.starts_with("video/") || meta.content == "application/pdf";
    let path = meta.file.0.path().filter(|_| possible && !meta.is_dir)?;
    let key = (meta.uri(), meta.modified, pixels);
    if let Some(done) = DONE.with_borrow(|d| d.get(&key).cloned()) {
        if let Some(picture) = done {
            show(&picture);
        }
        return None;
    }
    let wanted = Arc::new(AtomicBool::new(true));
    let (reply, answer) = oneshot::channel();
    lock(&QUEUE).push(Job { path, uri: key.0.clone(), modified: key.1, pixels, is_image, wanted: wanted.clone(), reply });
    QUEUE.1.notify_one();
    let ticket = Ticket(wanted.clone());
    glib::spawn_future_local(async move {
        let Ok(picture) = answer.await else { return };
        if let (Some(picture), true) = (&picture, wanted.load(Ordering::Relaxed)) {
            show(picture);
        }
        DONE.with_borrow_mut(|done| {
            if done.len() >= KEPT {
                done.clear();
            }
            done.insert(key, picture);
        });
    });
    Some(ticket)
}

/// Shows a file's icon, and its picture as soon as there is one.
pub fn fill(image: &gtk::Image, meta: &Meta, size: i32) -> Option<Ticket> {
    image.set_pixel_size(size);
    image.set_from_gicon(&meta.gicon());
    if size < 40 {
        return None;
    }
    let weak = image.downgrade();
    request(meta, size * image.scale_factor(), move |picture| {
        if let Some(image) = weak.upgrade() {
            image.set_paintable(Some(picture));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_cache_is_used_while_it_is_fresh() {
        let folder = std::env::temp_dir().join(format!("snowy-explorer-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("large")).unwrap();
        let uri = "file:///home/x/a.png";
        let name = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri).unwrap();
        let picture = Pixbuf::new(gdk::gdk_pixbuf::Colorspace::Rgb, false, 8, 200, 100).unwrap();
        picture.fill(0xff0000ff);
        picture.savev(folder.join(format!("large/{name}.png")), "png", &[("tEXt::Thumb::MTime", "42")]).unwrap();
        let width = |modified, pixels| cached(&folder, uri, modified, pixels).map(|p| p.width());
        let found = (width(42, 96), width(43, 96), width(42, 300));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, (Some(200), None, None));
    }
}
