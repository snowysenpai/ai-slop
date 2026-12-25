//! The keyboard layouts that the system knows, from the list of xkeyboard-config.

const LIST: &str = "/usr/share/X11/xkb/rules/evdev.xml";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// "tr", or with a variant "tr+f".
    pub id: String,
    /// "Turkish (F)"
    pub name: String,
    /// "TUR", as Windows shows it on the taskbar.
    pub code: String,
}

/// In the order of their names.
pub fn all() -> Vec<Layout> {
    let mut all = std::fs::read_to_string(LIST).map(|text| read(&text)).unwrap_or_default();
    all.sort_by_key(|layout| layout.name.to_lowercase());
    all
}

/// The one by this ID; one that the list does not have shows its ID.
pub fn find(all: &[Layout], id: &str) -> Layout {
    let known = all.iter().find(|layout| layout.id == id).cloned();
    known.unwrap_or_else(|| Layout { id: id.into(), name: id.into(), code: short(id) })
}

fn short(id: &str) -> String {
    id.split('+').next().unwrap_or(id).chars().take(3).collect::<String>().to_uppercase()
}

/// The file has one element per line, and nothing in it goes deeper than variants of layouts.
fn read(text: &str) -> Vec<Layout> {
    let mut found: Vec<Layout> = Vec::new();
    let mut base = Layout::default();
    let mut now: Option<Layout> = None;
    let mut variant = false;
    let list = text.split_once("<layoutList>").and_then(|(_, rest)| rest.split_once("</layoutList>")).map_or("", |(list, _)| list);
    for line in list.lines().map(str::trim) {
        match line {
            "<layout>" => variant = false,
            "<variant>" => variant = true,
            "<configItem>" | "<configItem popularity=\"exotic\">" => now = Some(Layout::default()),
            "</configItem>" => {
                let Some(mut layout) = now.take() else { continue };
                if variant {
                    layout.id = format!("{}+{}", base.id, layout.id);
                    if layout.code.is_empty() {
                        layout.code = base.code.clone();
                    }
                } else {
                    if layout.code.is_empty() {
                        layout.code = short(&layout.id);
                    }
                    base = layout.clone();
                }
                // Meant for writing one's own.
                if base.id != "custom" {
                    found.push(layout);
                }
            }
            _ => {
                let Some(layout) = &mut now else { continue };
                let value = |tag: &str| line.strip_prefix(&format!("<{tag}>"))?.strip_suffix(&format!("</{tag}>")).map(plain);
                if let Some(name) = value("name") {
                    layout.id = name;
                } else if let Some(name) = value("description") {
                    layout.name = name;
                } else if let Some(code) = value("iso639Id").filter(|_| layout.code.is_empty()) {
                    layout.code = code.to_uppercase();
                }
            }
        }
    }
    found
}

fn plain(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_and_their_variants() {
        let text = "<modelList><configItem>\n<name>pc105</name>\n</configItem></modelList>\n<layoutList>\n<layout>\n<configItem>\n\
            <name>tr</name>\n<shortDescription>tr</shortDescription>\n<description>Turkish</description>\n<languageList>\n\
            <iso639Id>tur</iso639Id>\n</languageList>\n</configItem>\n<variantList>\n<variant>\n<configItem>\n<name>f</name>\n\
            <description>Turkish (F &amp; x)</description>\n</configItem>\n</variant>\n</variantList>\n</layout>\n</layoutList>";
        let all = read(text);
        let layout = |id: &str, name: &str| Layout { id: id.into(), name: name.into(), code: "TUR".into() };
        assert_eq!(all, [layout("tr", "Turkish"), layout("tr+f", "Turkish (F & x)")]);
        assert_eq!(find(&all, "xy+z").code, "XY");
    }
}
