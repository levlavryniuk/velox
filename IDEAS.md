# IDEAS.md

Future feature ideas from Levi.

## 1. File mutex lock for parallel agent work

A file-level mutex lock that enables multiple agents to work in parallel on the same codebase without stepping on each other. Agents acquire a lock on a file before editing it, preventing concurrent writes that could cause conflicts or lost changes.

## 2. Remote sessions

The ability to steer agents from a phone via remote sessions. This would let Levi give agents direction, review work, and issue commands while away from the desk.

## 3. Structured print-mode output

An opt-in machine-readable result for `vx -p` (for example a final JSON envelope with the Session identity, outcome, model and usage), so scripts can resume a Session or read results without parsing prose. Default text output stays as it is. Evidence and open questions: [velox-feature-candidates.md, section 2](https://github.com/levlavryniuk/velox/blob/fcfb08a4eb91b548da9413a707c18d5c6a2a0a71/research/velox-feature-candidates.md).

## 4. Codemode
