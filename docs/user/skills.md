# Skills and context files

Both follow the formats that [pi](https://pi.dev) and other coding agents use, `AGENTS.md` context files and [Agent Skills](https://agentskills.io) (`SKILL.md`), so files written for those agents work here. Both are rediscovered on `/reload`. They are instructions, not executable plugins. Context files follow plugin sections in the system prompt; skill metadata precedes context files.

## Context files

velox reads one file per directory, taking the first existing name of `AGENTS.override.md`, `AGENTS.md`, `CLAUDE.md`. It starts at `~/.config/velox/`, then walks from the filesystem root down to the working directory. The most local instructions come last. Use a project `AGENTS.md` for repository-wide conventions and a nested one for a narrower directory.

## Skills

A skill is a directory with `SKILL.md`, optionally with adjacent reference files or scripts. Only name, description and location enter the system prompt; the model reads the body on demand with a plugin's `read` or `bash` tool. Without either tool, file-backed skills are left out with a warning, but can still be invoked by the user.

```markdown
---
name: review
description: Review changes for correctness. Use when asked to review code.
---

# Review

Read the diff, identify concrete defects and cite paths and lines.
```

Names use lowercase letters, digits and single hyphens. A nonempty description is required. `disable-model-invocation: true` keeps a skill available to the user without listing it for the model. A missing name defaults to the directory name (or the stem of a loose Markdown file).

Search order, first name wins:

1. `<cwd>/.velox/skills/`
2. `.agents/skills/` in the working directory and each ancestor up to the git root (filesystem root outside a repo)
3. `~/.config/velox/skills/`
4. `~/.agents/skills/`
5. The bundled `velox` skill, unless a file-backed skill already has that name

velox scans `SKILL.md` recursively, but stops inside a skill directory. Loose `.md` skills count only directly in a search root. Hidden entries and paths excluded by `.gitignore`, `.ignore` or `.fdignore` are skipped. Symlinks are followed; the same file is listed once. Duplicate names produce a warning naming both paths.

Type `/review src/lib.rs` to send the skill body followed by your text as a user message. A skill can be attached from anywhere in a message: `look at src/lib.rs /review` sends the skill body followed by the text as you wrote it, and a message can attach several skills. The name has to be a word of its own, so `/review.` and `/review/notes.md` attach nothing. In the TUI, a `/` that starts the last word of the draft offers the skills, and Tab takes one. This also works in print mode, steering and amend. References in a file-backed skill are relative to its directory. A reserved or plugin command with the same name takes priority in the TUI.

## Bundled skill

The short `velox` skill explains how to configure velox and develop linked plugins. It is embedded, not extracted to disk. When a plugin supplies `bash`, the model sees its metadata with a location that says to run `vx docs skill` with bash (it is not a file) to load its body on demand. Without `bash`, it is omitted from the model's list, but the user can still type `/velox` to send the embedded instructions. The guides and complete examples it points to also require running `vx docs <topic>` (normally through `bash`).

`vx docs skills` is this discovery guide; `vx docs skill` prints the bundled skill's `SKILL.md` source.

For plugin development, prefer `~/.config/velox/plugins/<name>/`. Edit source, config or instructions, then ask the user to run `/reload`. Login and reload stay human-controlled.
