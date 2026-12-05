# Changelog

What changed in each release of velox and its plugin SDK (`velox-protocol`, `velox-plugin` and
`velox-sdk`, released together at the same version). A minor release may break a setup that
worked, and every such break has a **Breaking** line that says what to do. A patch release never
breaks one. This promise starts at 0.3.0, and earlier releases are not listed.

## 0.3.0

- **Breaking:** the plugin protocol is 7.0, and velox refuses a plugin that speaks 6.x. A user
  `Message` holds `content` blocks instead of `text`, so images can ride in it. A Rust plugin
  built against `velox-sdk` older than 0.2.15 speaks 6.x: set its `velox-sdk` dependency to
  `"0.3"` and build it again. A plugin that speaks the protocol directly sends
  `"protocol": "7.0"` and reads a user message's `content`; see `vx docs protocol`.
- The plugin SDK crates are released with every velox release, at the same version.
