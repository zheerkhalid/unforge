//! User settings, stored as JSON in `%LOCALAPPDATA%\UnForge\settings.json`.

use crate::env::{guard_write, Env};
use crate::matcher::Depth;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// Default depth of the leftover scan.
    pub depth: Depth,
    /// Create a System Restore point before uninstalling (needs administrator rights).
    pub restore_point: bool,
    /// Send leftover files to the Recycle Bin instead of deleting them for good.
    pub recycle: bool,
    /// Show system components and updates in the program list.
    pub show_system: bool,
    /// Prefer silent uninstalls when the program supports them.
    pub prefer_quiet: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::Dark,
            depth: Depth::Moderate,
            restore_point: true,
            recycle: true,
            show_system: false,
            prefer_quiet: false,
        }
    }
}

impl Settings {
    pub fn load(env: &Env) -> Settings {
        std::fs::read_to_string(env.app_dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, env: &Env) -> Result<(), String> {
        guard_write()?;
        std::fs::create_dir_all(&env.app_dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::util::write_atomic(&env.app_dir.join("settings.json"), &json)
            .map_err(|e| format!("Could not save settings: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tolerant_loading() {
        let base =
            std::env::temp_dir().join(format!("unforge-settings-test-{}", std::process::id()));
        let env = Env::sandbox(&base, "Software\\UnForgeTest\\SettingsTest");
        assert_eq!(Settings::load(&env), Settings::default());
        let s = Settings {
            theme: ThemeChoice::Light,
            depth: Depth::Deep,
            recycle: false,
            ..Default::default()
        };
        s.save(&env).unwrap();
        assert_eq!(Settings::load(&env), s);
        // Partial files keep defaults for the rest; broken files fall back entirely.
        std::fs::write(
            env.app_dir.join("settings.json"),
            r#"{"theme":"System","future_option":true}"#,
        )
        .unwrap();
        let loaded = Settings::load(&env);
        assert_eq!(loaded.theme, ThemeChoice::System);
        assert_eq!(loaded.depth, Depth::Moderate);
        std::fs::write(env.app_dir.join("settings.json"), "{{{").unwrap();
        assert_eq!(Settings::load(&env), Settings::default());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
