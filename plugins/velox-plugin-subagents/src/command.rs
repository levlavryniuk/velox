//! `/subagents`: the user picks an agent, then the model and thinking level it runs with.

use velox_sdk::{AvailableModel, Command, CommandCx, CommandError, CoreHandle, ThinkingLevel};

use crate::agents::AGENTS;
use crate::settings::{Choice, Chosen, reference};

/// The first option of the model and the level dialogs, which leaves the choice to the session.
const SAME: &str = "Same as the session";

pub(crate) struct Configure {
    chosen: Chosen,
}

impl Configure {
    pub(crate) fn new(chosen: Chosen) -> Self {
        Self { chosen }
    }
}

impl Command for Configure {
    const NAME: &'static str = "subagents";
    const DESCRIPTION: &'static str = "Choose the model and thinking level each subagent runs with";

    /// Asks for the agent, its model and its level, and saves them; the user giving up on any
    /// of the three changes nothing.
    async fn run(&self, _args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let core = cx.core();
        let settings = self.chosen.get();
        let agents = AGENTS.map(|agent| format!("{}: {}", agent.name, settings.of(agent.name)));
        let Some(agent) = pick(core, "Which subagent?", agents)
            .await?
            .and_then(|index| AGENTS.get(index))
        else {
            return Ok(());
        };

        let models = core.models().await?;
        let title = format!("Which model should the {} run on?", agent.name);
        let options = std::iter::once(SAME.to_owned()).chain(models.iter().map(reference));
        let Some(index) = pick(core, &title, options).await? else {
            return Ok(());
        };
        let model = index.checked_sub(1).and_then(|index| models.get(index));

        let levels = levels_of(model);
        let title = format!("Which thinking level should the {} use?", agent.name);
        let options = std::iter::once(SAME).chain(levels.iter().map(|level| level.name()));
        let Some(index) = pick(core, &title, options.map(str::to_owned)).await? else {
            return Ok(());
        };
        let thinking = index.checked_sub(1).and_then(|index| levels.get(index));

        let choice = Choice {
            model: model.map(reference),
            thinking: thinking.copied(),
        };
        let settings = settings.with(agent.name, choice);
        core.set_config(serde_json::to_value(&settings)?).await?;
        self.chosen.set(settings);
        Ok(())
    }
}

/// The index of the option of `options` the user picks; `None` when they give up.
async fn pick(
    core: &CoreHandle,
    title: &str,
    options: impl IntoIterator<Item = String>,
) -> Result<Option<usize>, CommandError> {
    Ok(core.select(title, options, None).await?.answered())
}

/// The levels to offer for `model`: its own, or every level when it is the session's or names
/// none.
fn levels_of(model: Option<&AvailableModel>) -> &[ThinkingLevel] {
    match model {
        Some(offered) if !offered.model.thinking_levels.is_empty() => {
            &offered.model.thinking_levels
        }
        _ => &ThinkingLevel::ALL,
    }
}
