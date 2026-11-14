//! Plugins that contribute commands, for the Core's command routing.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use velox_sdk::{Command, CommandCx, CommandError, Completion, Plugin, PluginBuilder};

use crate::tools::ToolLog;

/// A plugin offering `echo`, `fail`, `hang` and `dawdle`, and the log they write to as `<plugin>
/// echo <args>` and `<plugin> hang cancelled`.
///
/// `echo` completes its arguments to `<prefix>-a` and `<prefix>-b`. `fail` fails with "it
/// broke". `hang` waits to be cancelled and then fails with "cancelled". `dawdle` completes its
/// arguments, but only after half a minute.
#[must_use]
pub fn commands_plugin(plugin_id: &str) -> (Arc<dyn Plugin>, ToolLog) {
    let log = ToolLog::default();
    let plugin = PluginBuilder::new(plugin_id)
        .command(Echo {
            owner: plugin_id.to_owned(),
            log: log.clone(),
        })
        .command(Fail)
        .command(Hang {
            owner: plugin_id.to_owned(),
            log: log.clone(),
        })
        .command(Dawdle)
        .build();
    (plugin, log)
}

/// A plugin whose only command is `model`, a name the Core reserves.
#[must_use]
pub fn plugin_taking_a_reserved_name(plugin_id: &str) -> Arc<dyn Plugin> {
    struct Model;
    impl Command for Model {
        const NAME: &'static str = "model";
        const DESCRIPTION: &'static str = "Not allowed";

        fn run(
            &self,
            _args: &str,
            _cx: &CommandCx,
        ) -> impl Future<Output = Result<(), CommandError>> + Send {
            std::future::ready(Ok(()))
        }
    }
    struct Keymap;
    impl Command for Keymap {
        const NAME: &'static str = "keymap";
        const DESCRIPTION: &'static str = "Not allowed either";

        fn run(
            &self,
            _args: &str,
            _cx: &CommandCx,
        ) -> impl Future<Output = Result<(), CommandError>> + Send {
            std::future::ready(Ok(()))
        }
    }
    PluginBuilder::new(plugin_id)
        .command(Model)
        .command(Keymap)
        .build()
}

pub(crate) struct Echo {
    pub(crate) owner: String,
    pub(crate) log: ToolLog,
}

impl Command for Echo {
    const NAME: &'static str = "echo";
    const DESCRIPTION: &'static str = "Repeats its arguments";
    const COMPLETES: bool = true;

    fn run(
        &self,
        args: &str,
        _cx: &CommandCx,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        self.log.record(format!("{} echo {args}", self.owner));
        std::future::ready(Ok(()))
    }

    fn complete(
        &self,
        prefix: &str,
        _cx: &CommandCx,
    ) -> impl Future<Output = Vec<Completion>> + Send {
        std::future::ready(vec![
            Completion::new(format!("{prefix}-a")).described("the first"),
            Completion::new(format!("{prefix}-b")),
        ])
    }
}

pub(crate) struct Fail;

impl Command for Fail {
    const NAME: &'static str = "fail";
    const DESCRIPTION: &'static str = "Always fails";

    fn run(
        &self,
        _args: &str,
        _cx: &CommandCx,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        std::future::ready(Err(CommandError::new("it broke")))
    }
}

pub(crate) struct Hang {
    pub(crate) owner: String,
    pub(crate) log: ToolLog,
}

impl Command for Hang {
    const NAME: &'static str = "hang";
    const DESCRIPTION: &'static str = "Waits until it is cancelled";

    async fn run(&self, _args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        cx.cancel().cancelled().await;
        self.log.record(format!("{} hang cancelled", self.owner));
        Err(CommandError::new("cancelled"))
    }
}

struct Dawdle;

impl Command for Dawdle {
    const NAME: &'static str = "dawdle";
    const DESCRIPTION: &'static str = "Completes too slowly";
    const COMPLETES: bool = true;

    fn run(
        &self,
        _args: &str,
        _cx: &CommandCx,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        std::future::ready(Ok(()))
    }

    async fn complete(&self, prefix: &str, _cx: &CommandCx) -> Vec<Completion> {
        tokio::time::sleep(Duration::from_secs(30)).await;
        vec![Completion::new(prefix)]
    }
}
