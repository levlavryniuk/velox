//! Writing the config file without disturbing what the user wrote in it.
//!
//! The setup wizard and `vx plugin` own a few entries of the file; everything else (comments,
//! formatting, third-party plugins, the order of the entries) stays as it is, which is why the
//! file is edited as a document instead of being serialized again from a [`Config`].
//!
//! While velox runs, the Core is the only writer, for the favourites and for plugins that save
//! their own config. Each change is made to the file as it is when the change is made and not to
//! a copy read earlier, so what another session or the user's editor changed in the meantime
//! stays; the file is locked while that happens, which orders the changes of sessions that run
//! at once; and a file that does not load is never written over.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde_json::Value;
use toml_edit::{
    Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value as TomlValue, value,
};
use velox_protocol::ThinkingLevel;

use crate::config::{CargoSource, Config, ConfigError, ModelRef, PluginSource, line_and_column};
use crate::replace::{FileMode, replace_file};

/// What a new config file is created with: the usual mode of a config file.
const NEW_FILE_MODE: u32 = 0o644;

/// The keys of the lists of tables that are kept apart from the document.
const PLUGIN: &str = "plugin";
const FAVOURITE: &str = "favourite";

/// A config file open for editing.
#[derive(Debug)]
pub struct ConfigFile {
    path: PathBuf,
    document: DocumentMut,
    /// The `[[plugin]]` entries, taken out of the document so that they can be looked up by id.
    /// Each table remembers where in the file it was, so putting them back does not move them.
    plugins: ArrayOfTables,
    /// The `[[favourite]]` entries, kept apart the same way, in the order they were marked.
    favourites: ArrayOfTables,
}

