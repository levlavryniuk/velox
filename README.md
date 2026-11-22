# velox

A pi-inspired coding agent in Rust: a small headless Core, everything else is a plugin.

Vocabulary: [CONTEXT.md](CONTEXT.md). Agent rules: [AGENTS.md](AGENTS.md).

## Start

After a release is tagged, install it:

```sh
cargo install --git https://github.com/levlavryniuk/velox --tag latest velox-agent
vx setup
vx
vx -p "Explain this project"
```

The setup wizard enables the base tools, offers a provider, logs you in, and picks a default model and a theme.
Later, `vx login` and `/login` add and log in to more providers, `vx models` lists what they
offer, `vx doctor` says what is wrong and how to fix it, and `vx completions <shell>` sets up
tab completion.
Linux and macOS are supported. Plugins are trusted code, not sandboxed.

## Documentation

The user docs under [`docs/user/`](docs/user/) are also embedded in the binary, so they match the
version you run and work offline, without config or credentials:

```sh
vx docs list
vx docs config
vx docs examples/rust-tool
```

- [User guide](docs/user/README.md): print mode, interactive commands and sessions
- [Config reference](docs/user/config.md): locations, plugins and OpenAI-compatible endpoints
- [Keybindings](docs/user/keybinds.md): rebinding keys, the defaults and terminal limits
- [Theme](docs/user/theme.md): the TUI's colours and how to override them
- [Providers and credentials](docs/user/providers.md): Anthropic, OpenAI and compatible services
- [Skills and context files](docs/user/skills.md)
- [Rust plugin SDK guide](docs/user/sdk.md)
- [Plugin protocol](docs/user/protocol.md) and [JSON Schema](docs/user/schema.json)
- Examples: [Rust tool](docs/user/examples/rust-tool/), [Rust hook](docs/user/examples/rust-hook/),
  [Rust provider](docs/user/examples/rust-provider/), [Python raw protocol](docs/user/examples/python/)

The bundled `velox` skill points the agent to these docs. `vx plugin new <name>` creates and
links a Rust plugin under `~/.config/velox/plugins/`; edit it and ask the user to run `/reload`.

## Develop

```sh
just ci                      # fmt, clippy, unused dependencies, layering, rustdoc
just test                    # cargo nextest, then the documentation examples
just protocol-schema         # regenerate docs/user/schema.json after wire-type changes
```
