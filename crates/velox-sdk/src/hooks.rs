//! The author-facing hook traits.

use std::future::Future;

use velox_protocol::{PluginError, PromptSection};

/// The `system_prompt` hook: adds sections to the system prompt.
///
/// The Core asks at the start of every run, so a section may change between runs. Sections of
/// all plugins follow the Core's base prompt in config order. Return an error and the plugin's
/// sections are left out of that run, with a notice to the user.
///
/// For a section that never changes, use [`PluginBuilder::prompt_section`] instead.
///
/// [`PluginBuilder::prompt_section`]: crate::PluginBuilder::prompt_section
pub trait SystemPrompt: Send + Sync + 'static {
    /// The sections to add for the run that is starting.
    fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send;
}

/// A section whose text never changes.
pub(crate) struct StaticSection(pub(crate) PromptSection);

impl SystemPrompt for StaticSection {
    fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send {
        std::future::ready(Ok(vec![self.0.clone()]))
    }
}
