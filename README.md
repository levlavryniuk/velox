# velox

velox is a terminal coding agent written in Rust. A small headless Core runs the conversation; tools, providers, commands and hooks come from plugins, in Rust or any language that can speak the protocol. Inspired by [pi](https://pi.dev).

![velox in a terminal, mid-session](docs/screenshot.png)

## Start

You need:

- Linux or macOS.
- A current stable Rust, installed with [rustup](https://rustup.rs).
- Any modern terminal. Images in tool output need Ghostty, kitty or foot; under tmux, see the
  [terminal limits](docs/user/keybinds.md#terminal-limits).
- A provider: an Anthropic or OpenAI API key, a ChatGPT subscription, or an OpenAI-compatible
  endpoint.

Install the latest release and run it:

```sh
cargo install --locked --git https://github.com/levlavryniuk/velox --tag latest velox-agent
vx setup
vx
vx -p "Explain this project"
```

The setup wizard enables the base tools, offers a provider, logs you in, and picks a default model and a theme.
Later, `vx login` and `/login` add and log in to more providers, `vx models` lists what they
offer, `vx doctor` says what is wrong and how to fix it, `vx stats` sums up what the sessions of
a project cost, `vx update` installs the latest release, and `vx completions <shell>` sets up tab
completion.

## Safety

The agent acts on your machine with your permissions. Tools run with no approval step and no
sandbox: when the model calls `bash`, `edit` or `write`, the call runs at once, and nothing stops
a command you would not have typed yourself. Text the agent reads (a web page, a file, a
project's `AGENTS.md`) can steer what it does. Run velox where that is acceptable, such as a
checkout under version control or a container.

Plugins are trusted code. A plugin runs as you, with no sandbox, so install only plugins you
would run as a program of their own.

## Documentation

The user docs under [`docs/user/`](docs/user/) are on the web at
<https://velox.lavryniuk.com/docs/>, and also embedded in the binary, so they match the version
you run and work offline, without config or credentials:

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

## Stability

velox is 0.x. A minor release (0.3 to 0.4) may break a setup that worked: a plugin that has to
be rebuilt, a config key that is now rejected, a session file that no longer loads. A patch
release (0.3.0 to 0.3.1) never does. Every break is listed in the [CHANGELOG](CHANGELOG.md) with
what to do about it. The plugin SDK crates are released with velox, at the same version.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening an issue or a pull request.

## License

[MIT](LICENSE)
