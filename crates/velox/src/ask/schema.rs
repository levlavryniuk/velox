//! Asking the user for a plugin's config from its JSON Schema.
//!
//! Only what a plugin cannot start without is asked: the required properties, and for those the
//! nested ones too. What the schema marks optional, or gives a default, is left to the file.

use std::pin::Pin;

use serde_json::{Map, Value, json};

use super::{Interface, Stop, confirm, select, text};

/// How far a `$ref` chain is followed before the schema is taken to loop.
const MAX_DEPTH: usize = 16;

/// A value the user fills in, boxed because a schema may nest in itself.
type Asking<'a> = Pin<Box<dyn Future<Output = Result<Value, Stop>> + 'a>>;

/// The config section that satisfies `schema`, as the user answers for each required property.
pub(crate) async fn fill(schema: &Value, interface: &mut impl Interface) -> Result<Value, Stop> {
    Filler {
        root: schema,
        interface,
    }
    .ask(schema, "")
    .await
}

/// The names of the properties `fill` would ask for, nested ones as `outer.inner`: what a
/// section must have for the plugin to start.
pub(crate) fn required_fields(schema: &Value) -> Vec<String> {
    let mut names = Vec::new();
    collect_required(schema, schema, "", &mut names);
    names
}

fn collect_required(root: &Value, schema: &Value, prefix: &str, names: &mut Vec<String>) {
    let schema = resolve(root, schema);
    let properties = schema.get("properties").and_then(Value::as_object);
    let required = schema.get("required").and_then(Value::as_array);
    for name in required.into_iter().flatten().filter_map(Value::as_str) {
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}.{name}")
        };
        let property = properties.and_then(|properties| properties.get(name));
        let nested = property.map(|property| resolve(root, property));
        match nested {
            Some(nested) if nested.get("required").is_some() => {
                collect_required(root, nested, &path, names);
            }
            Some(_) | None => names.push(path),
        }
    }
}

struct Filler<'a, I> {
    /// The whole schema, which `$ref`s point into.
    root: &'a Value,
    interface: &'a mut I,
}

impl<I: Interface> Filler<'_, I> {
    /// A value of `schema`, called `label` for the user.
    fn ask<'b>(&'b mut self, schema: &'b Value, label: &'b str) -> Asking<'b> {
        Box::pin(async move {
            let placeholder = description(schema);
            let resolved = resolve(self.root, schema);
            if let Some(options) = resolved.get("enum").and_then(Value::as_array) {
                return self.choose(options, label).await;
            }
            match kind(resolved) {
                Some("object") => self.object(resolved, label).await,
                Some("array") => self.array(resolved, label).await,
                Some("boolean") => Ok(Value::Bool(confirm(self.interface, label).await?)),
                Some(kind @ ("string" | "integer" | "number")) => {
                    self.scalar(kind, label, placeholder).await
                }
                other => Err(Stop::Failed(format!(
                    "cannot ask for `{label}`: its type ({}) is not one velox can prompt for; \
                     write it in the config instead",
                    other.unwrap_or("unknown")
                ))),
            }
        })
    }

    async fn choose(&mut self, options: &[Value], label: &str) -> Result<Value, Stop> {
        let names = options.iter().map(display).collect();
        let picked = select(self.interface, label, names).await?;
        options.get(picked).cloned().ok_or(Stop::Cancelled)
    }

    /// Each required property, in the order the schema lists them.
    async fn object(&mut self, schema: &Value, label: &str) -> Result<Value, Stop> {
        let properties = schema.get("properties").and_then(Value::as_object);
        let required = schema.get("required").and_then(Value::as_array);
        let mut fields = Map::new();
        for name in required.into_iter().flatten().filter_map(Value::as_str) {
            let Some(property) = properties.and_then(|properties| properties.get(name)) else {
                continue;
            };
            let path = if label.is_empty() {
                name.to_owned()
            } else {
                format!("{label}.{name}")
            };
            fields.insert(name.to_owned(), self.ask(property, &path).await?);
        }
        Ok(Value::Object(fields))
    }

    /// Items until the user has no more; a list of text is typed as one comma-separated line.
    async fn array(&mut self, schema: &Value, label: &str) -> Result<Value, Stop> {
        let items = schema.get("items").unwrap_or(&Value::Null);
        if kind(resolve(self.root, items)) == Some("string") {
            return self.strings(label, description(schema)).await;
        }
        let mut values = Vec::new();
        loop {
            let item = format!("{label}[{}]", values.len() + 1);
            values.push(self.ask(items, &item).await?);
            let more = format!("Add another to {label}?");
            if !confirm(self.interface, &more).await? {
                return Ok(Value::Array(values));
            }
        }
    }

    async fn strings(&mut self, label: &str, placeholder: Option<String>) -> Result<Value, Stop> {
        let title = format!("{label} (comma-separated)");
        loop {
            let line = text(self.interface, &title, placeholder.clone()).await?;
            let items: Vec<Value> = line
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| json!(item))
                .collect();
            if !items.is_empty() {
                return Ok(Value::Array(items));
            }
            self.interface
                .note(&format!("{label} needs at least one entry"))?;
        }
    }

    /// A line of text, or a number, asked again until it is one.
    async fn scalar(
        &mut self,
        kind: &str,
        label: &str,
        placeholder: Option<String>,
    ) -> Result<Value, Stop> {
        loop {
            let line = text(self.interface, label, placeholder.clone()).await?;
            let line = line.trim();
            let parsed = match kind {
                "string" => (!line.is_empty()).then(|| json!(line)),
                "integer" => line.parse::<i64>().ok().map(Value::from),
                _ => line.parse::<f64>().ok().map(Value::from),
            };
            match parsed {
                Some(value) => return Ok(value),
                None => self
                    .interface
                    .note(&format!("{label} needs {}", expected(kind)))?,
            }
        }
    }
}

