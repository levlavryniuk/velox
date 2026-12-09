//! Skills (`SKILL.md`), discovered as pi does.
//!
//! Roots are scanned in precedence order, project before global, and the first skill to claim a
//! name keeps it:
//!
//! 1. `<cwd>/.velox/skills`
//! 2. `.agents/skills` in the working directory and each ancestor up to the git root
//! 3. `~/.config/velox/skills`
//! 4. `~/.agents/skills`
//! 5. The bundled `velox` skill, unless a file already provides it

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::prompt::Environment;
use crate::tools::ToolRegistry;
use ignore::WalkBuilder;

mod frontmatter;

const SKILL_FILE: &str = "SKILL.md";
const IGNORE_FILE: &str = ".fdignore";
const BUNDLED: &str = include_str!("../../../../../docs/user/skills/velox/SKILL.md");

enum SkillSource {
    File(PathBuf),
    Bundled,
}

/// A skill as the model is told about it.
pub(super) struct Skill {
    name: String,
    description: String,
    source: SkillSource,
    model_invocation_disabled: bool,
}

impl Skill {
    fn bundled() -> Result<Self, String> {
        let metadata = frontmatter::parse(BUNDLED)?;
        Ok(Self {
            name: metadata.name.ok_or("bundled skill needs a name")?,
            description: metadata
                .description
                .ok_or("bundled skill needs a description")?,
            source: SkillSource::Bundled,
            model_invocation_disabled: metadata.model_invocation_disabled,
        })
    }

    pub(super) fn is_bundled(&self) -> bool {
        matches!(self.source, SkillSource::Bundled)
    }

    pub(super) fn readable_with(&self, reader: SkillReader) -> bool {
        !self.is_bundled() || matches!(reader, SkillReader::Bash | SkillReader::ReadAndBash)
    }

    fn location(&self) -> String {
        match &self.source {
            SkillSource::File(path) => path.display().to_string(),
            SkillSource::Bundled => "run `vx docs skill` with bash; this is not a file".to_owned(),
        }
    }

    /// Whether the model may pick the skill itself; `disable-model-invocation: true` reserves it
    /// for the user.
    pub(super) fn is_model_invocable(&self) -> bool {
        !self.model_invocation_disabled
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn description(&self) -> &str {
        &self.description
    }

    /// The skill's instructions in a tag, as pi sends them: what typing `/name` attaches to a
    /// message.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the skill file, which may have changed since discovery.
    pub(super) fn block(&self) -> std::io::Result<String> {
        let (source, references) = match &self.source {
            SkillSource::File(path) => (
                Cow::Owned(std::fs::read_to_string(path)?),
                format!(
                    "References are relative to {}.",
                    path.parent().unwrap_or(path).display()
                ),
            ),
            SkillSource::Bundled => (Cow::Borrowed(BUNDLED), "Bundled with velox.".to_owned()),
        };
        Ok(format!(
            "<skill name=\"{}\" location=\"{}\">\n{references}\n\n{}\n</skill>",
            self.name,
            self.location(),
            frontmatter::body(&source).trim(),
        ))
    }
}

/// The names of the skills whose [blocks](Skill::block) `message` starts with, and the user's own
/// text after them; `None` for a message that starts with none.
pub(super) fn split_expansion(message: &str) -> Option<(Vec<&str>, &str)> {
    let mut names = Vec::new();
    let mut rest = message;
    while let Some(block) = rest.strip_prefix("<skill name=\"") {
        let (name, body) = block.split_once('"')?;
        let (_, after) = body.split_once("\n</skill>")?;
        names.push(name);
        rest = after.strip_prefix("\n\n").unwrap_or(after);
    }
    (!names.is_empty()).then_some((names, rest))
}

/// The tool the model loads skill files with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SkillReader {
    /// A tool named `read`.
    Read,
    /// No `read` tool, but a `bash` one that can `cat` the file.
    Bash,
    /// File reads use `read`; embedded docs are loaded with `bash`.
    ReadAndBash,
}

impl SkillReader {
    /// The tool `tools` offers for reading a skill file, preferring `read` over `bash`.
    pub(super) fn detect(tools: &ToolRegistry) -> Option<Self> {
        match (tools.get("read").is_some(), tools.get("bash").is_some()) {
            (true, true) => Some(Self::ReadAndBash),
            (true, false) => Some(Self::Read),
            (false, true) => Some(Self::Bash),
            (false, false) => None,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Read | Self::ReadAndBash => {
                "Use the read tool to load a skill's file when the task matches its description."
            }
            Self::Bash => "Use bash to load a skill's file when the task matches its description.",
        }
    }
}

/// The skills found for `environment`, and a warning for each file skipped or suspect.
pub(super) fn discover(environment: &Environment) -> (Vec<Skill>, Vec<String>) {
    let mut collector = Collector::default();
    for root in roots(environment) {
        collector.scan(&root);
    }
    match Skill::bundled() {
        Ok(skill)
            if !collector
                .skills
                .iter()
                .any(|found| found.name == skill.name) =>
        {
            collector.skills.push(skill);
        }
        // The bundled skill is a fallback, not a competing user file.
        Ok(_) => {}
        Err(error) => collector.warnings.push(format!("bundled skill: {error}")),
    }
    (collector.skills, collector.warnings)
}