impl ConfigFile {
    /// Opens the file at `path`; one that does not exist yet is an empty file, which
    /// [`save`](Self::save) creates.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the file cannot be read, is not TOML, or has a `plugin` or
    /// `favourite` that is not a list of tables.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        let mut document: DocumentMut = source.parse().map_err(|error: toml_edit::TomlError| {
            let offset = error.span().map_or(0, |span| span.start);
            let (line, column) = line_and_column(&source, offset);
            ConfigError::Parse {
                path: path.to_owned(),
                line,
                column,
                message: error.message().to_owned(),
            }
        })?;
        let plugins = take_tables(&mut document, PLUGIN, path)?;
        let favourites = take_tables(&mut document, FAVOURITE, path)?;
        Ok(Self {
            path: path.to_owned(),
            document,
            plugins,
            favourites,
        })
    }

    /// Makes sure the plugin `id` has an entry, and leaves it as it is when it does: a plugin the
    /// user turned off stays off. A new entry goes last.
    pub fn ensure_plugin(&mut self, id: &str) {
        self.edit_entry(id, |_| {});
    }

    /// Makes sure the plugin `id` has an entry and that it is enabled. An entry that exists keeps
    /// its place, its config and everything else the user wrote in it.
    pub fn enable_plugin(&mut self, id: &str) {
        self.edit_entry(id, |entry| {
            if entry.contains_key("enabled") {
                set(entry, "enabled", true);
            }
        });
    }

    /// Makes the `[plugin.config]` section of the plugin `id` say `config`, adding the entry if
    /// it has none. `config` is a JSON object, as plugins take it; anything else is ignored.
    ///
    /// A section that exists is edited where it stands: what already says the same keeps its
    /// comments and formatting, so adding a provider to a hand-written section leaves the rest
    /// of it as it was.
    pub fn set_plugin_config(&mut self, id: &str, config: &Value) {
        let Value::Object(fields) = config else {
            return;
        };
        self.edit_entry(id, |entry| {
            if let Some(existing) = entry.get_mut("config").and_then(Item::as_table_mut) {
                merge_table(existing, fields);
                return;
            }
            let mut section = table_from(fields);
            // Without values of its own, the section is only its sub-tables: no empty header.
            section.set_implicit(true);
            entry.insert("config", Item::Table(section));
        });
    }

    /// Sets where the third-party plugin `id` comes from, adding the entry at the end when the
    /// file has none.
    pub fn set_plugin_source(&mut self, id: &str, source: &PluginSource) {
        let written = source_table(source);
        self.edit_entry(id, |entry| {
            entry.insert("source", value(written));
        });
    }

    /// Turns the plugin `id` off. The entry keeps its place and its config. Returns whether the
    /// file has such an entry.
    pub fn disable_plugin(&mut self, id: &str) -> bool {
        self.plugins
            .iter_mut()
            .find(|entry| is_entry_of(entry, id))
            .map(|entry| set(entry, "enabled", false))
            .is_some()
    }

    /// Deletes the entry of the plugin `id`, with its config. Returns whether there was one.
    pub fn remove_plugin(&mut self, id: &str) -> bool {
        let before = self.plugins.len();
        self.plugins.retain(|entry| !is_entry_of(entry, id));
        self.plugins.len() != before
    }

    /// Sets the default model and the thinking level it runs at.
    pub fn set_default_model(&mut self, model: &ModelRef, level: ThinkingLevel) {
        set(&mut self.document, "model", model.to_string());
        set(&mut self.document, "thinking", level.name());
    }

    /// Marks `model` as a favourite, after the ones already marked. Returns whether it was not
    /// one already: a favourite that exists keeps its place and its thinking level.
    pub fn add_favourite(&mut self, model: &ModelRef) -> bool {
        if self.favourite_entry(model).is_some() {
            return false;
        }
        let mut entry = Table::new();
        entry.insert("model", value(model.to_string()));
        self.favourites.push(entry);
        true
    }

    /// Takes `model` off the favourites, with the thinking level saved for it. Returns whether it
    /// was one.
    pub fn remove_favourite(&mut self, model: &ModelRef) -> bool {
        let before = self.favourites.len();
        self.favourites.retain(|entry| !is_favourite(entry, model));
        self.favourites.len() != before
    }

    /// Saves `level` as the thinking level the favourite `model` is asked for. Returns whether
    /// `model` is a favourite: one that is not has nowhere to keep it.
    pub fn set_favourite_thinking(&mut self, model: &ModelRef, level: ThinkingLevel) -> bool {
        self.favourite_entry(model)
            .map(|entry| set(entry, "thinking", level.name()))
            .is_some()
    }

    fn favourite_entry(&mut self, model: &ModelRef) -> Option<&mut Table> {
        self.favourites
            .iter_mut()
            .find(|entry| is_favourite(entry, model))
    }

    /// What the file would hold if it were saved now.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let mut document = self.document.clone();
        for (key, tables) in [(PLUGIN, &self.plugins), (FAVOURITE, &self.favourites)] {
            if !tables.is_empty() {
                document.insert(key, Item::ArrayOfTables(tables.clone()));
            }
        }
        document.to_string()
    }

    /// Writes the file, and the directories above it when they do not exist yet. The file is
    /// replaced whole, so another process saving at the same time never mixes its file into
    /// this one.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Read`] when the file cannot be written.
    pub fn save(&self) -> Result<(), ConfigError> {
        // A symlink into a dotfiles repo is followed, so it stays one.
        let target = self
            .path
            .canonicalize()
            .unwrap_or_else(|_| self.path.clone());
        let toml = self.to_toml();
        replace_file(&target, toml.as_bytes(), FileMode::KeptOr(NEW_FILE_MODE)).map_err(|source| {
            ConfigError::Read {
                path: self.path.clone(),
                source,
            }
        })
    }

    /// Lets `edit` change the entry of the plugin `id`, which is added at the end first when the
    /// file has none.
    fn edit_entry(&mut self, id: &str, edit: impl FnOnce(&mut Table)) {
        let found = self.plugins.iter_mut().find(|entry| is_entry_of(entry, id));
        if let Some(entry) = found {
            return edit(entry);
        }
        let mut entry = Table::new();
        entry.insert("id", value(id));
        edit(&mut entry);
        self.plugins.push(entry);
    }
}

