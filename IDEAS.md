# IDEAS.md

Future feature ideas from Levi.

## 2. Remote sessions

The ability to steer agents from a phone via remote sessions. This would let Levi give agents direction, review work, and issue commands while away from the desk.

## 3. Structured print-mode output

An opt-in machine-readable result for `vx -p` (for example a final JSON envelope with the Session identity, outcome, model and usage), so scripts can resume a Session or read results without parsing prose. Default text output stays as it is. Evidence and open questions: [velox-feature-candidates.md, section 2](research/velox-feature-candidates.md).

## 4. Codemode

## 5. Image pasting

## 6. Repo map

A `repo_map` tool the model calls for a quick outline of the codebase: the definitions (types, functions, signatures) in each file, bodies left out, so it can find the right files without a chain of grep and `read` calls. Aider's signature feature. On demand rather than added to every request, so it costs nothing unless used. First version covers Rust and TypeScript, parsed with tree-sitter. Open questions: how to rank files to fit a token budget (Aider ranks by which symbols reference which; a simple start is files touched this session first), and caching so only changed files are re-parsed. Sources: [Aider's repo map](https://aider.chat/docs/repomap.html), [research/agent-signature-features.md](research/agent-signature-features.md).

## 7. Sandboxed shell

Run the `bash` tool's commands inside an OS sandbox (Seatbelt on macOS, bubblewrap on Linux), so the agent can work unattended without approval prompts. Codex CLI's draw: users switch because it finishes tasks where other agents stall asking permission. Only the model's shell commands are confined; plugins stay trusted code, as `README.md` says. Open questions: the default scope (writes limited to the project directory, network off or on), how a command asks for more than that, and what to do where bubblewrap is missing. Sources: [Codex sandboxing](https://developers.openai.com/codex/concepts/sandboxing), [research/agent-signature-features.md](research/agent-signature-features.md).

## 8. Handoff

A `/handoff` Command for the moment a Session has grown too long: the model writes a brief of the Session for another model (the goal, the decisions made, the files touched, what is left), and velox opens a new Session with that brief in the Draft, to edit and send. It replaces asking for the brief by hand and pasting it. The brief can be an ordinary Run in the old Session, so it needs no new protocol call and none of the shelved compaction design; a Session stays linear. A key comes for free: `run_command` already binds any Command. Open questions: whether the brief is written by the Working selection or a model the user names, and whether the new Session opens at once or waits for a confirm.

## 9. Shell commands from the Draft

A Draft that starts with `!` runs as a shell command for the user, and its output lands in the Context, so `!just test` followed by "fix this" needs no pasting. Pi has it. Open questions: whether the output goes to the model at once or waits for the next message, and how it is capped.

## 10. Generated Session titles

A Session gets a short title written by a model, in place of the first line of its first user message that `/resume` and `vx -r` show today. That line is the same for every Session that starts with the same skill, so those Sessions cannot be told apart. The user picks the model that writes titles, such as a small cheap one. Open questions: when the title is written (after the first Run, or again as the Session moves on), where it is stored, and what shows before it exists or when no title model is set.

## Bugs

Image is not being rendered despite being run in Ghostty
