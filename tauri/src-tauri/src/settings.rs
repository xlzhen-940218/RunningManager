use serde::{Deserialize, Serialize};
use std::fs;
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
            // New column layout: 6 = CPU (the default descending sort).
            sort_column: 6,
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
    let Some(path) = settings_path() else {
        return Settings::default();
    };
    match fs::read_to_string(path) {
        Ok(content) => parse_settings(&content),
        Err(_) => Settings::default(),
    }
}

/// Maps the legacy 7-column index (`NAME..MEMORY`) to the current 8-column
/// layout (`NAME, EXECUTE, PID, STATUS, USER, ADMIN, CPU, MEMORY`).
fn legacy_column_to_current(column: i32) -> i32 {
    match column {
        0 => 0, // NAME
        1 => 2, // PID
        2 => 3, // STATUS
        3 => 4, // USER
        4 => 5, // ADMIN
        5 => 6, // CPU
        6 => 7, // MEMORY
        _ => 6,
    }
}

fn parse_settings(content: &str) -> Settings {
    let mut settings = Settings::default();
    let mut raw_sort_column: Option<i32> = None;
    let mut sort_format = 1;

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
                if matches!(value, "blue" | "pink" | "dark") {
                    settings.theme = value.to_string();
                }
            }
            "RM_SIDEBAR_WIDTH" => {
                if let Ok(width) = value.parse::<f32>() {
                    if width.is_finite() && width > 0.0 {
                        settings.sidebar_width = width;
                    }
                }
            }
            "RM_SORT_COLUMN" => {
                if let Ok(column) = value.parse::<i32>() {
                    if (0..8).contains(&column) {
                        raw_sort_column = Some(column);
                    }
                }
            }
            "RM_SORT_FORMAT" => {
                if let Ok(format) = value.parse::<i32>() {
                    if format >= 1 {
                        sort_format = format;
                    }
                }
            }
            "RM_SORT_DIRECTION" => {
                settings.sort_descending = value == "desc";
            }
            _ => {}
        }
    }

    if let Some(column) = raw_sort_column {
        settings.sort_column = if sort_format >= 2 {
            column
        } else {
            legacy_column_to_current(column)
        };
    }

    settings
}

fn serialize_settings(settings: &Settings) -> String {
    format!(
        "# RunningManager settings (generated automatically)\n\
         RM_THEME={}\n\
         RM_SIDEBAR_WIDTH={:.1}\n\
         RM_SORT_FORMAT=2\n\
         RM_SORT_COLUMN={}\n\
         RM_SORT_DIRECTION={}\n",
        settings.theme,
        settings.sidebar_width,
        settings.sort_column,
        if settings.sort_descending { "desc" } else { "asc" }
    )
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

    fs::write(&path, serialize_settings(settings)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_legacy_format() {
        let settings = Settings::default();
        assert_eq!(settings.theme, "blue");
        assert_eq!(settings.sidebar_width, 112.0);
        assert_eq!(settings.sort_column, 6);
        assert!(settings.sort_descending);
    }

    #[test]
    fn parses_the_file_written_by_the_cpp_build() {
        let settings = parse_settings(
            "# RunningManager settings (generated automatically)\n\
             RM_THEME=dark\n\
             RM_SIDEBAR_WIDTH=250.0\n\
             RM_SORT_COLUMN=6\n\
             RM_SORT_DIRECTION=asc\n",
        );
        assert_eq!(settings.theme, "dark");
        assert_eq!(settings.sidebar_width, 250.0);
        // Legacy column 6 (MEMORY) becomes column 7 in the new layout.
        assert_eq!(settings.sort_column, 7);
        assert!(!settings.sort_descending);
    }

    #[test]
    fn ignores_invalid_and_out_of_range_values() {
        let settings = parse_settings(
            "RM_THEME=neon\n\
             RM_SIDEBAR_WIDTH=-4\n\
             RM_SORT_COLUMN=7\n\
             RM_SORT_DIRECTION=sideways\n\
             this line has no equals sign\n",
        );
        assert_eq!(settings.theme, "blue");
        assert_eq!(settings.sidebar_width, 112.0);
        assert_eq!(settings.sort_column, 6);
        assert!(!settings.sort_descending);
    }

    #[test]
    fn reads_current_sort_format_without_remapping() {
        let settings = parse_settings(
            "RM_SORT_FORMAT=2\nRM_SORT_COLUMN=1\nRM_SORT_DIRECTION=asc\n",
        );
        assert_eq!(settings.sort_column, 1);
        assert!(!settings.sort_descending);
    }

    #[test]
    fn serializes_then_parses_back() {
        let original = Settings {
            theme: "pink".to_string(),
            sidebar_width: 250.0,
            sort_column: 0,
            sort_descending: false,
        };
        let text = serialize_settings(&original);
        assert!(text.starts_with("# RunningManager settings (generated automatically)\nRM_THEME=pink\n"));
        assert!(text.contains("\nRM_SIDEBAR_WIDTH=250.0\n"));
        assert!(text.contains("\nRM_SORT_COLUMN=0\n"));
        assert!(text.contains("\nRM_SORT_DIRECTION=asc\n"));

        let parsed = parse_settings(&text);
        assert_eq!(parsed.theme, original.theme);
        assert_eq!(parsed.sidebar_width, original.sidebar_width);
        assert_eq!(parsed.sort_column, original.sort_column);
        assert_eq!(parsed.sort_descending, original.sort_descending);
    }
}
