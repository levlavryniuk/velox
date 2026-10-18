//! Skills (`SKILL.md`), discovered as pi does.
//!
//! Roots are scanned in precedence order, project before global, and the first skill to claim a
//! name keeps it:
//!
//! 1. `<cwd>/.velox/skills`
//! 2. `.agents/skills` in the working directory and each ancestor up to the git root
//! 3. `~/.config/velox/skills`
//! 4. `~/.agents/skills`

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use serde::Deserialize;

use crate::prompt::Environment;

const SKILL_FILE: &str = "SKILL.md";
const IGNORE_FILE: &str = ".fdignore";
const MAX_NAME_LENGTH: usize = 64;
const MAX_DESCRIPTION_LENGTH: usize = 1024;

/// A skill as the model is told about it.
pub(super) struct Skill {
    name: String,
    description: String,
    path: PathBuf,
    model_invocable: bool,
}

impl Skill {
    /// Whether the model may pick the skill itself; `disable-model-invocation: true` reserves it
    /// for the user.
    pub(super) fn is_model_invocable(&self) -> bool {
        self.model_invocable
    }
}

/// The skills found for `environment`, and a warning for each file skipped or suspect.
pub(super) fn discover(environment: &Environment) -> (Vec<Skill>, Vec<String>) {
    let mut collector = Collector::default();
    for root in roots(environment) {
        collector.scan(&root);
    }
    (collector.skills, collector.warnings)
}

fn roots(environment: &Environment) -> Vec<PathBuf> {
    let user_agents = environment
        .home
        .as_ref()
        .map(|home| home.join(".agents/skills"));
    let mut roots = vec![environment.cwd.join(".velox/skills")];
    roots.extend(
        project_dirs(&environment.cwd)
            .into_iter()
            .map(|dir| dir.join(".agents/skills"))
            .filter(|root| Some(root) != user_agents.as_ref()),
    );
    roots.extend(environment.global_dir().map(|dir| dir.join("skills")));
    roots.extend(user_agents);
    roots
}

/// `cwd` and its ancestors up to the git root, or up to the filesystem root outside a repo.
fn project_dirs(cwd: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in cwd.ancestors() {
        dirs.push(dir.to_owned());
        if dir.join(".git").exists() {
            break;
        }
    }
    dirs
}

#[derive(Default)]
struct Collector {
    skills: Vec<Skill>,
    warnings: Vec<String>,
    /// The real paths already looked at, so a skill reachable by two paths is listed once.
    files: HashSet<PathBuf>,
}

impl Collector {
    fn scan(&mut self, root: &Path) {
        for file in skill_files(root) {
            let real = file.canonicalize().unwrap_or_else(|_| file.clone());
            if self.files.insert(real) {
                self.add(&file);
            }
        }
    }

    fn add(&mut self, file: &Path) {
        let Some(skill) = self.load(file) else { return };
        match self.skills.iter().find(|taken| taken.name == skill.name) {
            Some(winner) => self.warnings.push(format!(
                "skill `{}` at {} ignored: {} already provides it",
                skill.name,
                skill.path.display(),
                winner.path.display()
            )),
            None => self.skills.push(skill),
        }
    }

    /// Reads the skill in `file`. Problems that leave the skill usable are warned about; a
    /// skill that cannot be used is skipped, with a warning unless the file is only a candidate.
    fn load(&mut self, file: &Path) -> Option<Skill> {
        let declared = file.file_name() == Some(OsStr::new(SKILL_FILE));
        let mut warn = |message: String| {
            self.warnings
                .push(format!("skill {}: {message}", file.display()));
        };
        let source = std::fs::read_to_string(file)
            .map_err(|error| warn(error.to_string()))
            .ok()?;
        let metadata = match parse_frontmatter(&source) {
            Ok(metadata) => metadata,
            Err(error) => {
                if declared {
                    warn(error);
                }
                return None;
            }
        };
        let Some(description) = metadata.description.filter(|text| !text.trim().is_empty()) else {
            if declared {
                warn("description is required, skill skipped".to_owned());
            }
            return None;
        };
        let name = metadata
            .name
            .filter(|name| !name.is_empty())
            .or_else(|| default_name(file, declared))?;
        name_problems(&name)
            .into_iter()
            .chain(description_problem(&description))
            .for_each(&mut warn);
        Some(Skill {
            name,
            description,
            path: file.to_owned(),
            model_invocable: !metadata.disable_model_invocation,
        })
    }
}

