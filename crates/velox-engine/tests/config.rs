//! Config loading: strict keys, file and line in errors, path precedence.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use velox_engine::{Config, ConfigError, HostDirs, PluginSource, resolve_config_path};
use velox_protocol::ThinkingLevel;

fn load(source: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path)
}

/// The error message with the tempdir prefix stripped, so it can be asserted on.
fn message(error: &ConfigError) -> String {
    let text = error.to_string();
    text.rsplit_once("config.toml")
        .map_or(text.clone(), |(_, rest)| format!("config.toml{rest}"))
}

#[test]
fn a_full_config_parses_in_file_order() {
    let config = load(
        r#"
model = "ollama/llama3.2"

[[plugin]]
id = "first"

[[plugin]]
id = "second"
enabled = false
[plugin.config]
answer = 42
nested = { ok = true }
"#,
    )
    .unwrap();

    assert_eq!(config.model.unwrap().to_string(), "ollama/llama3.2");
    let ids: Vec<_> = config
        .plugins
        .iter()
        .map(|p| (p.id.as_str(), p.enabled))
        .collect();
    assert_eq!(ids, [("first", true), ("second", false)]);
    assert_eq!(config.plugins[0].config, serde_json::json!({}));
    assert_eq!(
        config.plugins[1].config,
        serde_json::json!({"answer": 42, "nested": {"ok": true}})
    );
}

#[test]
fn the_default_thinking_level_is_read_and_must_be_a_level() {
    assert_eq!(
        load("thinking = \"high\"").unwrap().thinking,
        Some(velox_protocol::ThinkingLevel::High)
    );
    assert_eq!(load("").unwrap().thinking, None);
    assert!(matches!(
        load("thinking = \"loud\""),
        Err(ConfigError::Parse { .. })
    ));
}

#[test]
fn a_model_id_may_contain_slashes() {
    let config = load("model = \"openrouter/anthropic/claude\"").unwrap();
    let model = config.model.unwrap();
    assert_eq!(model.provider, "openrouter");
    assert_eq!(model.model, "anthropic/claude");
}

#[test]
fn unknown_top_level_keys_are_errors_with_file_and_line() {
    let error = load("model = \"a/b\"\n\nbogus = 1\n").unwrap_err();
    assert_eq!(
        message(&error),
        "config.toml:3:1: unknown field `bogus`, expected one of `model`, `thinking`, `data_dir`, `sessions_dir`, `retry`, `hooks`, `favourite`, `plugin`"
    );
}

#[test]
fn hooks_get_ten_seconds_unless_the_config_says_otherwise() {
    let config = load("[[plugin]]\nid = \"x\"\n").unwrap();
    assert_eq!(config.hook_timeout, Duration::from_secs(10));
    assert_eq!(config.plugins[0].hook_timeout, None);
}

#[test]
fn a_plugin_can_override_the_hook_timeout() {
    let config = load(
        "[hooks]\ntimeout = \"3s\"\n\n[[plugin]]\nid = \"x\"\nhook_timeout = \"500ms\"\n\n[[plugin]]\nid = \"y\"\n",
    )
    .unwrap();
    assert_eq!(config.hook_timeout, Duration::from_secs(3));
    assert_eq!(
        config.plugins[0].hook_timeout,
        Some(Duration::from_millis(500))
    );
    assert_eq!(config.plugins[1].hook_timeout, None);
}

#[test]
fn unknown_hooks_keys_are_errors_with_file_and_line() {
    let error = load("[hooks]\ntimeuot = \"1s\"\n").unwrap_err();
    assert!(
        message(&error).starts_with("config.toml:2:1: unknown field `timeuot`"),
        "{error}"
    );
}

#[test]
fn unknown_plugin_keys_are_errors_with_file_and_line() {
    let error = load("[[plugin]]\nid = \"x\"\nsurce = \"y\"\n").unwrap_err();
    assert!(
        message(&error).starts_with("config.toml:3:1: unknown field `surce`"),
        "{error}"
    );
}

