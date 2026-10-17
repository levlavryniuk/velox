//! Plugins that contribute system-prompt sections, for the Core's prompt pipeline.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use velox_sdk::{Plugin, PluginBuilder, PluginError, PromptSection, SystemPrompt};

/// A plugin whose one section, `id`, always reads `text`.
#[must_use]
pub fn prompt_plugin(id: &str, text: &str) -> Arc<dyn Plugin> {
    PluginBuilder::new(id).prompt_section(id, text).build()
}

/// A plugin whose section `counter` reads `run 1` the first time the hook is asked, `run 2` the
/// second time, and so on.
#[must_use]
pub fn counting_prompt_plugin(plugin_id: &str) -> Arc<dyn Plugin> {
    struct Counting(AtomicUsize);
    impl SystemPrompt for Counting {
        fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send {
            let run = self.0.fetch_add(1, Ordering::Relaxed) + 1;
            std::future::ready(Ok(vec![PromptSection::new(
                "counter",
                format!("run {run}"),
            )]))
        }
    }
    PluginBuilder::new(plugin_id)
        .system_prompt(Counting(AtomicUsize::new(0)))
        .build()
}

/// A plugin whose `system_prompt` hook always fails with "no prompt today".
#[must_use]
pub fn failing_prompt_plugin(plugin_id: &str) -> Arc<dyn Plugin> {
    struct Failing;
    impl SystemPrompt for Failing {
        fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send {
            std::future::ready(Err(PluginError::new("no prompt today")))
        }
    }
    PluginBuilder::new(plugin_id).system_prompt(Failing).build()
}
