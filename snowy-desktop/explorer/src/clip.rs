//! Files on the clipboard, in the forms that GNOME, KDE and GTK programs understand.

use std::cell::RefCell;
use std::collections::HashSet;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::ops::Verb;

const GNOME: &str = "x-special/gnome-copied-files";
const KDE: &str = "application/x-kde-cutselection";

// What was cut here, to draw it paler.
thread_local!(static CUT: RefCell<HashSet<String>> = RefCell::default());

pub fn is_cut(uri: &str) -> bool {
    CUT.with_borrow(|cut| cut.contains(uri))
}

pub fn provider(files: &[gio::File], cut: bool) -> gdk::ContentProvider {
    let uris: Vec<_> = files.iter().map(|f| f.uri().to_string()).collect();
    let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(files).to_value()),
        gdk::ContentProvider::for_bytes(GNOME, &glib::Bytes::from_owned(gnome)),
        gdk::ContentProvider::for_bytes(KDE, &glib::Bytes::from_static(if cut { b"1" } else { b"0" })),
    ])
}

pub fn set(clipboard: &gdk::Clipboard, files: &[gio::File], cut: bool) {
    match clipboard.set_content(Some(&provider(files, cut))) {
        // After the change, which forgets what was cut before.
        Ok(()) => CUT.set(if cut { files.iter().map(|f| f.uri().into()).collect() } else { HashSet::new() }),
        Err(err) => eprintln!("could not use the clipboard: {err}"),
    }
}

pub fn has_files(clipboard: &gdk::Clipboard) -> bool {
    let formats = clipboard.formats();
    formats.contains_type(gdk::FileList::static_type()) || formats.contain_mime_type(GNOME) || formats.contain_mime_type("text/uri-list")
}

/// Forgets the paler files once something else is on the clipboard.
pub fn changed(clipboard: &gdk::Clipboard) {
    if !clipboard.is_local() || !has_files(clipboard) {
        CUT.set(HashSet::new());
    }
}

pub fn clear(clipboard: &gdk::Clipboard) {
    CUT.set(HashSet::new());
    if let Err(err) = clipboard.set_content(gdk::ContentProvider::NONE) {
        eprintln!("could not empty the clipboard: {err}");
    }
}

async fn text(clipboard: &gdk::Clipboard, kind: &str) -> Result<Option<String>, glib::Error> {
    if !clipboard.formats().contain_mime_type(kind) {
        return Ok(None);
    }
    let (stream, _) = clipboard.read_future(&[kind], glib::Priority::DEFAULT).await?;
    let mut all = Vec::new();
    loop {
        let part = stream.read_bytes_future(1 << 16, glib::Priority::DEFAULT).await?;
        if part.is_empty() {
            return Ok(Some(String::from_utf8_lossy(&all).into_owned()));
        }
        all.extend_from_slice(&part);
    }
}

/// The files on the clipboard, and whether they are to be copied or moved.
pub async fn get(clipboard: &gdk::Clipboard) -> Result<(Verb, Vec<gio::File>), glib::Error> {
    if let Some(found) = text(clipboard, GNOME).await?.as_deref().and_then(read_gnome) {
        return Ok(found);
    }
    let cut = text(clipboard, KDE).await?.is_some_and(|t| t.starts_with('1'));
    let files = text(clipboard, "text/uri-list").await?.map(|t| read_uris(&t)).unwrap_or_default();
    Ok((if cut { Verb::Move } else { Verb::Copy }, files))
}

fn read_uris(text: &str) -> Vec<gio::File> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(gio::File::for_uri).collect()
}

fn read_gnome(text: &str) -> Option<(Verb, Vec<gio::File>)> {
    let (verb, uris) = text.split_once('\n')?;
    let verb = match verb.trim() {
        "cut" => Verb::Move,
        "copy" => Verb::Copy,
        _ => return None,
    };
    Some((verb, read_uris(uris))).filter(|(_, files)| !files.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_other_file_managers_write() {
        let (verb, files) = read_gnome("cut\nfile:///a%20b\nfile:///c").unwrap();
        assert!(verb == Verb::Move && files[0].path().unwrap().to_str() == Some("/a b") && files.len() == 2);
        assert!(read_gnome("copy\n").is_none() && read_gnome("nonsense").is_none());
        assert_eq!(read_uris("# note\r\nfile:///a\r\n\r\nfile:///b\r\n").len(), 2);
    }
}