fn roots(environment: &Environment) -> Vec<PathBuf> {
    let user_agents = environment
        .home
        .as_ref()
        .map(|home| home.join(".agents/skills"));
    let mut roots = vec![environment.cwd.join(".velox/skills")];
    // `~/.agents/skills` is a global root: when the ancestor walk reaches it, it still ranks last.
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
                skill.location(),
                winner.location()
            )),
            None => self.skills.push(skill),
        }
    }

    /// Reads the skill in `file`. Problems that leave the skill usable are warned about; a
    /// skill that cannot be used is skipped, with a warning unless the file is only a candidate.
    fn load(&mut self, file: &Path) -> Option<Skill> {
        let is_skill_md = file.file_name() == Some(OsStr::new(SKILL_FILE));
        let mut warn = |message: String| {
            self.warnings
                .push(format!("skill {}: {message}", file.display()));
        };
        let source = std::fs::read_to_string(file)
            .map_err(|error| warn(error.to_string()))
            .ok()?;
        let metadata = match frontmatter::parse(&source) {
            Ok(metadata) => metadata,
            Err(error) => {
                if is_skill_md {
                    warn(error);
                }
                return None;
            }
        };
        let Some(description) = metadata.description.filter(|text| !text.trim().is_empty()) else {
            if is_skill_md {
                warn("description is required, skill skipped".to_owned());
            }
            return None;
        };
        let name = metadata
            .name
            .filter(|name| !name.is_empty())
            .or_else(|| default_name(file, is_skill_md))?;
        frontmatter::name_problems(&name)
            .into_iter()
            .chain(frontmatter::description_problem(&description))
            .for_each(&mut warn);
        Some(Skill {
            name,
            description,
            source: SkillSource::File(file.to_owned()),
            model_invocation_disabled: metadata.model_invocation_disabled,
        })
    }
}

/// The name a skill without a `name` goes by: its directory, or for a loose `.md` file its stem.
fn default_name(file: &Path, is_skill_md: bool) -> Option<String> {
    let name = if is_skill_md {
        file.parent()?.file_name()?
    } else {
        file.file_stem()?
    };
    Some(name.to_string_lossy().into_owned())
}

/// The files under `root` that may hold a skill: every `SKILL.md`, and the `.md` files directly
/// in `root`.
///
/// A directory with a `SKILL.md` is a skill and is not searched further. Hidden entries and
/// whatever `.gitignore`, `.ignore` or `.fdignore` files under `root` exclude are skipped;
/// symlinks are followed. Entries the walk cannot read are skipped too, as pi does.
fn skill_files(root: &Path) -> Vec<PathBuf> {
    WalkBuilder::new(root)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(true)
        .add_custom_ignore_filename(IGNORE_FILE)
        .sort_by_file_name(Ord::cmp)
        .filter_entry(|entry| !is_inside_skill(entry.path(), entry.depth()))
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

/// Skill metadata for the system prompt; the bundled location is a command, not a file.
pub(super) fn render(skills: &[&Skill], reader: SkillReader) -> String {
    let mut lines = vec![
        "The following skills provide specialized instructions for specific tasks.".to_owned(),
        reader.hint().to_owned(),
    ];
    if skills.iter().any(|skill| skill.is_bundled()) {
        lines.push(
            "A skill whose location starts with `run` is not a file: do not read it, run the \
             command it names with bash."
                .to_owned(),
        );
    }
    lines.push(
        "When a skill file references a relative path, resolve it against the skill directory \
         (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands."
            .to_owned(),
    );
    lines.extend([String::new(), "<available_skills>".to_owned()]);
    for skill in skills {
        lines.extend([
            "  <skill>".to_owned(),
            format!("    <name>{}</name>", escape_xml(&skill.name)),
            format!(
                "    <description>{}</description>",
                escape_xml(&skill.description)
            ),
            format!("    <location>{}</location>", escape_xml(&skill.location())),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_splits_into_its_skills_and_what_the_user_wrote() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("SKILL.md");
        let skill = Skill {
            name: "review".to_owned(),
            description: "x".to_owned(),
            source: SkillSource::File(path.clone()),
            model_invocation_disabled: false,
        };
        std::fs::write(&path, "---\nname: review\ndescription: x\n---\nBody\n").unwrap();
        let block = skill.block().unwrap();

        assert_eq!(
            split_expansion(&format!("{block}\n\nsrc/lib.rs")),
            Some((vec!["review"], "src/lib.rs"))
        );
        assert_eq!(split_expansion(&block), Some((vec!["review"], "")));
        assert_eq!(
            split_expansion(&format!("{block}\n\n{block}\n\nboth")),
            Some((vec!["review", "review"], "both"))
        );
        assert_eq!(split_expansion("<skill name=\"x\"> no end"), None);
        assert_eq!(split_expansion("hello"), None);
    }
}
