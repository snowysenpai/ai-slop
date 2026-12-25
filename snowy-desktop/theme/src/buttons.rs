//! The window buttons of the compositor's title bars (`frame.rs`) for programs that draw their own: four icons
//! for the icon theme, and a GTK 3 theme that is Breeze, or else Adwaita, except for the
//! buttons around them.

use std::fs;
use std::path::Path;

use crate::Failed;

const BREEZE: &str = "/usr/share/themes/Breeze";

/// Only filled areas, as lines are not given the color of the text.
const ICONS: [(&str, &str); 4] = [
    ("close", "M3.35 2.65L8 7.3l4.65-4.65.7.7L8.7 8l4.65 4.65-.7.7L8 8.7l-4.65 4.65-.7-.7L7.3 8 2.65 3.35z"),
    ("maximize", "M3 3v10h10V3zm1 1h8v8H4z"),
    ("restore", "M3 5v8h8V5zm1 1h6v6H4zM5 3h8v8h-1V4H5z"),
    ("minimize", "M3 8h10v1H3z"),
];

/// After the rules of Breeze, which are just as precise, these win. The margin takes back the gap that title bars put
/// between their buttons.
const BUTTONS: &str = r#"
headerbar, .titlebar { padding-top: 0; padding-right: 0; }

BUTTON, BAR.default-decoration button.titlebutton {
  min-width: 46px; min-height: 40px; margin: 0 0 0 -6px; padding: 0; color: @theme_text_color;
  border: none; border-image: none; border-radius: 0; box-shadow: none; text-shadow: none; -gtk-icon-shadow: none;
  background-color: transparent; }
BUTTON, BUTTON:hover, BUTTON:active, BUTTON:backdrop, BUTTON:backdrop:hover, BUTTON:backdrop:active { background-image: none; }
BUTTON image { color: inherit; }
BUTTON:backdrop { color: alpha(@theme_text_color, .56); }
BUTTON:hover, BUTTON:backdrop:hover { color: @theme_text_color; background-color: alpha(@theme_text_color, .1); }
BUTTON:active, BUTTON:backdrop:active { color: @theme_text_color; background-color: alpha(@theme_text_color, .06); }
BUTTON.close:hover, BUTTON.close:backdrop:hover { color: white; background-color: #c42b1c; }
BUTTON.close:active, BUTTON.close:backdrop:active { color: white; background-color: #b2281a; }
"#;

/// Breeze has rules of its own for maximized windows and for Chromium.
const BARS: [&str; 8] = [
    "window headerbar", "window .titlebar", "window.maximized headerbar", "window.maximized .titlebar",
    "window.background.chromium headerbar", "window.background.chromium .titlebar",
    "window.background.chromium.maximized headerbar", "window.background.chromium.maximized .titlebar",
];

/// Breeze names every button and state on its own, and so must whoever wants to change them.
fn buttons() -> String {
    let mut css = String::new();
    for rule in BUTTONS.split_inclusive('}') {
        let Some((names, body)) = rule.split_once('{') else { continue };
        let names = names.trim().split(", ").flat_map(|name| {
            let bars = if name.contains("BAR") || name.contains("BUTTON") { &BARS[..] } else { &[""] };
            let kinds = if name.contains("BUTTON") && !name.contains(".close") { &[".close", ".maximize", ".minimize"][..] } else { &[""] };
            bars.iter().flat_map(move |bar| {
                kinds.iter().map(move |kind| name.replace("BUTTON", &format!("{bar} button.titlebutton{kind}")).replace("BAR", bar))
            })
        });
        css += &format!("{} {{{body}\n", names.collect::<Vec<_>>().join(",\n"));
    }
    // Chrome and Electron only draw the background of a button here, not its icon.
    for (window, kind, icon) in [
        ("", "close", "close"), ("", "minimize", "minimize"), ("", "maximize", "maximize"), (".maximized", "close", "close"),
        (".maximized", "minimize", "minimize"), (".maximized", "maximize", "restore"),
    ] {
        let states = ["", ":hover", ":active", ":backdrop", ":backdrop:hover", ":backdrop:active"];
        let names = states.iter().flat_map(|state| {
            ["headerbar", ".titlebar"].map(|bar| format!("window.background.chromium{window} {bar} button.titlebutton.{kind}{state}"))
        });
        css += &format!(
            "{} {{\n  background-image: -gtk-recolor(url(\"../assets/{icon}-symbolic.svg\")); background-size: 46px 40px;\n  \
             background-position: center; background-repeat: no-repeat; }}\n",
            names.collect::<Vec<_>>().join(",\n"),
        );
    }
    css
}

pub fn write(icons: &Path, theme: &Path) -> Result<(), Failed> {
    let folder = icons.join("symbolic/actions");
    fs::create_dir_all(&folder)?;
    for (name, path) in ICONS {
        let icon = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"><path d=\"{path}\" fill=\"#222\"/></svg>\n");
        fs::write(folder.join(format!("window-{name}-symbolic.svg")), icon)?;
    }
    for version in ["gtk-3.0", "gtk-4.0"] {
        fs::create_dir_all(theme.join(version))?;
        let base = if Path::new(BREEZE).join(version).join("gtk.css").exists() {
            format!("{BREEZE}/{version}/gtk.css")
        } else if version == "gtk-3.0" {
            "resource:///org/gtk/libgtk/theme/Adwaita/gtk-contained-dark.css".into()
        } else {
            "resource:///org/gtk/libgtk/theme/Default/Default-dark.css".into()
        };
        let own = if version == "gtk-3.0" { buttons() } else { String::new() };
        fs::write(theme.join(version).join("gtk.css"), format!("@import url(\"{base}\");\n{own}"))?;
    }
    let assets = theme.join("assets");
    fs::create_dir_all(&assets)?;
    for (name, path) in ICONS {
        // As large as the whole button, with the icon in the middle.
        let icon = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"46\" height=\"40\">\
             <path d=\"{path}\" transform=\"translate(15 12)\" fill=\"#222\"/></svg>\n"
        );
        fs::write(assets.join(format!("{name}-symbolic.svg")), icon)?;
    }
    fs::write(theme.join("index.theme"), "[Desktop Entry]\nType=X-GNOME-Metatheme\nName=Snowy\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_is_named() {
        let css = buttons();
        assert!(!css.contains("BUTTON") && !css.contains("BAR"));
        for kind in ["close", "maximize", "minimize"] {
            assert!(css.contains(&format!("window .titlebar button.titlebutton.{kind}:backdrop:hover")));
            assert!(css.contains(&format!("window headerbar button.titlebutton.{kind} image")));
            assert!(css.contains(&format!("window.maximized .titlebar button.titlebutton.{kind}:backdrop")));
        }
        assert_eq!(css.matches('{').count(), css.matches('}').count());
    }
}
