# Python raw-protocol plugin

A dependency-free Python 3 plugin with one tool, `python_hello`, and a system-prompt hook. Save `plugin.py` below, preferably under `~/.config/velox/plugins/example-python/`, then register its absolute path:

```sh
vx plugin add --command python3 /absolute/path/to/plugin.py
```

Its plugin id is `example-python`. Ask the user to run `/reload`, then ask the model to greet someone using `python_hello`. Only protocol messages go to stdout; log to stderr.

This synchronous example handles short calls only: it cannot receive cancellation until its handler returns. For long-running tools, providers or Core calls, multiplex stdin and work, track request ids in both directions, and honor `cancel` while work runs. Notifications must never receive replies; unknown request methods get `-32601`. See `vx docs protocol` and `vx docs schema` for the complete contract.

The workspace tests exercise the actual Python process through velox's subprocess adapter, including the handshake and a tool call.
