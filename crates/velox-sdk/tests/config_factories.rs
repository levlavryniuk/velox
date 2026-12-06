//! What a plugin makes of its config, through the wire `Plugin` trait.

#![cfg(test)]

use std::future::Future;
use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{
    Cancel, Command, CommandCx, CommandError, InitializeParams, PROTOCOL_VERSION, Plugin,
    PluginBuilder, PluginError, Tool, ToolCx, ToolError, ToolOutput, ToolResult,
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Config {
    greeting: String,
    #[serde(default)]
    with_command: bool,
}

#[derive(JsonSchema, Deserialize)]
struct NoArgs {}

/// Answers with the greeting its config gave it.
struct Greet {
    greeting: String,
}

impl Tool for Greet {
    const NAME: &'static str = "greet";
    const DESCRIPTION: &'static str = "Greets.";
    type Args = NoArgs;

    fn call(
        &self,
        _: NoArgs,
        _: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text(self.greeting.clone())))
    }
}

/// Always says the same thing, whatever the config.
struct Fixed;

impl Tool for Fixed {
    const NAME: &'static str = "fixed";
    const DESCRIPTION: &'static str = "Fixed.";
    type Args = NoArgs;

    fn call(
        &self,
        _: NoArgs,
        _: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text("fixed")))
    }
}

/// Shares the name of [`Greet`].
struct AlsoGreet;

impl Tool for AlsoGreet {
    const NAME: &'static str = "greet";
    const DESCRIPTION: &'static str = "Greets too.";
    type Args = NoArgs;

    fn call(
        &self,
        _: NoArgs,
        _: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text("too")))
    }
}

struct Wave;

impl Command for Wave {
    const NAME: &'static str = "wave";
    const DESCRIPTION: &'static str = "Waves.";

    fn run(&self, _: &str, _: &CommandCx) -> impl Future<Output = Result<(), CommandError>> + Send {
        std::future::ready(Ok(()))
    }
}

/// A fixed command named like [`Wave`].
struct FixedWave;

impl Command for FixedWave {
    const NAME: &'static str = "wave";
    const DESCRIPTION: &'static str = "Waves, always.";

    fn run(&self, _: &str, _: &CommandCx) -> impl Future<Output = Result<(), CommandError>> + Send {
        std::future::ready(Ok(()))
    }
}

fn greeter() -> PluginBuilder<Config> {
    PluginBuilder::<Config>::with_config("greeter")
        .tools(|config| {
            Ok(vec![Greet {
                greeting: config.greeting.clone(),
            }])
        })
        .tool(Fixed)
}

async fn initialize(plugin: &Arc<dyn Plugin>, config: Value) -> Result<Vec<String>, PluginError> {
    let manifest = plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config,
        })
        .await?;
    let tools = manifest.tools.into_iter().map(|tool| tool.name);
    let commands = manifest.commands.into_iter().map(|command| command.name);
    Ok(tools.chain(commands).collect())
}

async fn call(plugin: &Arc<dyn Plugin>, tool: &str) -> ToolResult {
    let cx = ToolCx::new(Cancel::new(), |_| {});
    plugin.call_tool(tool, json!({}), &cx).await
}

#[tokio::test]
async fn a_tool_factory_sees_the_parsed_config() {
    let plugin = greeter().build();
    initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap();
    assert_eq!(call(&plugin, "greet").await.text(), "hello");
}

#[tokio::test]
async fn a_fixed_tool_still_works_beside_a_factory_tool() {
    let plugin = greeter().build();
    let declared = initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap();
    assert_eq!(declared, ["greet", "fixed"]);
    assert_eq!(call(&plugin, "fixed").await.text(), "fixed");
}

#[tokio::test]
async fn initializing_again_with_other_config_rebuilds_the_tool() {
    let plugin = greeter().build();
    initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap();
    initialize(&plugin, json!({"greeting": "bonjour"}))
        .await
        .unwrap();
    assert_eq!(call(&plugin, "greet").await.text(), "bonjour");
}