/// Makes `change` to the config file at `path` and returns the config the file holds after it.
/// It waits for another session's change to the file to be done, which is why it is made off the
/// async threads.
///
/// # Errors
///
/// Returns [`ConfigError`] and leaves the file as it was when it does not load, or cannot be
/// written.
pub(crate) async fn edit(
    path: PathBuf,
    change: impl FnOnce(&mut ConfigFile) + Send + 'static,
) -> Result<Config, ConfigError> {
    let unwritten = path.clone();
    tokio::task::spawn_blocking(move || edit_locked(&path, change))
        .await
        .unwrap_or_else(|error| {
            Err(ConfigError::Read {
                path: unwritten,
                source: std::io::Error::other(error),
            })
        })
}

fn edit_locked(path: &Path, change: impl FnOnce(&mut ConfigFile)) -> Result<Config, ConfigError> {
    let _locked = lock(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })?;
    match Config::load(path) {
        Ok(_) | Err(ConfigError::NotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let mut file = ConfigFile::open(path)?;
    change(&mut file);
    file.save()?;
    Config::parse(&file.to_toml(), path)
}

/// Takes the lock that orders changes to the config file, which is held until the returned file
/// is dropped. The lock is on the directory the file is in: the file itself is replaced by each
/// write, and a lock on what was replaced orders nothing.
fn lock(path: &Path) -> std::io::Result<File> {
    let target = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let directory: PathBuf = target.parent().map(Path::to_owned).unwrap_or_default();
    std::fs::create_dir_all(&directory)?;
    let locked = File::open(&directory)?;
    locked.lock()?;
    Ok(locked)
}

fn is_entry_of(entry: &Table, id: &str) -> bool {
    entry.get("id").and_then(Item::as_str) == Some(id)
}

fn is_favourite(entry: &Table, model: &ModelRef) -> bool {
    entry.get("model").and_then(Item::as_str) == Some(model.to_string().as_str())
}

/// Takes the list of tables `key` out of `document`, which is empty when the file has none.
fn take_tables(
    document: &mut DocumentMut,
    key: &str,
    path: &Path,
) -> Result<ArrayOfTables, ConfigError> {
    match document.remove(key).map(Item::into_array_of_tables) {
        None => Ok(ArrayOfTables::new()),
        Some(Ok(tables)) => Ok(tables),
        Some(Err(_)) => Err(ConfigError::Invalid {
            path: path.to_owned(),
            message: format!("`{key}` must be a list of tables"),
        }),
    }
}

/// `source` as the inline table it is written as in the file.
fn source_table(source: &PluginSource) -> InlineTable {
    let mut table = InlineTable::new();
    match source {
        PluginSource::Cargo(cargo) => cargo_table(&mut table, cargo),
        PluginSource::Path { path, bin } => {
            // A path that is not UTF-8 cannot be written to TOML; the lossy name will not build,
            // which says so at the first reload.
            table.insert("path", path.to_string_lossy().as_ref().into());
            if let Some(bin) = bin {
                table.insert("bin", bin.as_str().into());
            }
        }
        PluginSource::Command { program, args } => {
            let words = std::iter::once(program).chain(args);
            table.insert(
                "command",
                words.map(String::as_str).collect::<Array>().into(),
            );
        }
    }
    table
}

/// `bin` is written only when it is not the crate's name, which is what reading it back assumes.
fn cargo_table(table: &mut InlineTable, source: &CargoSource) {
    let text_fields = [
        ("crate", source.crate_name.as_deref()),
        ("version", source.version.as_deref()),
        ("git", source.git.as_deref()),
        ("rev", source.rev.as_deref()),
        ("tag", source.tag.as_deref()),
        ("branch", source.branch.as_deref()),
    ];
    for (key, field) in text_fields {
        if let Some(field) = field {
            table.insert(key, field.into());
        }
    }
    if source.crate_name.as_deref() != Some(source.bin.as_str()) {
        table.insert("bin", source.bin.as_str().into());
    }
}

/// Gives `key` of `table` the value `new`, keeping the comments and spacing around the key and
/// the value it had.
fn set(table: &mut Table, key: &str, new: impl Into<TomlValue>) {
    let mut new = new.into();
    let Some(item) = table.get_mut(key) else {
        table.insert(key, Item::Value(new));
        return;
    };
    if let Some(old) = item.as_value() {
        *new.decor_mut() = old.decor().clone();
    }
    *item = Item::Value(new);
}

/// Makes `table` say `fields`, touching only what differs: a key that is not in `fields` is
/// removed, a scalar that says the same is left with its comments, and nested tables are merged
/// the same way.
fn merge_table(table: &mut Table, fields: &serde_json::Map<String, Value>) {
    let stale: Vec<String> = table
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| fields.get(key).and_then(item_from).is_none())
        .collect();
    for key in stale {
        table.remove(&key);
    }
    for (key, field) in fields {
        let Some(wanted) = item_from(field) else {
            continue;
        };
        match table.get_mut(key) {
            Some(existing) => {
                if !merge_item(existing, field, &wanted) {
                    *existing = wanted;
                }
            }
            None => {
                table.insert(key, wanted);
            }
        }
    }
}

