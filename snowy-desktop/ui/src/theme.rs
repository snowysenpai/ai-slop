//! Desktop backgrounds that need no file. All of them are drawn by the style sheet.

pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub accent: &'static str,
    background: &'static str,
}

/// The first is the desktop without a choice.
pub const THEMES: [Theme; 6] = [
    Theme {
        id: "night",
        name: "Snowy night",
        accent: super::ACCENT,
        background: "radial-gradient(circle at 70% 120%, #2f7fc0 0%, #14426e 35%, #0b1f36 70%, #070f1b 100%)",
    },
    Theme {
        id: "dawn",
        name: "Dawn",
        accent: "#ff8c69",
        background: "radial-gradient(ellipse at 50% 125%, #ffc08a 0%, #ee7f6a 28%, #8a4a78 55%, rgba(46, 42, 82, 0) 82%), \
            linear-gradient(180deg, #171a33 0%, #2e2a52 100%)",
    },
    Theme {
        id: "aurora",
        name: "Aurora",
        accent: "#3ddc97",
        background: "radial-gradient(ellipse at 25% 15%, rgba(61, 220, 151, .75) 0%, rgba(61, 220, 151, 0) 45%), \
            radial-gradient(ellipse at 75% 30%, rgba(64, 130, 220, .7) 0%, rgba(64, 130, 220, 0) 50%), \
            linear-gradient(180deg, #071821 0%, #0c2a34 70%, #0a1a22 100%)",
    },
    Theme {
        id: "glow",
        name: "Glow",
        accent: "#c86bff",
        background: "radial-gradient(circle at 80% 85%, #ff7ad0 0%, #9b2fae 22%, #46157a 48%, rgba(20, 8, 40, 0) 78%), \
            linear-gradient(180deg, #0c0618 0%, #170a30 100%)",
    },
    Theme {
        id: "ember",
        name: "Ember",
        accent: "#ff5f57",
        background: "radial-gradient(ellipse at 15% 110%, #ffb347 0%, #e0453a 28%, #6d1530 58%, rgba(20, 9, 14, 0) 85%), \
            linear-gradient(180deg, #14090e 0%, #1d0b12 100%)",
    },
    Theme {
        id: "ice",
        name: "Ice",
        accent: "#6fd3e8",
        background: "radial-gradient(ellipse at 60% 110%, #f2fbff 0%, #a9d8e6 30%, #4f8fa8 62%, rgba(36, 74, 94, 0) 92%), \
            linear-gradient(180deg, #1d3d50 0%, #2b5a70 100%)",
    },
];

/// The style class that paints a theme; an unknown one gives the usual background.
pub fn class(id: Option<&str>) -> String {
    let theme = THEMES.iter().find(|theme| Some(theme.id) == id).unwrap_or(&THEMES[0]);
    format!("theme-{}", theme.id)
}

pub(crate) fn css() -> String {
    THEMES.iter().map(|theme| format!(".theme-{} {{ background: {}; }}\n", theme.id, theme.background)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_has_a_rule() {
        for theme in &THEMES {
            assert!(css().contains(&format!(".{} {{", class(Some(theme.id)))));
        }
        assert_eq!(class(Some("gone")), class(None));
    }
}
