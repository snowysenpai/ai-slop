//! The pages with emoji, kaomoji and symbols beside the clipboard. The emoji and their English names come with GTK.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};
use snowy_ui::plain;

const DATA: &str = "/org/gtk/libgtk/emoji/en.data";
const KIND: &str = "a(aussasasu)";
/// Turkish words for them, where that package is installed.
const TURKISH: &str = "/usr/share/unicode/cldr/common/annotations/tr.xml";
const RECENT: usize = 32;

/// The groups of the data that make up a category, what stands for it, and its name.
const CATEGORIES: [(&[u32], &str, &str); 8] = [
    (&[0], "😀", "Smileys"),
    (&[1], "👋", "People"),
    (&[3], "🐻", "Animals and nature"),
    (&[4], "🍔", "Food and drink"),
    (&[5], "🚗", "Travel and places"),
    (&[6], "⚽", "Activities"),
    (&[7], "💡", "Objects"),
    (&[8, 9], "❤️", "Symbols and flags"),
];

pub const KAOMOJI: &[&str] = &[
    "(｡◕‿◕｡)", "(◕‿◕)", "(^_^)", "(^▽^)", "(≧▽≦)", "(*^▽^*)", "ヽ(•‿•)ノ", "\\(^o^)/", "(づ｡◕‿‿◕｡)づ", "(っ◔◡◔)っ", "(♥‿♥)", "(｡♥‿♥｡)",
    "(ˆ⌣ˆ)", "(¬‿¬)", "( ͡° ͜ʖ ͡°)", "(◠‿◠)", "ʕ•ᴥ•ʔ", "(=^･ω･^=)", "(•̀ᴗ•́)و", "(ง'̀-'́)ง", "ᕙ(⇀‸↼)ᕗ", "¯\\_(ツ)_/¯", "(・_・;)", "(-_-)",
    "(¬_¬)", "(ಠ_ಠ)", "(ಥ﹏ಥ)", "(T_T)", "(╥﹏╥)", "(；´д｀)", "(>_<)", "(×_×)", "(⊙_⊙)", "(°ロ°)", "Σ(°△°)", "(O_O)", "(╯°□°)╯︵ ┻━┻",
    "┬─┬ノ( º _ ºノ)", "(ノಠ益ಠ)ノ", "(#`Д´)", "(－‸ლ)", "( -_-)旦~", "(∩^o^)⊃━☆", "(•_•) ( •_•)>⌐■-■ (⌐■_■)", "(⌐■_■)", "♪~ ᕕ(ᐛ)ᕗ", "(￣ー￣)ゞ", "(_ _)zzz",
];

pub const SYMBOLS: &[&str] = &[
    "₺", "€", "$", "£", "¥", "₿", "¢", "%", "‰", "°", "©", "®", "™", "§", "¶", "†", "‡", "•", "…", "–", "—", "‘", "’", "“", "”", "«", "»", "¿", "¡",
    "±", "×", "÷", "≈", "≠", "≤", "≥", "∞", "√", "∑", "∏", "∫", "∂", "∆", "∅", "∈", "∉", "∩", "∪", "⊂", "⊃", "∀", "∃", "¬", "∧", "∨", "½", "⅓",
    "¼", "¾", "¹", "²", "³", "⁴", "ⁿ", "₀", "₁", "₂", "₃", "←", "↑", "→", "↓", "↔", "↕", "⇐", "⇒", "⇔", "↩", "↪", "✓", "✗", "★", "☆", "♥", "♡",
    "♦", "♣", "♠", "♪", "♫", "■", "□", "▲", "△", "▼", "▽", "●", "○", "◆", "◇", "α", "β", "γ", "δ", "ε", "θ", "λ", "μ", "π", "σ", "τ", "φ", "ω", "Ω",
    "Â", "â", "Î", "î", "Û", "û", "É", "é", "ß", "ñ", "ø", "å", "æ",
];

struct Emoji {
    text: String,
    /// What the search looks through.
    words: String,
    group: u32,
}

/// Without the skin tone that the data puts in: the yellow ones.
fn text_of(codes: &[u32]) -> String {
    codes.iter().filter(|c| !(0x1f3fb..=0x1f3ff).contains(*c)).filter_map(|c| char::from_u32(*c)).filter(|c| *c != '\0').collect()
}

