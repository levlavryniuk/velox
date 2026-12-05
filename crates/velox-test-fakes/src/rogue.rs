//! A plugin that breaks the protocol on purpose, written by hand against the wire so it can say
//! what the SDK never would. Which way it misbehaves is the `mode` of its config.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use serde_json::{Value, json};
use velox_protocol::{
    ExecutionMode, Frame, Manifest, PROTOCOL_VERSION, RpcError, ToolDeclaration, method,
};

const ID: &str = "rogue";

/// The body of the rogue plugin binary. Modes:
///
/// - `old_protocol`: answers the handshake with protocol `5.0`.
/// - `garbage`: answers the handshake with a line that is not a message.
/// - `asks_core`: asks the Core for a method before answering the handshake, and gives up if
///   the Core does not say it has no such method.
/// - `crash_on_call`: completes the handshake, offers a tool `boom`, and exits with status 3
///   when it is called, saying so on stderr.
/// - `unknown_kind`: offers a tool `show` that asks a kind of dialog no velox has, `hologram`.
/// - anything else: completes the handshake and then does nothing.
#[must_use = "return the exit code from `main`"]
pub fn run_rogue_plugin() -> ExitCode {
    let mut wire = Wire::new();
    let Some(Frame::Request { id, method, params }) = wire.read() else {
        return ExitCode::FAILURE;
    };
    if method != method::INITIALIZE {
        return ExitCode::FAILURE;
    }
    let mode = params.pointer("/config/mode").and_then(Value::as_str);
    match mode.unwrap_or_default() {
        "old_protocol" => {
            wire.answer(id, &manifest("5.0", Vec::new()));
            wire.read_until_closed()
        }
        "garbage" => {
            wire.write_line("this is not a message");
            wire.read_until_closed()
        }
        "asks_core" => {
            let ask = Frame::Request {
                id: 1,
                method: "ui/select".to_owned(),
                params: Value::Null,
            };
            wire.write_line(&ask.to_line());
            match wire.read() {
                Some(Frame::Response {
                    outcome: Err(error),
                    ..
                }) if error.code == RpcError::METHOD_NOT_FOUND => {
                    wire.answer(id, &manifest(PROTOCOL_VERSION, Vec::new()));
                    wire.read_until_closed()
                }
                _ => ExitCode::FAILURE,
            }
        }
        "unknown_kind" => {
            let hologram = json!({
                "name": "show",
                "description": "Shows a hologram.",
                "parameters": { "type": "object" },
                "asks": ["hologram"],
            });
            let mut manifest = manifest_value(&manifest(PROTOCOL_VERSION, Vec::new()));
            if let Some(fields) = manifest.as_object_mut() {
                fields.insert("tools".to_owned(), json!([hologram]));
            }
            wire.answer_with(id, manifest);
            wire.read_until_closed()
        }
        "crash_on_call" => {
            wire.answer(id, &manifest(PROTOCOL_VERSION, vec![boom()]));
            wire.read();
            // The process is about to exit; there is nowhere to report a failed write.
            writeln!(std::io::stderr(), "rogue: giving up").ok();
            ExitCode::from(3)
        }
        _ => {
            wire.answer(id, &manifest(PROTOCOL_VERSION, Vec::new()));
            wire.read_until_closed()
        }
    }
}

fn manifest(protocol: &str, tools: Vec<ToolDeclaration>) -> Manifest {
    Manifest {
        id: ID.to_owned(),
        protocol: protocol.to_owned(),
        providers: Vec::new(),
        tools,
        commands: Vec::new(),
        hooks: Vec::new(),
        events: Vec::new(),
        config_schema: None,
    }
}

fn manifest_value(manifest: &Manifest) -> Value {
    serde_json::to_value(manifest).unwrap_or(Value::Null)
}

fn boom() -> ToolDeclaration {
    ToolDeclaration {
        name: "boom".to_owned(),
        description: "Takes the plugin down.".to_owned(),
        parameters: json!({ "type": "object" }),
        mode: ExecutionMode::Parallel,
        asks: Vec::new(),
    }
}

struct Wire {
    input: std::io::StdinLock<'static>,
    output: std::io::Stdout,
}

impl Wire {
    fn new() -> Self {
        Self {
            input: std::io::stdin().lock(),
            output: std::io::stdout(),
        }
    }

    fn read(&mut self) -> Option<Frame> {
        let mut line = String::new();
        self.input.read_line(&mut line).ok()?;
        Frame::parse(&line).ok()
    }

    fn write_line(&mut self, line: &str) {
        let mut output = self.output.lock();
        // A Core that has gone away has nothing left to be told.
        writeln!(output, "{line}").ok();
        output.flush().ok();
    }

    fn answer(&mut self, id: u64, manifest: &Manifest) {
        self.answer_with(id, manifest_value(manifest));
    }

    fn answer_with(&mut self, id: u64, result: Value) {
        self.write_line(
            &Frame::Response {
                id,
                outcome: Ok(result),
            }
            .to_line(),
        );
    }

    fn read_until_closed(&mut self) -> ExitCode {
        while self.read().is_some() {}
        ExitCode::SUCCESS
    }
}
