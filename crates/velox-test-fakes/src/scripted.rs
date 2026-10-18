//! The fake provider plugin for the subprocess transport: scripted, because a process cannot be
//! driven from the test. It also offers tools that report progress, wait for cancellation, and
//! crash, for the protocol suite.

use std::collections::VecDeque;
use std::future::Future;
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    EventSink, Model, PluginBuilder, PluginError, Provider, ProviderCx, ProviderError,
    ProviderErrorKind, ProviderEvent, Request,
};

use crate::provider::{ID, fake_model};
use crate::tools::{Chatty, Crash, Echo, Panic, Wait};

/// The plugin's `[plugin.config]`: what each successive request to the provider does.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Script {
    #[serde(default)]
    turns: Vec<Turn>,
}

/// What the provider does with one request.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Turn {
    /// Streams these events and finishes.
    Events(Vec<ProviderEvent>),
    /// Fails with this error.
    Error(ProviderError),
    /// Streams nothing until the request is cancelled.
    Hang,
}

struct Scripted {
    turns: Mutex<VecDeque<Turn>>,
}

impl Scripted {
    fn next_turn(&self) -> Option<Turn> {
        self.turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }
}

impl Provider for Scripted {
    fn id(&self) -> &str {
        ID
    }

    fn models(
        &self,
        _cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        std::future::ready(Ok(vec![fake_model()]))
    }

    async fn stream(
        &self,
        _request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        match self.next_turn() {
            Some(Turn::Events(events)) => {
                for event in events {
                    sink.push(event);
                }
                Ok(())
            }
            Some(Turn::Error(error)) => Err(error),
            Some(Turn::Hang) => {
                cx.cancel().cancelled().await;
                Err(ProviderError::new(
                    ProviderErrorKind::Cancelled,
                    "cancelled",
                ))
            }
            None => Err(ProviderError::new(
                ProviderErrorKind::Other,
                "the script has no more turns",
            )),
        }
    }
}

/// The body of the fake plugin binary: plugin `fake` with provider `fake` playing the `turns` of
/// its config, the tools `echo`, `chatty`, `wait`, `crash` and `panic`, and a prompt section.
#[must_use]
pub fn run_fake_plugin() -> ExitCode {
    velox_sdk::run(
        PluginBuilder::<Script>::with_config(ID)
            .providers(|script| {
                Ok::<_, PluginError>(vec![Scripted {
                    turns: Mutex::new(script.turns.iter().cloned().collect()),
                }])
            })
            .tool(Echo)
            .tool(Chatty)
            .tool(Wait)
            .tool(Crash)
            .tool(Panic)
            .prompt_section(ID, "The fake plugin speaks over a pipe."),
    )
}
