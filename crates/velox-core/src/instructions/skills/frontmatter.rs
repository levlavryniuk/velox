//! A skill file's YAML frontmatter, and what the Agent Skills spec says about its fields.

use serde_norway::Value;

const MAX_NAME_LENGTH: usize = 64;
const MAX_DESCRIPTION_LENGTH: usize = 1024;

/// The fields of the frontmatter that velox reads; the rest of the Agent Skills fields are
/// ignored.
///
/// Like pi, a field of the wrong type counts as absent rather than failing the skill.
#[derive(Default)]
pub(super) struct Frontmatter {
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
    /// `disable-model-invocation: true`.
    pub(super) model_invocation_disabled: bool,
}

/// The frontmatter of a skill file, or the defaults when the file has none.
pub(super) fn parse(source: &str) -> Result<Frontmatter, String> {
    let Some(yaml) = block(source).filter(|yaml| !yaml.trim().is_empty()) else {
        return Ok(Frontmatter::default());
    };
    let fields: Value =
        serde_norway::from_str(yaml).map_err(|error| format!("invalid frontmatter: {error}"))?;
    let text = |key: &str| fields.get(key)?.as_str().map(str::to_owned);
    Ok(Frontmatter {
        name: text("name"),
        description: text("description"),
        model_invocation_disabled: fields.get("disable-model-invocation")
            == Some(&Value::Bool(true)),
    })
}

/// What follows the frontmatter, or the whole `source` when it has none.
pub(super) fn body(source: &str) -> &str {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let Some(rest) = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
    else {
        return source;
    };
    rest.find("\n---")
        .and_then(|end| rest.get(end + "\n---".len()..))
        .and_then(|after| after.split_once('\n').map(|(_, body)| body))
        .unwrap_or(source)
}

/// The text between the opening `---` line and the next `---` line.
fn block(source: &str) -> Option<&str> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let rest = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    rest.get(..end)
}

/// What the Agent Skills spec says is wrong with `name`.
pub(super) fn name_problems(name: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let length = name.chars().count();
    if length > MAX_NAME_LENGTH {
        problems.push(format!(
            "name exceeds {MAX_NAME_LENGTH} characters ({length})"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        problems.push("name must be lowercase a-z, 0-9 and hyphens only".to_owned());
    }
    if name.starts_with('-') || name.ends_with('-') {
        problems.push("name must not start or end with a hyphen".to_owned());
    }
    if name.contains("--") {
        problems.push("name must not contain consecutive hyphens".to_owned());
    }
    problems
}

pub(super) fn description_problem(description: &str) -> Option<String> {
    let length = description.chars().count();
    (length > MAX_DESCRIPTION_LENGTH)
        .then(|| format!("description exceeds {MAX_DESCRIPTION_LENGTH} characters ({length})"))
}
