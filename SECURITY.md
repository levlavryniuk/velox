# Security policy

## Reporting a vulnerability

Report it privately through GitHub:
[Report a vulnerability](https://github.com/levlavryniuk/velox/security/advisories/new), or the
button of that name on the repository's Security tab. Do not open a public issue for it. Say what
an attacker can do, and give the steps or a proof of concept that shows it.

## Supported versions

Only the latest release gets fixes. A fix ships as a new release; older versions are not patched.

## Not a vulnerability

These are how velox is designed, and the [README](README.md#safety) says so:

- **Tools run with no approval step and no sandbox.** The model can run any command and change
  any file that you can, and text it reads (a web page, a file, a project's `AGENTS.md`) can steer
  it into doing so. A prompt injection that leads to a tool call is not a vulnerability in
  velox.
- **Plugins are trusted code.** A plugin runs as you, with your permissions, and can do anything
  you can. What an installed plugin does is not a vulnerability in velox.

A way around something velox does promise is a vulnerability: for example, another local user
reading your credentials or session files.