/// The name a skill without a `name` goes by: its directory, or for a loose `.md` file its stem.
fn default_name(file: &Path, declared: bool) -> Option<String> {
    let name = if declared {
        file.parent()?.file_name()?
    } else {
        file.file_stem()?
    };
    Some(name.to_string_lossy().into_owned())
}

/// The files under `root` that may hold a skill: every `SKILL.md`, and the `.md` files directly
/// in `root`.
///
/// A directory with a `SKILL.md` is a skill and is not searched further. Hidden entries,
/// `node_modules` and whatever `.gitignore`, `.ignore` or `.fdignore` files under `root` exclude
/// are skipped; symlinks are followed. Entries the walk cannot read are skipped too, as pi does.
fn skill_files(root: &Path) -> Vec<PathBuf> {
    WalkBuilder::new(root)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(true)
        .add_custom_ignore_filename(IGNORE_FILE)
        .sort_by_file_name(Ord::cmp)
        .filter_entry(|entry| {
            entry.file_name() != "node_modules" && !is_inside_skill(entry.path(), entry.depth())
        })
        .build()
        .flatten()
        .filter(|entry| {
            let is_skill_file = entry.file_name() == SKILL_FILE;
            let is_root_markdown =
                entry.depth() == 1 && entry.path().extension() == Some(OsStr::new("md"));
            entry.path().is_file() && (is_skill_file || is_root_markdown)
        })
        .map(ignore::DirEntry::into_path)
        .collect()
}

/// Whether `path` sits next to a `SKILL.md` that is not `path` itself.
fn is_inside_skill(path: &Path, depth: usize) -> bool {
    depth > 0
        && path.file_name() != Some(OsStr::new(SKILL_FILE))
        && path
            .parent()
            .is_some_and(|dir| dir.join(SKILL_FILE).is_file())
}

/// The fields of the YAML frontmatter that velox reads; the rest of the Agent Skills fields are
/// ignored.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "disable-model-invocation")]
    disable_model_invocation: bool,
}

/// The frontmatter of a skill file, or the defaults when the file has none.
fn parse_frontmatter(source: &str) -> Result<Frontmatter, String> {
    let Some(yaml) = frontmatter_block(source) else {
        return Ok(Frontmatter::default());
    };
    if yaml.trim().is_empty() {
        return Ok(Frontmatter::default());
    }
    serde_norway::from_str(yaml).map_err(|error| format!("invalid frontmatter: {error}"))
}

/// The text between the opening `---` line and the next `---` line.
fn frontmatter_block(source: &str) -> Option<&str> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let rest = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    rest.get(..end)
}

/// What the Agent Skills spec says is wrong with `name`.
fn name_problems(name: &str) -> Vec<String> {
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

fn description_problem(description: &str) -> Option<String> {
    let length = description.chars().count();
    (length > MAX_DESCRIPTION_LENGTH)
        .then(|| format!("description exceeds {MAX_DESCRIPTION_LENGTH} characters ({length})"))
}

/// The skills list for the system prompt, as the Agent Skills standard formats it.
pub(super) fn render(skills: &[Skill], reader_hint: &str) -> String {
    let mut lines = vec![
        "The following skills provide specialized instructions for specific tasks.".to_owned(),
        reader_hint.to_owned(),
        "When a skill file references a relative path, resolve it against the skill directory \
         (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands."
            .to_owned(),
        String::new(),
        "<available_skills>".to_owned(),
    ];
    for skill in skills {
        lines.extend([
            "  <skill>".to_owned(),
            format!("    <name>{}</name>", escape_xml(&skill.name)),
            format!(
                "    <description>{}</description>",
                escape_xml(&skill.description)
            ),
            format!(
                "    <location>{}</location>",
                escape_xml(&skill.path.to_string_lossy())
            ),
            "  </skill>".to_owned(),
        ]);
    }
    lines.push("</available_skills>".to_owned());
    lines.join("\n")
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