#[test]
fn a_malformed_model_points_at_its_value() {
    let error = load("model = \"no-slash\"\n").unwrap_err();
    assert!(
        message(&error).starts_with("config.toml:1:9: invalid model `no-slash`"),
        "{error}"
    );
}

#[test]
fn broken_toml_reports_its_position() {
    let error = load("model = \n").unwrap_err();
    assert!(message(&error).starts_with("config.toml:1:"), "{error}");
}

#[test]
fn a_missing_file_is_not_found() {
    let error = Config::load(Path::new("/nonexistent/velox/config.toml")).unwrap_err();
    assert!(matches!(error, ConfigError::NotFound { .. }));
}

#[test]
fn the_flag_beats_the_env_var_beats_the_home_default() {
    let path = |value: &str| Some(PathBuf::from(value));
    assert_eq!(
        resolve_config_path(path("flag"), path("env"), path("/home/u")),
        path("flag")
    );
    assert_eq!(
        resolve_config_path(None, path("env"), path("/home/u")),
        path("env")
    );
    assert_eq!(
        resolve_config_path(None, None, path("/home/u")),
        path("/home/u/.config/velox/config.toml")
    );
    assert_eq!(resolve_config_path(None, None, None), None);
}

fn host(env: Option<&str>, xdg: Option<&str>, home: Option<&str>) -> HostDirs {
    HostDirs {
        velox_data_dir: env.map(PathBuf::from),
        xdg_data_home: xdg.map(PathBuf::from),
        home: home.map(PathBuf::from),
        ..HostDirs::default()
    }
}

#[test]
fn sessions_live_under_the_data_dir_which_the_env_var_beats_the_config_beats_the_default() {
    let configured = load("data_dir = \"/configured\"").unwrap();
    let bare = load("").unwrap();

    let sessions = |config: &Config, host| config.sessions_dir(&host);
    assert_eq!(
        sessions(&configured, host(Some("/env"), None, Some("/home/u"))),
        Some(PathBuf::from("/env/sessions"))
    );
    assert_eq!(
        sessions(&configured, host(None, None, Some("/home/u"))),
        Some(PathBuf::from("/configured/sessions"))
    );
    let (xdg, relative_xdg) = if cfg!(target_os = "macos") {
        // macOS ignores XDG_DATA_HOME.
        let default = "/home/u/Library/Application Support/velox/sessions";
        (default, default)
    } else {
        ("/xdg/velox/sessions", "/home/u/.local/share/velox/sessions")
    };
    assert_eq!(
        sessions(&bare, host(None, Some("/xdg"), Some("/home/u"))),
        Some(PathBuf::from(xdg))
    );
    assert_eq!(
        sessions(&bare, host(None, Some("relative"), Some("/home/u"))),
        Some(PathBuf::from(relative_xdg))
    );
    assert_eq!(sessions(&bare, host(None, None, None)), None);
}

#[test]
fn a_configured_sessions_dir_beats_every_data_dir() {
    let config = load("data_dir = \"/configured\"\nsessions_dir = \"/elsewhere\"").unwrap();
    assert_eq!(
        config.sessions_dir(&host(Some("/env"), None, None)),
        Some(PathBuf::from("/elsewhere"))
    );
}

fn source_of(entry_source: &str) -> Result<PluginSource, ConfigError> {
    let config = load(&format!(
        "[[plugin]]\nid = \"p\"\nsource = {entry_source}\n"
    ))?;
    Ok(config.plugins[0].source.clone().unwrap())
}

