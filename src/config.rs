use std::env;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

#[derive(Default)]
pub(crate) struct Appearance {
    pub(crate) font: Option<String>,
    pub(crate) theme: Option<Theme>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ConfigFile {
    theme: String,
    font: String,
    #[serde(flatten)]
    inline_theme: InlineTheme,
}

#[derive(Default, Deserialize)]
struct InlineTheme {
    colors: Option<Colors>,
    panel: Option<PanelStyle>,
}

impl InlineTheme {
    fn into_theme(self) -> Option<Theme> {
        if self.colors.is_none() && self.panel.is_none() {
            return None;
        }
        Some(Theme {
            colors: self.colors.unwrap_or_default(),
            panel: self.panel.unwrap_or_default(),
        })
    }
}

impl Appearance {
    pub(crate) fn load() -> Self {
        let (root, home) = config_root();
        root.map_or_else(Self::default, |root| {
            Self::load_from_root(&root, home.as_deref())
        })
    }

    fn load_from_root(config_root: &Path, home: Option<&Path>) -> Self {
        let config_dir = config_root.join("waynotice");
        match config_dir.join("config.toml").symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Self::load_from(&config_root.join("volt"), home)
            }
            _ => Self::load_from(&config_dir, home),
        }
    }

    fn load_from(config_dir: &Path, home: Option<&Path>) -> Self {
        let config = read_toml::<ConfigFile>(&config_dir.join("config.toml")).unwrap_or_default();
        let theme = resolve_path(&config.theme, config_dir, home)
            .and_then(|path| read_toml(&path))
            .or_else(|| config.inline_theme.into_theme());
        let font = config.font.trim();
        Self {
            font: (!font.is_empty() && !font.contains('\0')).then(|| font.to_owned()),
            theme,
        }
    }
}

fn resolve_path(value: &str, config_dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if value == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(relative) = value.strip_prefix("~/") {
        return home.map(|home| home.join(relative.trim_start_matches('/')));
    }
    Some(config_dir.join(value))
}

fn config_root() -> (Option<PathBuf>, Option<PathBuf>) {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.as_ref().map(|path| path.join(".config")));
    (root, home)
}

pub(crate) fn waynotice_config_dir() -> Option<PathBuf> {
    config_root().0.map(|root| root.join("waynotice"))
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    toml::from_str(&read_config(path).ok()?).ok()
}

pub(crate) fn read_config(path: &Path) -> io::Result<String> {
    // Open in nonblocking mode in case a configuration path points to a FIFO.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "expected a configuration file of at most 64 KiB",
        ));
    }

    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "configuration exceeds 64 KiB",
        ));
    }
    Ok(text)
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Theme {
    pub(crate) colors: Colors,
    pub(crate) panel: PanelStyle,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Colors {
    pub(crate) card: Color,
    pub(crate) border: Color,
    pub(crate) text: Color,
    pub(crate) muted_text: Color,
    pub(crate) accent: Color,
    pub(crate) track: Color,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            card: Color([0x3b, 0x42, 0x52, 255]),
            border: Color([0x4c, 0x56, 0x6a, 255]),
            text: Color([0xec, 0xef, 0xf4, 255]),
            muted_text: Color([0xd8, 0xde, 0xe9, 255]),
            accent: Color([0x88, 0xc0, 0xd0, 255]),
            track: Color([0x2e, 0x34, 0x40, 255]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Color(pub(crate) [u8; 4]);

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let rgb = value
            .strip_prefix('#')
            .filter(|value| value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| serde::de::Error::custom("expected a color in #RRGGBB format"))?;
        let red = u8::from_str_radix(&rgb[0..2], 16).map_err(serde::de::Error::custom)?;
        let green = u8::from_str_radix(&rgb[2..4], 16).map_err(serde::de::Error::custom)?;
        let blue = u8::from_str_radix(&rgb[4..6], 16).map_err(serde::de::Error::custom)?;
        Ok(Self([red, green, blue, 255]))
    }
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct PanelStyle {
    #[serde(deserialize_with = "corner_radius")]
    pub(crate) corner_radius: f32,
}

impl Default for PanelStyle {
    fn default() -> Self {
        Self {
            corner_radius: 10.0,
        }
    }
}

fn corner_radius<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    let radius = f32::deserialize(deserializer)?;
    if (0.0..=42.0).contains(&radius) {
        Ok(radius)
    } else {
        Err(serde::de::Error::custom(
            "expected a panel corner radius from 0 to 42",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn legacy_config_is_used_only_when_waynotice_config_is_absent() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let legacy_dir = root.path().join("volt");
        fs::create_dir(&legacy_dir)?;
        fs::write(
            legacy_dir.join("config.toml"),
            "font = 'Legacy'\ntheme = 'theme.toml'\n",
        )?;
        fs::write(
            legacy_dir.join("theme.toml"),
            "[panel]\ncorner_radius = 7\n",
        )?;
        let appearance = Appearance::load_from_root(root.path(), None);
        assert_eq!(appearance.font.as_deref(), Some("Legacy"));
        assert_eq!(
            appearance.theme.expect("legacy theme").panel.corner_radius,
            7.0
        );

        let config_dir = root.path().join("waynotice");
        fs::create_dir(&config_dir)?;
        let config = config_dir.join("config.toml");
        fs::write(&config, "font = 'Current'\n")?;
        let appearance = Appearance::load_from_root(root.path(), None);
        assert_eq!(appearance.font.as_deref(), Some("Current"));
        assert!(appearance.theme.is_none());

        fs::write(&config, "invalid TOML")?;
        assert!(Appearance::load_from_root(root.path(), None).font.is_none());

        fs::remove_file(&config)?;
        symlink(config_dir.join("missing.toml"), &config)?;
        assert!(Appearance::load_from_root(root.path(), None).font.is_none());
        Ok(())
    }

    #[test]
    fn example_follows_gtk_and_optional_nord_matches_builtin_values() -> anyhow::Result<()> {
        let config: ConfigFile = toml::from_str(include_str!("../config.example.toml"))?;
        let imported: Theme = toml::from_str(include_str!("../themes/nord.toml"))?;
        assert!(config.theme.is_empty() && config.font.is_empty());
        assert!(config.inline_theme.into_theme().is_none());
        assert_eq!(imported, Theme::default());
        Ok(())
    }

    #[test]
    fn relative_theme_import_and_inline_fallback() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("config.toml"),
            "theme = 'custom.toml'\nfont = 'Inter'\n[colors]\naccent = '#123456'\n",
        )?;
        let theme_path = dir.path().join("custom.toml");
        fs::write(
            &theme_path,
            "[colors]\naccent = '#FEDCBA'\n[panel]\ncorner_radius = 6\n",
        )?;
        let appearance = Appearance::load_from(dir.path(), None);
        assert_eq!(appearance.font.as_deref(), Some("Inter"));
        let theme = appearance.theme.expect("imported theme");
        assert_eq!(theme.colors.accent.0, [0xfe, 0xdc, 0xba, 255]);
        assert_eq!(theme.panel.corner_radius, 6.0);

        fs::write(&theme_path, "[colors]\naccent = '#é0123'\n")?;
        let fallback = Appearance::load_from(dir.path(), None);
        let theme = fallback.theme.expect("inline theme");
        assert_eq!(theme.colors.accent.0, [0x12, 0x34, 0x56, 255]);
        assert_eq!(theme.panel.corner_radius, 10.0);

        fs::write(dir.path().join("config.toml"), r#"font = "bad\u0000font""#)?;
        let fallback = Appearance::load_from(dir.path(), None);
        assert!(fallback.font.is_none());
        Ok(())
    }
}