fn load() -> Vec<Emoji> {
    let Ok(data) = gio::resources_lookup_data(DATA, gio::ResourceLookupFlags::NONE) else {
        eprintln!("this GTK has no list of emoji");
        return Vec::new();
    };
    let Ok(kind) = glib::VariantTy::new(KIND) else { return Vec::new() };
    let all = glib::Variant::from_bytes_with_type(&data, kind);
    let mut seen = HashSet::new();
    let mut found: Vec<Emoji> = all
        .iter()
        .filter_map(|entry| entry.get::<(Vec<u32>, String, String, Vec<String>, Vec<String>, u32)>())
        .map(|(codes, name, _, words, _, group)| Emoji {
            text: text_of(&codes),
            words: plain(&format!("{name} {}", words.join(" "))),
            group,
        })
        .filter(|emoji| !emoji.text.is_empty() && seen.insert(emoji.text.clone()))
        .collect();
    let turkish = std::fs::read_to_string(TURKISH).map(|text| annotations(&text)).unwrap_or_default();
    for emoji in &mut found {
        if let Some(words) = turkish.get(emoji.text.trim_end_matches('\u{fe0f}')) {
            emoji.words += words;
        }
    }
    found
}

/// Lines such as `<annotation cp="😀">gülen yüz | mutlu</annotation>`.
fn annotations(text: &str) -> std::collections::HashMap<String, String> {
    let mut found = std::collections::HashMap::<String, String>::new();
    for line in text.lines() {
        let Some((sign, rest)) = line.trim().strip_prefix("<annotation cp=\"").and_then(|l| l.split_once('"')) else { continue };
        let Some(words) = rest.split_once('>').and_then(|(_, words)| words.strip_suffix("</annotation>")) else { continue };
        let entry = found.entry(sign.trim_end_matches('\u{fe0f}').to_owned()).or_default();
        *entry += &format!(" {}", plain(words));
    }
    found
}

fn search<'a>(all: &'a [Emoji], question: &str) -> Vec<&'a Emoji> {
    let question = plain(question.trim());
    let mut found: Vec<(bool, &Emoji)> = all
        .iter()
        .filter(|emoji| question.split_whitespace().all(|word| emoji.words.split([' ', '|']).any(|w| w.starts_with(word))))
        .map(|emoji| (!emoji.words.starts_with(&question), emoji))
        .collect();
    found.sort_by_key(|(later, _)| *later);
    found.into_iter().map(|(_, emoji)| emoji).collect()
}

fn recent_path() -> PathBuf {
    let home = || glib::home_dir().join(".local/state");
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(home).join("snowy/emoji.json")
}

type Pick = Rc<dyn Fn(&str)>;

/// Many small texts to choose from.
pub fn grid(columns: u32, class: &str, pick: Pick) -> (gtk::ScrolledWindow, gtk::StringList) {
    let list = gtk::StringList::new(&[]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&gtk::Label::new(None)));
        }
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        if let (Some(label), Some(text)) = (item.child().and_downcast::<gtk::Label>(), item.item().and_downcast::<gtk::StringObject>()) {
            label.set_label(&text.string());
        }
    });
    let view = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(list.clone())))
        .factory(&factory)
        .min_columns(columns)
        .max_columns(columns)
        .single_click_activate(true)
        .css_classes(["signs", class])
        .build();
    let texts = list.clone();
    view.connect_activate(move |_, index| {
        if let Some(text) = texts.string(index) {
            pick(&text);
        }
    });
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&view).build();
    (scroll, list)
}

pub fn fill(list: &gtk::StringList, texts: &[&str]) {
    list.splice(0, list.n_items(), texts);
}

pub struct Page {
    pub area: gtk::Box,
    entry: gtk::Text,
    list: gtk::StringList,
    scroll: gtk::ScrolledWindow,
    title: gtk::Label,
    /// Read when the page is needed first.
    all: std::cell::OnceCell<Vec<Emoji>>,
    recent: RefCell<Vec<String>>,
}

