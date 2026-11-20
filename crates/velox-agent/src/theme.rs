//! The user's theme: where `theme.toml` is, and the colours it describes.

use std::path::PathBuf;

use velox_engine::GLOBAL_DIR;
use velox_terminal_ui::Theme;

/// The theme in effect, and the file it came from.
pub(crate) struct UserTheme {
    pub(crate) theme: Theme,
    /// The file the theme was read from, which `/reload` reads again; `None` with no home
    /// directory to look in.
    pub(crate) path: Option<PathBuf>,
}

impl UserTheme {
    /// Reads the theme file `VELOX_THEME` or the home directory names. A file that is not there
    /// means the default theme; one that is invalid is an error to stop at, with its place.
    pub(crate) fn load() -> Result<Self, String> {
        let path = file();
        let theme = match &path {
            Some(path) => Theme::load(path).map_err(|error| error.to_string())?,
            None => Theme::default(),
        };
        Ok(Self { theme, path })
    }
}

/// Where the user's theme file is: what `VELOX_THEME` and the home directory say.
pub(crate) fn file() -> Option<PathBuf> {
    path(
        std::env::var_os("VELOX_THEME").map(Into::into),
        std::env::home_dir(),
    )
}

/// Picks the theme file: `VELOX_THEME`, then `~/.config/velox/theme.toml`. Like the keybinds
/// file, neither `--config` nor `VELOX_CONFIG` moves it: print mode never draws.
fn path(env: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    env.or_else(|| home.map(|home| home.join(GLOBAL_DIR).join("theme.toml")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_var_beats_the_home_default() {
        let env = Some(PathBuf::from("/dots/colours.toml"));
        let home = Some(PathBuf::from("/home/me"));

        assert_eq!(
            path(env, home.clone()),
            Some(PathBuf::from("/dots/colours.toml"))
        );
        assert_eq!(
            path(None, home),
            Some(PathBuf::from("/home/me/.config/velox/theme.toml"))
        );
        assert_eq!(path(None, None), None);
    }
}
