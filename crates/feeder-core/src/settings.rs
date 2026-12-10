use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "System",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        }
    }

    pub fn from_index(index: usize) -> Option<Theme> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OrbSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl OrbSize {
    pub const ALL: [OrbSize; 3] = [OrbSize::Small, OrbSize::Medium, OrbSize::Large];

    pub fn label(self) -> &'static str {
        match self {
            OrbSize::Small => "Small",
            OrbSize::Medium => "Medium",
            OrbSize::Large => "Large",
        }
    }

    pub fn index(self) -> usize {
        match self {
            OrbSize::Small => 0,
            OrbSize::Medium => 1,
            OrbSize::Large => 2,
        }
    }

    pub fn from_index(index: usize) -> Option<OrbSize> {
        Self::ALL.get(index).copied()
    }
}

impl OrbSize {
    pub fn points(self) -> f32 {
        match self {
            OrbSize::Small => 80.0,
            OrbSize::Medium => 112.0,
            OrbSize::Large => 152.0,
        }
    }

    pub fn columns(self) -> usize {
        match self {
            OrbSize::Small => 8,
            OrbSize::Medium => 6,
            OrbSize::Large => 4,
        }
    }

    pub fn column(self) -> (f32, f32) {
        match self {
            OrbSize::Small => (108.0, 18.0),
            OrbSize::Medium => (148.0, 28.0),
            OrbSize::Large => (196.0, 44.0),
        }
    }

    #[cfg(test)]
    pub(crate) fn row_width(self) -> f32 {
        let (w, gap) = self.column();
        let n = self.columns() as f32;
        n * w + (n - 1.0) * gap
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    #[default]
    Recent,
    Name,
}

impl Order {
    pub const ALL: [Order; 2] = [Order::Recent, Order::Name];

    pub fn label(self) -> &'static str {
        match self {
            Order::Recent => "Recent",
            Order::Name => "Name",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Order::Recent => 0,
            Order::Name => 1,
        }
    }

    pub fn from_index(index: usize) -> Option<Order> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub orb_size: OrbSize,
    pub order: Order,
    pub show_folders: bool,
    pub notify_updates: bool,
    pub onboarding_skipped: bool,
    pub show_weekends: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: Theme::System,
            orb_size: OrbSize::Medium,
            order: Order::Recent,
            show_folders: true,
            notify_updates: false,
            onboarding_skipped: false,
            show_weekends: true,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let path = dir.join("settings.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return Settings::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = std::fs::rename(&path, dir.join("settings.json.bad"));
            Settings::default()
        })
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let data = serde_json::to_string_pretty(self).expect("settings serialize");
        crate::atomic::replace_private(&dir.join("settings.json"), data.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_fits_its_row_in_the_default_window() {
        for size in [OrbSize::Small, OrbSize::Medium, OrbSize::Large] {
            assert!(size.row_width() <= 1180.0 - 64.0, "{size:?}: {}", size.row_width());
            assert!(size.column().0 >= size.points(), "{size:?}");
        }
    }

    #[test]
    fn settings_round_trip_and_missing_fields_take_defaults() {
        let dir = std::env::temp_dir().join(format!("feeder-settings-{}", std::process::id()));
        assert_eq!(Settings::load(&dir), Settings::default());
        let s = Settings {
            theme: Theme::Light,
            orb_size: OrbSize::Large,
            order: Order::Name,
            show_folders: false,
            notify_updates: true,
            onboarding_skipped: true,
            show_weekends: false,
        };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        std::fs::write(dir.join("settings.json"), r#"{"theme":"dark","menubar":true}"#).unwrap();
        assert_eq!(Settings::load(&dir), Settings { theme: Theme::Dark, ..Settings::default() });
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn choice_enums_round_trip_through_their_indexes() {
        for theme in Theme::ALL {
            assert_eq!(Theme::from_index(theme.index()), Some(theme));
        }
        for size in OrbSize::ALL {
            assert_eq!(OrbSize::from_index(size.index()), Some(size));
        }
        for order in Order::ALL {
            assert_eq!(Order::from_index(order.index()), Some(order));
        }
        assert_eq!(Theme::from_index(Theme::ALL.len()), None);
        assert_eq!(OrbSize::from_index(OrbSize::ALL.len()), None);
        assert_eq!(Order::from_index(Order::ALL.len()), None);
    }

    #[test]
    fn a_corrupt_settings_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("feeder-settings-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), "{not json");
        std::fs::remove_dir_all(dir).ok();
    }
}
