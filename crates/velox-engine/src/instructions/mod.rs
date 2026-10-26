//! Skills and context files: discovered by the Core at start, listed in the system prompt.
//!
//! Both are a pi-compatibility guarantee, so the Core owns them rather than a plugin. The model
//! loads a skill on demand with whatever file-read tool a plugin supplies.

mod context_files;
mod skills;

use crate::error::ExpandError;
use crate::prompt::Environment;
use crate::tools::ToolRegistry;
use context_files::ContextFile;
use skills::{Skill, SkillReader};

/// The skill name and the user's own text in a message made by typing `/skill-name text`, as
/// [`Core::submit`](crate::Core::submit) expands it. `None` for any other message. A Front-end
/// shows such a message as what the user typed rather than as the skill's instructions.
#[must_use]
pub fn split_skill_message(message: &str) -> Option<(&str, &str)> {
    skills::split_expansion(message)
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
        let (skills, mut warnings) = skills::discover(environment);
        let (context_files, context_warnings) = context_files::discover(environment);
        warnings.extend(context_warnings);

        let reader = SkillReader::detect(tools);
        let instructions = Self {
            skills,
            reader,
            context_files,
        };
        let offered = instructions
            .offered_skills()
            .filter(|skill| !skill.is_bundled())
            .count();
        if reader.is_none() && offered > 0 {
            warnings.push(format!(
                "{offered} skill(s) found but no plugin supplies a `read` or `bash` tool to load \
                 them with, so they are left out of the system prompt",
            ));
        }
        (instructions, warnings)
    }

    /// The skills the model may pick for itself.
    fn offered_skills(&self) -> impl Iterator<Item = &Skill> {
        self.skills
            .iter()
            .filter(|skill| skill.is_model_invocable())
    }

    /// Every skill the user can invoke as `/name`, as `(name, description)`: the ones the model
    /// may not pick for itself too.
    pub(crate) fn skills(&self) -> impl Iterator<Item = (&str, &str)> {
        self.skills
            .iter()
            .map(|skill| (skill.name(), skill.description()))
    }

    /// The message `/name args` stands for, when `name` is a skill; `None` otherwise.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the skill file.
    pub(crate) fn expand(&self, name: &str, args: &str) -> Option<Result<String, ExpandError>> {
        let skill = self.skills.iter().find(|skill| skill.name() == name)?;
        Some(skill.expand(args).map_err(|source| ExpandError {
            skill: name.to_owned(),
            source,
        }))
    }

    /// The system-prompt sections: the skills list, then the context files. Either is left out
    /// when there is nothing to put in it.
    pub(crate) fn sections(&self) -> Vec<String> {
        let skills = self.reader.and_then(|reader| {
            let readable: Vec<&Skill> = self
                .offered_skills()
                .filter(|skill| skill.readable_with(reader))
                .collect();
            (!readable.is_empty()).then(|| skills::render(&readable, reader))
        });
        let context_files =
            (!self.context_files.is_empty()).then(|| context_files::render(&self.context_files));
        skills.into_iter().chain(context_files).collect()
    }
}
