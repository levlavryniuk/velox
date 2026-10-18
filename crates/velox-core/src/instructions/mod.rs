//! Skills and context files: discovered by the Core at start, listed in the system prompt.
//!
//! Both are a pi-compatibility guarantee, so the Core owns them rather than a plugin. The model
//! loads a skill on demand with whatever file-read tool a plugin supplies.

mod context_files;
mod skills;

use crate::prompt::Environment;
use crate::tools::ToolRegistry;
use context_files::ContextFile;
use skills::Skill;

/// The tool the model loads skill files with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkillReader {
    /// A tool named `read`.
    Read,
    /// No `read` tool, but a `bash` one that can `cat` the file.
    Bash,
}

impl SkillReader {
    /// The tool `tools` offers for reading a skill file, preferring `read` over `bash`.
    fn detect(tools: &ToolRegistry) -> Option<Self> {
        [(Self::Read, "read"), (Self::Bash, "bash")]
            .into_iter()
            .find(|(_, name)| tools.get(name).is_some())
            .map(|(reader, _)| reader)
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Read => {
                "Use the read tool to load a skill's file when the task matches its description."
            }
            Self::Bash => "Use bash to load a skill's file when the task matches its description.",
        }
    }
}

/// The skills and context files found for this working directory.
pub(crate) struct Instructions {
    skills: Vec<Skill>,
    reader: Option<SkillReader>,
    context_files: Vec<ContextFile>,
}

impl Instructions {
    /// Looks for skills and context files around `environment`, and for the tool that reads
    /// skill files among `tools`.
    ///
    /// The warnings say what was skipped or why skills are not offered to the model.
    pub(crate) fn discover(environment: &Environment, tools: &ToolRegistry) -> (Self, Vec<String>) {
        let (mut skills, mut warnings) = skills::discover(environment);
        skills.retain(Skill::is_model_invocable);
        let (context_files, context_warnings) = context_files::discover(environment);
        warnings.extend(context_warnings);

        let reader = SkillReader::detect(tools);
        if reader.is_none() && !skills.is_empty() {
            warnings.push(format!(
                "{} skill(s) found but no plugin supplies a `read` or `bash` tool to load them \
                 with, so they are left out of the system prompt",
                skills.len()
            ));
        }
        let instructions = Self {
            skills,
            reader,
            context_files,
        };
        (instructions, warnings)
    }

    /// The system-prompt sections: the skills list, then the context files. Either is left out
    /// when there is nothing to put in it.
    pub(crate) fn sections(&self) -> Vec<String> {
        let skills = self
            .reader
            .filter(|_| !self.skills.is_empty())
            .map(|reader| skills::render(&self.skills, reader.hint()));
        let context_files =
            (!self.context_files.is_empty()).then(|| context_files::render(&self.context_files));
        skills.into_iter().chain(context_files).collect()
    }
}
