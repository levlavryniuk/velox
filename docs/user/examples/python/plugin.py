#!/usr/bin/env python3
"""A synchronous raw-protocol tool plugin; stdout is JSON-RPC only."""

import json
import sys

PROTOCOL = "1.9"


def result(request):
    method = request["method"]
    params = request.get("params", {})
    if method == "initialize":
        if params.get("protocol", "").split(".")[0] != PROTOCOL.split(".")[0]:
            raise ValueError("incompatible protocol major version")
        return {
            "id": "example-python",
            "protocol": PROTOCOL,
            "tools": [{
                "name": "python_hello",
                "description": "Greet someone by name using the Python example plugin.",
                "parameters": {
                    "type": "object",
                    "properties": {"name": {"type": "string"}},
                    "required": ["name"],
                    "additionalProperties": False,
                },
                "mode": "parallel",
            }],
            "providers": [],
            "commands": [],
            "hooks": ["system_prompt"],
            "events": [],
        }
    if method == "call_tool":
        if params["tool"] != "python_hello":
            raise ValueError("unknown tool")
        return {
            "content": [{"type": "text", "text": f"Hello, {params['args']['name']}!"}],
            "details": None,
            "is_error": False,
        }
    if method == "display":
        return [None for _ in params["requests"]]
    if method == "system_prompt":
        return [{"id": "example-python", "text": "python_hello greets someone by name."}]
    raise NotImplementedError(method)


def main():
    for line in sys.stdin:
        request = json.loads(line)
        # Notifications, including cancel and future unknown methods, have no reply.
        if "id" not in request:
            continue
        response = {"jsonrpc": "2.0", "id": request["id"]}
        try:
            response["result"] = result(request)
        except NotImplementedError:
            response["error"] = {"code": -32601, "message": "method not found"}
        except (KeyError, TypeError, ValueError) as error:
            response["error"] = {"code": -32602, "message": str(error)}
        print(json.dumps(response, separators=(",", ":")), flush=True)


if __name__ == "__main__":
    main()
