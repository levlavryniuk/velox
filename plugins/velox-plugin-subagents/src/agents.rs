//! The agents a subagent can be: Rust data, each prompt a markdown file beside this one.

/// What every subagent is told before its own prompt: it works alone and only reads.
const PREAMBLE: &str = include_str!("agents/subagent.md");

/// One kind of subagent. Adding one is an entry in [`AGENTS`], its prompt file, and a line in
/// the tool's description.
pub(crate) struct Agent {
    /// What the model names it by in a call.
    pub(crate) name: &'static str,
    /// Its own instructions, after the preamble.
    prompt: &'static str,
    /// From which turn on asking for tools stops it and has it answer.
    pub(crate) max_turns: usize,
}

pub(crate) const AGENTS: [Agent; 2] = [
    Agent {
        name: "scout",
        prompt: include_str!("agents/scout.md"),
        max_turns: 50,
    },
    Agent {
        name: "reviewer",
        prompt: include_str!("agents/reviewer.md"),
        max_turns: 50,
    },
];

impl Agent {
    pub(crate) fn named(name: &str) -> Option<&'static Self> {
        AGENTS.iter().find(|agent| agent.name == name)
    }

    /// What is appended to the subagent's system prompt: the preamble, then its own prompt.
    pub(crate) fn system_prompt(&self) -> String {
        format!("{PREAMBLE}\n{}", self.prompt)
    }
}