#[tokio::test]
async fn a_failed_reinitialize_keeps_the_tools_of_the_last_good_handshake() {
    let plugin = greeter().build();
    initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap();
    assert!(initialize(&plugin, json!({"typo": 1})).await.is_err());
    assert_eq!(call(&plugin, "greet").await.text(), "hello");
}

#[tokio::test]
async fn a_factory_can_decline_to_make_a_tool() {
    let plugin = PluginBuilder::<Config>::with_config("greeter")
        .tools(|config| {
            Ok(if config.greeting.is_empty() {
                Vec::new()
            } else {
                vec![Greet {
                    greeting: config.greeting.clone(),
                }]
            })
        })
        .build();
    let declared = initialize(&plugin, json!({"greeting": ""})).await.unwrap();
    assert_eq!(declared, Vec::<String>::new());
    let result = call(&plugin, "greet").await;
    assert!(result.is_error);
    assert!(result.text().contains("has no tool `greet`"));
}

#[tokio::test]
async fn a_factory_error_fails_the_handshake() {
    let plugin = PluginBuilder::<Config>::with_config("greeter")
        .tools::<Greet>(|_| Err(PluginError::new("no tools today")))
        .build();
    let error = initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap_err();
    assert_eq!(error.message, "no tools today");
}

#[tokio::test]
async fn a_name_shared_by_a_fixed_and_a_factory_tool_fails_the_handshake() {
    for plugin in [
        greeter().tool(AlsoGreet).build(),
        PluginBuilder::<Config>::with_config("greeter")
            .tool(AlsoGreet)
            .tools(|_| {
                Ok(vec![Greet {
                    greeting: String::new(),
                }])
            })
            .build(),
    ] {
        let error = initialize(&plugin, json!({"greeting": "hello"}))
            .await
            .unwrap_err();
        assert_eq!(error.message, "duplicate tool id `greet`");
    }
}

#[tokio::test]
async fn a_command_factory_follows_the_config_at_every_handshake() {
    let plugin = PluginBuilder::<Config>::with_config("greeter")
        .commands(|config| {
            Ok(if config.with_command {
                vec![Wave]
            } else {
                vec![]
            })
        })
        .build();
    let with = initialize(&plugin, json!({"greeting": "", "with_command": true}))
        .await
        .unwrap();
    assert_eq!(with, ["wave"]);
    let without = initialize(&plugin, json!({"greeting": ""})).await.unwrap();
    assert_eq!(without, Vec::<String>::new());
}

#[tokio::test]
async fn a_name_shared_by_a_fixed_and_a_factory_command_fails_the_handshake() {
    let plugin = PluginBuilder::<Config>::with_config("greeter")
        .command(FixedWave)
        .commands(|_| Ok(vec![Wave]))
        .build();
    let error = initialize(&plugin, json!({"greeting": ""}))
        .await
        .unwrap_err();
    assert_eq!(error.message, "duplicate command id `wave`");
}

#[tokio::test]
async fn on_config_sees_the_config_of_every_handshake_and_its_error_fails_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let plugin = PluginBuilder::<Config>::with_config("greeter")
        .on_config(move |config| {
            log.lock().unwrap().push(config.greeting.clone());
            if config.greeting.is_empty() {
                return Err(PluginError::new("say something"));
            }
            Ok(())
        })
        .build();

    initialize(&plugin, json!({"greeting": "hello"}))
        .await
        .unwrap();
    initialize(&plugin, json!({"greeting": "bonjour"}))
        .await
        .unwrap();
    let error = initialize(&plugin, json!({"greeting": ""}))
        .await
        .unwrap_err();

    assert_eq!(error.message, "say something");
    assert_eq!(*seen.lock().unwrap(), ["hello", "bonjour", ""]);
}