/// Tries to make `existing` say `json` without replacing it; `false` when it has to be replaced.
fn merge_item(existing: &mut Item, json: &Value, wanted: &Item) -> bool {
    match (existing, json) {
        (Item::Table(table), Value::Object(fields)) => {
            merge_table(table, fields);
            true
        }
        (Item::ArrayOfTables(tables), Value::Array(items))
            if items.iter().all(Value::is_object) =>
        {
            let mut wanted_tables = items.iter().filter_map(Value::as_object);
            let mut kept = 0;
            for table in tables.iter_mut() {
                let Some(fields) = wanted_tables.next() else {
                    break;
                };
                merge_table(table, fields);
                kept += 1;
            }
            while tables.len() > kept {
                tables.remove(kept);
            }
            for fields in wanted_tables {
                tables.push(table_from(fields));
            }
            true
        }
        (existing, _) => same_value(existing, wanted),
    }
}

/// Whether two items hold the same value, whatever comments and spacing surround them.
fn same_value(left: &Item, right: &Item) -> bool {
    let plain = |item: &Item| {
        item.as_value()
            .map(|found| found.clone().decorated("", "").to_string())
    };
    plain(left).is_some() && plain(left) == plain(right)
}

/// A JSON object as a TOML table: nested objects become sub-tables and arrays of objects become
/// arrays of tables, so a config the wizard writes reads like one a person wrote.
fn table_from(fields: &serde_json::Map<String, Value>) -> Table {
    let mut table = Table::new();
    for (key, field) in fields {
        if let Some(item) = item_from(field) {
            table.insert(key, item);
        }
    }
    table
}

fn item_from(json: &Value) -> Option<Item> {
    Some(match json {
        Value::Null => return None,
        Value::Bool(flag) => value(*flag),
        Value::Number(number) => match (number.as_i64(), number.as_f64()) {
            (Some(integer), _) => value(integer),
            (None, Some(float)) => value(float),
            (None, None) => return None,
        },
        Value::String(text) => value(text.as_str()),
        Value::Object(fields) => Item::Table(table_from(fields)),
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_object) => {
            let tables = items.iter().filter_map(Value::as_object).map(table_from);
            Item::ArrayOfTables(tables.collect())
        }
        Value::Array(items) => {
            let mut array = Array::new();
            array.extend(
                items
                    .iter()
                    .filter_map(item_from)
                    .filter_map(|item| item.into_value().ok()),
            );
            value(array)
        }
    })
}
