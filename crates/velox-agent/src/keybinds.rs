//! The user's keybindings: where `keybinds.toml` is, and the keymap it describes.

use std::path::PathBuf;

use velox_engine::GLOBAL_DIR;
use velox_terminal_ui::Keymap;

/// The keymap in effect, and the file it came from.
pub(crate) struct Keybinds {
    pub(crate) keymap: Keymap,
    /// The file the keymap was read from, which `/reload` reads again; `None` with no home
    /// directory to look in.
    pub(crate) path: Option<PathBuf>,
}

impl Keybinds {
    /// Reads the keybinds file `VELOX_KEYBINDS` or the home directory names. A file that is not
    /// there means the defaults; one that is invalid is an error to stop at, with its place.
    pub(crate) fn load() -> Result<Self, String> {
        let path = path(
            std::env::var_os("VELOX_KEYBINDS").map(Into::into),
            std::env::home_dir(),
        );
        let keymap = match &path {
            Some(path) => Keymap::load(path).map_err(|error| error.to_string())?,
            None => Keymap::default(),
        };
        Ok(Self { keymap, path })
    }
}

/// Picks the keybinds file: `VELOX_KEYBINDS`, then `~/.config/velox/keybinds.toml`. Unlike the
/// config, neither `--config` nor `VELOX_CONFIG` moves it: print mode and other Front-ends never
/// read keys.
fn path(env: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    env.or_else(|| home.map(|home| home.join(GLOBAL_DIR).join("keybinds.toml")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_var_beats_the_home_default() {
        let env = Some(PathBuf::from("/dots/keys.toml"));
        let home = Some(PathBuf::from("/home/me"));

        assert_eq!(
            path(env, home.clone()),
            Some(PathBuf::from("/dots/keys.toml"))
        );
        assert_eq!(
            path(None, home),
            Some(PathBuf::from("/home/me/.config/velox/keybinds.toml"))
        );
        assert_eq!(path(None, None), None);
    }
}
