---
name: velox
description: Configure velox and develop its plugins. Use when editing velox config, adding tools or providers, or working on linked plugins.
---

# Working on velox

- Run `velox docs list` for documentation matching the running binary, then `velox docs <topic>`. Start with `config` for configuration, `sdk` for Rust plugins, or `protocol` for other languages. `examples/rust-tool`, `examples/rust-hook`, `examples/rust-provider` and `examples/python` print complete source files.
- Prefer `~/.config/velox/plugins/<name>/` for plugin source. `velox plugin new <name>` creates and links a Rust plugin there; `velox plugin add --path <absolute-path>` links an existing crate. Use `velox plugin add --command <program> <absolute-script-path>` for another language.
- Edit the linked source, config, skills or context files, then ask the user to run `/reload`. A linked Rust plugin rebuilds incrementally; a failed reload keeps the previous working plugins. Do not trigger `/reload` yourself.
- Login is a human act: ask the user to run `/login` (or `velox login <provider>`). `velox doctor` says what is wrong with the setup and `velox models` what can be used. Do not read credentials, automate OAuth, or put credentials in config or plugin source.
- Installing a plugin means trusting its code. Explain what will run before asking the user to reload it.
