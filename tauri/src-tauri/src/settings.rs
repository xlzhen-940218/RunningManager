use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

/// User settings shared with the original C++ build: plain `KEY=VALUE` lines in
/// `~/.runningmanager/.env`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub sidebar_width: f32,
    pub sort_column: i32,
    pub sort_descending: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "blue".to_string(),
            sidebar_width: 112.0,
            sort_column: 5,
            sort_descending: true,
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home
}

fn settings_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".runningmanager").join(".env"))
}

fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace())
}

pub fn load() -> Settings {
    let mut settings = Settings::default();

    let Some(path) = settings_path() else {
        return settings;
    };
    let Ok(content) = fs::read_to_string(path) else {
        return settings;
    };

    for line in content.lines() {
        let line = trim(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = trim(key);
        let value = trim(value);

        match key {
            "RM_THEME" => {
                if value == "dark" || value == "pink" || value == "blue" {
                    settings.theme = value.to_string();
                }
            }
            "RM_SIDEBAR_WIDTH" => {
                if let Ok(width) = value.parse::<f32>() {
                    if width > 0.0 {
                        settings.sidebar_width = width;
                    }
                }
            }
            "RM_SORT_COLUMN" => {
                if let Ok(column) = value.parse::<i32>() {
                    if (0..7).contains(&column) {
                        settings.sort_column = column;
                    }
                }
            }
            "RM_SORT_DIRECTION" => {
                settings.sort_descending = value == "desc";
            }
            _ => {}
        }
    }

    settings
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let Some(path) = settings_path() else {
        return Err("home directory unavailable".to_string());
    };

    if let Some(parent) = path.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            return Err(format!("cannot create settings directory: {error}"));
        }
    }

    let mut file = fs::File::create(&path).map_err(|error| error.to_string())?;
    write!(
        file,
        "# RunningManager settings (generated automatically)\n\
         RM_THEME={}\n\
         RM_SIDEBAR_WIDTH={:.1}\n\
         RM_SORT_COLUMN={}\n\
         RM_SORT_DIRECTION={}\n",
        settings.theme,
        settings.sidebar_width,
        settings.sort_column,
        if settings.sort_descending { "desc" } else { "asc" }
    )
    .map_err(|error| error.to_string())?;

    Ok(())
}