impl Page {
    pub fn new(pick: Pick) -> Rc<Self> {
        let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let entry = gtk::Text::builder().placeholder_text("Search emoji").hexpand(true).build();
        let bar = gtk::Box::builder().spacing(10).css_classes(["search", "emoji-search"]).build();
        bar.append(&snowy_ui::glyph::Glyph::new(snowy_ui::glyph::SEARCH, 14).area);
        bar.append(&entry);
        area.append(&bar);
        let categories = gtk::Box::builder().homogeneous(true).css_classes(["categories"]).build();
        area.append(&categories);
        let title = gtk::Label::builder().xalign(0.0).css_classes(["signs-title"]).build();
        area.append(&title);
        let recent = std::fs::read(recent_path()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();

        let this = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let page = weak.clone();
            let (scroll, list) = grid(8, "emoji", Rc::new(move |text| {
                if let Some(page) = page.upgrade() {
                    page.remember(text);
                }
                pick(text);
            }));
            area.append(&scroll);
            Self { area, entry, list, scroll, title, all: std::cell::OnceCell::new(), recent: RefCell::new(recent) }
        });
        let button = |sign: &str, tip: &str, action: Box<dyn Fn(&Self)>| {
            let button = gtk::Button::builder().label(sign).tooltip_text(tip).css_classes(["category"]).focusable(false).build();
            let weak = Rc::downgrade(&this);
            button.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.entry.set_text("");
                    action(&page);
                }
            });
            categories.append(&button);
        };
        button("🕘", "Recently used", Box::new(Self::show_recent));
        for (index, (_, sign, name)) in CATEGORIES.iter().enumerate() {
            button(sign, name, Box::new(move |page| page.show_category(index)));
        }
        let weak = Rc::downgrade(&this);
        this.entry.connect_changed(move |entry| {
            let Some(page) = weak.upgrade() else { return };
            let question = entry.text();
            if question.trim().is_empty() {
                page.show_start();
            } else {
                let found = search(page.all(), &question);
                page.show(if found.is_empty() { "Nothing found" } else { "Search results" }, found.iter().map(|e| e.text.as_str()).collect());
            }
        });
        let weak = Rc::downgrade(&this);
        this.entry.connect_activate(move |entry| {
            let Some(page) = weak.upgrade().filter(|_| !entry.text().trim().is_empty()) else { return };
            // Enter takes the first one.
            let view = page.scroll.child().and_downcast::<gtk::GridView>();
            if let Some(view) = view.filter(|_| page.list.n_items() > 0) {
                view.emit_by_name::<()>("activate", &[&0u32]);
            }
        });
        this
    }

    fn all(&self) -> &[Emoji] {
        self.all.get_or_init(load)
    }

    /// As the page looks when it opens.
    pub fn open(&self) {
        self.entry.set_text("");
        self.show_start();
        self.entry.grab_focus();
    }

    fn show_start(&self) {
        if self.recent.borrow().is_empty() { self.show_category(0) } else { self.show_recent() }
    }

    fn show_recent(&self) {
        let recent = self.recent.borrow();
        self.show("Recently used", recent.iter().map(String::as_str).collect());
    }

    fn show_category(&self, index: usize) {
        let (groups, _, name) = CATEGORIES[index];
        self.show(name, self.all().iter().filter(|e| groups.contains(&e.group)).map(|e| e.text.as_str()).collect());
    }

    fn show(&self, title: &str, texts: Vec<&str>) {
        self.title.set_label(title);
        fill(&self.list, &texts);
        self.scroll.vadjustment().set_value(0.0);
    }

    fn remember(&self, text: &str) {
        let mut recent = self.recent.borrow_mut();
        recent.retain(|old| old != text);
        recent.insert(0, text.to_owned());
        recent.truncate(RECENT);
        let path = recent_path();
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        if let Err(err) = written.and_then(|()| std::fs::write(&path, serde_json::to_vec(&*recent)?)) {
            eprintln!("could not remember the emoji: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_are_yellow() {
        assert_eq!(text_of(&[0x1f91a, 0x1f3fb]), "🤚");
        assert_eq!(text_of(&[0x1f600]), "😀");
    }

    #[test]
    fn words_in_both_languages() {
        let turkish = annotations("<x>\n<annotation cp=\"😀\">gülen yüz | mutlu</annotation>\n<annotation cp=\"😀\" type=\"tts\">sırıtan</annotation>");
        let emoji = |text: &str, words: &str| Emoji { text: text.into(), words: words.into(), group: 0 };
        let all = [emoji("a", "face with tears"), emoji("😀", &format!("grinning face{}", turkish["😀"])), emoji("b", "tears")];
        let found = |question| search(&all, question).iter().map(|e| e.text.as_str()).collect::<Vec<_>>();
        assert_eq!(found("GÜLEN"), ["😀"]);
        assert_eq!(found("mut"), ["😀"]);
        assert_eq!(found("tears"), ["b", "a"]);
        assert!(found("ears").is_empty());
    }
}
