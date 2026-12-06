//! The plugins this binary can load: the first-party ones compiled in, and the directory the
//! third-party ones are installed in.

use std::path::PathBuf;
use std::time::Duration;

use velox_engine::{Config, Endpoint, HostDirs, Preset, PresetKind, Registry};

/// The providers velox offers to set up, in the order they are listed: the setup wizard, `velox
/// login` and `/login` all choose among these.
pub(crate) const PRESETS: [Preset; 5] = [
    Preset {
        plugin: velox_plugin_anthropic::ID,
        label: "Anthropic (Claude)",
        kind: PresetKind::Plugin,
    },
    Preset {
        plugin: velox_plugin_openai::ID,
        label: "OpenAI (API key or ChatGPT subscription)",
        kind: PresetKind::Plugin,
    },
    Preset {
        plugin: velox_plugin_openai_compat::ID,
        label: "OpenRouter (API key)",
        kind: PresetKind::Endpoint(Endpoint {
            id: "openrouter",
            base_url: "https://openrouter.ai/api/v1",
            requires_api_key: true,
        }),
    },
    Preset {
        plugin: velox_plugin_openai_compat::ID,
        label: "Ollama (local)",
        kind: PresetKind::Endpoint(Endpoint {
            id: "ollama",
            base_url: "http://localhost:11434/v1",
            requires_api_key: false,
        }),
    },
    Preset {
        plugin: velox_plugin_openai_compat::ID,
        label: "Other OpenAI-compatible endpoint (vLLM, LM Studio, ...)",
        kind: PresetKind::Custom,
    },
];

/// The base plugins, which the setup wizard enables without asking.
pub(crate) const BASE_PLUGINS: [&str; 2] = [velox_plugin_files::ID, velox_plugin_shell::ID];

/// An Extra the setup wizard offers, off until the user turns it on.
pub(crate) struct Extra {
    pub(crate) id: &'static str,
    /// The question that offers it.
    pub(crate) question: &'static str,
    /// What it does, said before the question.
    pub(crate) note: &'static str,
}

/// The Extras, in the order the setup wizard offers them.
pub(crate) const EXTRAS: [Extra; 5] = [
    Extra {
        id: velox_plugin_peers::ID,
        question: "Peer change notices (Extra)",
        note: "The peers Extra tells the agent when files it has read change in another session \
               or outside velox.",
    },
    Extra {
        id: velox_plugin_web::ID,
        question: "Web access (Extra)",
        // Generic on purpose: which services they are is in the config docs, not here.
        note: "The web Extra lets the agent search the web and read web pages. Search queries \
               and page URLs go to free third-party web services.",
    },
    Extra {
        id: velox_plugin_questionnaire::ID,
        question: "Questionnaires (Extra)",
        note: "The questionnaire Extra lets the agent put a few multiple-choice questions to you \
               in one dialog when a decision is yours to make.",
    },
    Extra {
        id: velox_plugin_subagents::ID,
        question: "Subagents (Extra)",
        note: "The subagents Extra lets the agent hand a search or a review to a scout or a \
               reviewer: another velox with its own context, which spends on your model too.",
    },
    Extra {
        id: velox_plugin_approval::ID,
        question: "Approvals (Extra)",
        note: "The approval Extra asks you before the agent runs a shell command or uses a \
               file outside the project. Without it, every tool call runs unasked.",
    },
];

/// Whether `id` is a base plugin or an Extra: a first-party plugin that needs no setup beyond an
/// entry in the config.
pub(crate) fn is_base_or_extra(id: &str) -> bool {
    BASE_PLUGINS.contains(&id) || EXTRAS.iter().any(|extra| extra.id == id)
}

/// Every first-party plugin, by the id its `[[plugin]]` entry uses, and where `config` and the
/// host say third-party plugins are installed.
pub(crate) fn registry(config: &Config) -> Registry {
    let registry = Registry::new()
        .with(velox_plugin_files::ID, velox_plugin_files::plugin())
        .with(velox_plugin_shell::ID, velox_plugin_shell::plugin())
        .with(velox_plugin_peers::ID, velox_plugin_peers::plugin())
        .with(velox_plugin_web::ID, velox_plugin_web::plugin())
        .with(
            velox_plugin_questionnaire::ID,
            velox_plugin_questionnaire::plugin(),
        )
        .with(
            velox_plugin_subagents::ID,
            velox_plugin_subagents::plugin(vx_binary(), SUBAGENT_WATCHDOG),
        )
        .with(velox_plugin_approval::ID, velox_plugin_approval::plugin())
        .with(velox_plugin_anthropic::ID, velox_plugin_anthropic::plugin())
        .with(velox_plugin_openai::ID, velox_plugin_openai::plugin())
        .with(
            velox_plugin_openai_compat::ID,
            velox_plugin_openai_compat::plugin(),
        );
    match config.plugins_dir(&HostDirs::from_process()) {
        Some(dir) => registry.installed_in(dir),
        None => registry,
    }
}

/// How long a subagent may add nothing to its conversation before it is started again.
const SUBAGENT_WATCHDOG: Duration = Duration::from_mins(10);

/// The velox a subagent runs as: this binary, or `vx` on the `PATH` once `vx update` has replaced
/// it (Linux then names the running one `… (deleted)`).
fn vx_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .filter(|path| path.exists())
        .unwrap_or_else(|| "vx".into())
}
