//! Skills and context files: discovered by the Core at start, listed in the system prompt.
//!
//! Both are a pi-compatibility guarantee, so the Core owns them rather than a plugin. The model
//! loads a skill on demand with whatever file-read tool a plugin supplies.

mod context_files;
mod skills;

use crate::commands::split_command;
use crate::error::ExpandError;
use crate::prompt::Environment;
use crate::tools::ToolRegistry;
use context_files::ContextFile;
use skills::{Skill, SkillReader};

/// The skills a message attaches and the text the user typed to make it, when it is one that
/// [`Core::submit`](crate::Core::submit) expanded: a skill named where the text started is put
/// back there. `None` for any other message. A Front-end shows such a message as what the user
/// typed rather than as the skills' instructions.
#[must_use]
pub fn split_skill_message(message: &str) -> Option<(Vec<&str>, String)> {
    let (skills, text) = skills::split_expansion(message)?;
    // The text still names every skill, except one that started it.
    let leading = skills
        .first()
        .filter(|first| !slash_words(text).any(|name| name == **first));
    let typed = match leading {
        Some(name) => format!("/{name} {text}").trim_end().to_owned(),
        None => text.to_owned(),
    };
    Some((skills, typed))
}

/// The words of `text` that start with a slash, without it: the skills it may name.
fn slash_words(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .filter_map(|word| word.strip_prefix('/'))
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

    /// Every skill the user can attach as `/name`, as `(name, description)`: the ones the model
    /// may not pick for itself too.
    pub(crate) fn skills(&self) -> impl Iterator<Item = (&str, &str)> {
        self.skills
            .iter()
            .map(|skill| (skill.name(), skill.description()))
    }

    /// `text` as the message it stands for: the instructions of every skill it names with a
    /// `/name` word, then the text. A name that starts the text is taken out of it, as pi does;
    /// one further on stays where it was typed. Text that names no skill is returned as it is,
    /// and so are a command's (`is_command` says which names commands have, and those hide
    /// skills) and a message that was expanded before.
    ///
    /// # Errors
    ///
    /// Returns the error from reading a skill file.
    pub(crate) fn expand(
        &self,
        text: String,
        is_command: impl Fn(&str) -> bool,
    ) -> Result<String, ExpandError> {
        let leading = split_command(&text);
        if leading.is_some_and(|(name, _)| is_command(name))
            || skills::split_expansion(&text).is_some()
        {
            return Ok(text);
        }
        let mut attached: Vec<&Skill> = Vec::new();
        for name in slash_words(&text).filter(|name| !is_command(name)) {
            if !attached.iter().any(|skill| skill.name() == name) {
                attached.extend(self.skills.iter().find(|skill| skill.name() == name));
            }
        }
        let Some(first) = attached.first() else {
            return Ok(text);
        };
        let rest = match leading {
            Some((name, args)) if name == first.name() => args,
            _ => &text,
        };
        let mut parts = attached
            .iter()
            .map(|skill| {
                skill.block().map_err(|source| ExpandError {
                    skill: skill.name().to_owned(),
                    source,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !rest.is_empty() {
            parts.push(rest.to_owned());
        }
        Ok(parts.join("\n\n"))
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
