//! How see-through the taskbar is, as shell.json keeps it.

use serde_json::{json, Value};

use crate::{is_color, setting};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Material {
    /// The look of Windows 11, which leaves nothing to choose.
    Normal,
    Opaque,
    /// What is behind shows sharply.
    Clear,
    Blur,
    /// Blurred further, with stronger colours and a fine grain.
    Acrylic,
}

pub const MATERIALS: [(Material, &str); 5] = [
    (Material::Normal, "Normal"),
    (Material::Opaque, "Opaque"),
    (Material::Clear, "Clear"),
    (Material::Blur, "Blur"),
    (Material::Acrylic, "Acrylic"),
];

/// When a taskbar looks different, and the key that says how. The first one is always there.
pub const TASKBAR: &str = "taskbar_look";
pub const TASKBAR_MAXIMIZED: &str = "taskbar_look_maximized";
pub const TASKBAR_START: &str = "taskbar_look_start";

/// The key for see-through panels in general, on unless it says otherwise.
pub const TRANSPARENCY: &str = "transparency";

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub material: Material,
    /// "#rrggbb"
    pub color: String,
    /// 0 to 100: how much the colour covers.
    pub opacity: u8,
}

impl Look {
    /// What a material looks like until the user changes it.
    pub fn new(material: Material) -> Self {
        let opacity = match material {
            Material::Normal => 72,
            Material::Opaque => 100,
            Material::Clear => 0,
            Material::Blur => 30,
            Material::Acrylic => 50,
        };
        Self { material, color: "#202020".into(), opacity }
    }

    /// Anything missing or odd is as it would be without a choice.
    pub fn read(value: &Value) -> Option<Self> {
        let name = value.get("material")?.as_str()?;
        let (material, _) = MATERIALS.into_iter().find(|(_, title)| title.eq_ignore_ascii_case(name))?;
        let mut look = Self::new(material);
        if material != Material::Normal {
            if let Some(color) = value.get("color").and_then(Value::as_str).filter(|c| is_color(c)) {
                look.color = color.to_owned();
            }
            if let Some(opacity) = value.get("opacity").and_then(Value::as_u64).filter(|_| material != Material::Opaque) {
                look.opacity = opacity.min(100) as u8;
            }
        }
        Some(look)
    }

    pub fn write(&self) -> Value {
        let name = MATERIALS.iter().find(|(m, _)| *m == self.material).map_or("Normal", |(_, name)| name);
        json!({ "material": name.to_lowercase(), "color": self.color, "opacity": self.opacity })
    }

    pub fn saved(key: &str) -> Option<Self> {
        Self::read(&setting(key)?)
    }

    /// The colour as style sheets write it.
    pub fn css(&self) -> String {
        format!("alpha({}, {:.2})", self.color, f64::from(self.opacity) / 100.0)
    }

    pub fn is_blurred(&self) -> bool {
        self.opacity < 100 && matches!(self.material, Material::Normal | Material::Blur | Material::Acrylic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_survive_the_file() {
        let look = Look { material: Material::Blur, color: "#ff0080".into(), opacity: 45 };
        assert_eq!(Look::read(&look.write()), Some(look.clone()));
        assert_eq!(look.css(), "alpha(#ff0080, 0.45)");
        for (material, _) in MATERIALS {
            assert_eq!(Look::read(&Look::new(material).write()), Some(Look::new(material)));
        }
    }

    #[test]
    fn odd_values_do_no_harm() {
        let odd = json!({ "material": "clear", "color": "red; } * {", "opacity": 900 });
        assert_eq!(Look::read(&odd), Some(Look { opacity: 100, ..Look::new(Material::Clear) }));
        assert_eq!(Look::read(&json!({ "material": "wood" })), None);
        assert_eq!(Look::read(&json!(3)), None);
    }
}