#[test]
fn a_source_is_a_crate_a_directory_or_a_command() {
    let path = source_of(r#"{ path = "/home/me/lint", bin = "lint-plugin" }"#).unwrap();
    let command = source_of(r#"{ command = ["python3", "/home/me/lint.py", "--fast"] }"#).unwrap();

    assert_eq!(
        path,
        PluginSource::Path {
            path: "/home/me/lint".into(),
            bin: Some("lint-plugin".to_owned()),
        }
    );
    assert_eq!(
        command,
        PluginSource::Command {
            program: "python3".to_owned(),
            args: vec!["/home/me/lint.py".to_owned(), "--fast".to_owned()],
        }
    );
    assert!(path.is_linked() && command.is_linked());
    assert!(
        !source_of(r#"{ crate = "velox-lint" }"#)
            .unwrap()
            .is_linked()
    );
}

#[test]
fn a_source_that_mixes_where_a_plugin_comes_from_is_refused() {
    let cases = [
        (r#"{ path = "/a", command = ["x"] }"#, "not both"),
        (r#"{ path = "/a", crate = "x" }"#, "cannot have `crate`"),
        (r#"{ command = ["x"], git = "u" }"#, "cannot have `git`"),
        (r#"{ command = ["x"], bin = "y" }"#, "cannot have `bin`"),
        (r"{ command = [] }", "name the program"),
        (r#"{ path = "lint" }"#, "absolute"),
    ];
    for (source, wanted) in cases {
        let error = source_of(source).unwrap_err();
        assert!(message(&error).contains(wanted), "{source}: {error}");
    }
}

#[test]
fn the_cache_dir_is_the_env_var_then_xdg_cache_home_then_the_home_cache() {
    let cache = |env: Option<&str>, xdg: Option<&str>, home: Option<&str>| {
        HostDirs {
            velox_cache_dir: env.map(PathBuf::from),
            xdg_cache_home: xdg.map(PathBuf::from),
            home: home.map(PathBuf::from),
            ..HostDirs::default()
        }
        .cache_dir()
    };

    assert_eq!(
        cache(Some("/env"), Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/env"))
    );
    assert_eq!(
        cache(None, Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/xdg/velox"))
    );
    assert_eq!(
        cache(None, Some("relative"), Some("/home/u")),
        Some(PathBuf::from("/home/u/.cache/velox"))
    );
    assert_eq!(cache(None, None, None), None);
}

#[test]
fn favourites_are_read_in_file_order_with_the_level_each_was_asked_for() {
    let config = load(
        r#"
[[favourite]]
model = "anthropic/claude-sonnet-4"
thinking = "high"

[[favourite]]
model = "openrouter/anthropic/claude"
"#,
    )
    .unwrap();

    let favourites: Vec<_> = config
        .favourites
        .iter()
        .map(|favourite| (favourite.model.to_string(), favourite.thinking))
        .collect();
    assert_eq!(
        favourites,
        [
            (
                "anthropic/claude-sonnet-4".to_owned(),
                Some(velox_protocol::ThinkingLevel::High)
            ),
            ("openrouter/anthropic/claude".to_owned(), None),
        ]
    );
    assert_eq!(load("").unwrap().favourites, []);
}

#[test]
fn a_favourite_model_that_no_provider_offers_is_still_config() {
    assert!(load("[[favourite]]\nmodel = \"gone/for-now\"\n").is_ok());
}

#[test]
fn a_favourite_is_strict_about_its_model_level_and_keys() {
    for (source, expected) in [
        (
            "[[favourite]]\nmodel = \"no-slash\"\n",
            "config.toml:2:9: invalid model `no-slash`",
        ),
        (
            "[[favourite]]\nmodel = \"a/b\"\nthinking = \"loud\"\n",
            "config.toml:3:12:",
        ),
        (
            "[[favourite]]\nmodel = \"a/b\"\nlevel = \"low\"\n",
            "config.toml:3:1: unknown field `level`",
        ),
        ("[[favourite]]\nthinking = \"low\"\n", "config.toml:1:1:"),
    ] {
        let error = load(source).unwrap_err();
        assert!(message(&error).starts_with(expected), "{error}");
    }
}

#[test]
fn a_model_listed_twice_is_a_favourite_once_and_warned_about() {
    let config = load(
        "[[favourite]]\nmodel = \"a/b\"\nthinking = \"low\"\n\n[[favourite]]\nmodel = \"a/b\"\n",
    )
    .unwrap();

    assert_eq!(config.favourites.len(), 1);
    assert_eq!(config.favourites[0].thinking, Some(ThinkingLevel::Low));
    let [warning] = config.warnings.as_slice() else {
        panic!("one warning, not {:?}", config.warnings);
    };
    assert!(
        warning.ends_with("config.toml: favourite `a/b` is listed twice; the first entry counts"),
        "{warning}"
    );
}