/// The schema `schema` stands for within `root`: what its `$ref` points to, or its first
/// alternative.
fn resolve<'s>(root: &'s Value, schema: &'s Value) -> &'s Value {
    let mut current = schema;
    for _ in 0..MAX_DEPTH {
        let next = current
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| root.pointer(reference.trim_start_matches('#')))
            .or_else(|| first_alternative(current));
        match next {
            Some(next) => current = next,
            None => break,
        }
    }
    current
}

/// What the user is asked for, for a scalar of `kind`.
fn expected(kind: &str) -> &'static str {
    match kind {
        "integer" => "a whole number",
        "number" => "a number",
        _ => "some text",
    }
}

/// The type a schema names; a nullable one (`["string", "null"]`) is asked as the other.
fn kind(schema: &Value) -> Option<&str> {
    match schema.get("type")? {
        Value::String(kind) => Some(kind),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .find(|kind| *kind != "null"),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
    }
}

/// The first way a schema lets a value be, for one that is `allOf`, `anyOf` or `oneOf` several:
/// the first that is not `null`, so the plainest alternative written first is the one asked for.
fn first_alternative(schema: &Value) -> Option<&Value> {
    ["allOf", "anyOf", "oneOf"]
        .into_iter()
        .filter_map(|keyword| schema.get(keyword)?.as_array())
        .flatten()
        .find(|alternative| kind(alternative) != Some("null"))
}

/// What the schema says about a value, as a hint for the user.
fn description(schema: &Value) -> Option<String> {
    let text = schema.get("description")?.as_str()?;
    Some(text.lines().next().unwrap_or(text).trim().to_owned())
}

fn display(option: &Value) -> String {
    option
        .as_str()
        .map_or_else(|| option.to_string(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_required_fields_are_named_down_to_the_nested_ones() {
        let schema = json!({
            "type": "object",
            "properties": {
                "token": { "type": "string" },
                "region": { "type": "string" },
                "server": { "$ref": "#/$defs/server" },
                "retries": { "type": "integer" },
            },
            "required": ["token", "server"],
            "$defs": {
                "server": {
                    "type": "object",
                    "properties": { "host": { "type": "string" } },
                    "required": ["host"],
                },
            },
        });

        assert_eq!(required_fields(&schema), ["token", "server.host"]);
    }
}
