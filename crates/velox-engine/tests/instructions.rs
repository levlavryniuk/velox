//! Skills and context files: found around the working directory and the home directory, listed
//! in the system prompt after the plugin sections, with a warning when nothing can read them.

#![cfg(test)]

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use velox_engine::{CommandKind, Config, Core, Environment, Registry, Session};
use velox_protocol::Message;
use velox_test_fakes::{
    FakeProviderHandle, bash_plugin, collect, environment, fake_plugin, no_credentials,
    prompt_plugin, read_plugin,
};

/// A home directory and a project (a git repo) in a tempdir, with the working directory two
/// levels below the project root.
struct Tree {
    dir: TempDir,
}

impl Tree {
    fn new() -> Self {
        let tree = Self {
            dir: TempDir::new().unwrap(),
        };
        tree.write("project/.git/HEAD", "");
        fs::create_dir_all(tree.cwd()).unwrap();
        tree
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn cwd(&self) -> PathBuf {
        self.project().join("crates/app")
    }

    /// Creates `relative` under the tempdir, with `content`.
    fn write(&self, relative: &str, content: &str) {
        let path = self.dir.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Writes a skill with the given frontmatter name and description to `relative`.
    fn skill(&self, relative: &str, name: &str, description: &str) {
        self.write(
            relative,
            &format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n"),
        );
    }

    fn path(&self, relative: &str) -> String {
        self.dir.path().join(relative).display().to_string()
    }

    fn environment(&self) -> Environment {
        Environment {
            cwd: self.cwd(),
            home: Some(self.home()),
            ..environment()
        }
    }
}

/// Which file-reading tools the plugins offer.
#[derive(Clone, Copy)]
enum Tools {
    Read,
    Bash,
    Both,
    Neither,
}

/// What the model was told, and what the user was warned of.
struct Started {
    system: String,
    warnings: Vec<String>,
}

/// Starts a Core on `tree` with a plugin section `SECTION` and the given file-reading tools, and
/// returns the system prompt of its first run.
async fn start(tree: &Tree, tools: Tools) -> Started {
    let (fake, mut provider): (_, FakeProviderHandle) = fake_plugin();
    let mut registry = Registry::new()
        .with("fake", fake)
        .with("section", prompt_plugin("section", "SECTION"));
    let mut ids = vec!["section"];
    let tool_plugins = match tools {
        Tools::Read => vec![("reader", read_plugin("reader"))],
        Tools::Bash => vec![("shell", bash_plugin("shell"))],
        Tools::Both => vec![
            ("shell", bash_plugin("shell")),
            ("reader", read_plugin("reader")),
        ],
        Tools::Neither => vec![],
    };
    for (id, plugin) in tool_plugins {
        registry = registry.with(id, plugin);
        ids.push(id);
    }
    let core = Core::start(
        config(tree, &ids),
        registry,
        tree.environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .unwrap();
    let warnings = core.warnings().to_vec();
    let events = core.submit("hi").unwrap();
    let pending = provider.next_request().await.unwrap();
    let system = pending.request().system.clone();
    pending.finish();
    collect(events).await;
    Started { system, warnings }
}

/// A config selecting the fake model and loading `fake` and then `plugin_ids`.
fn config(tree: &Tree, plugin_ids: &[&str]) -> Config {
    let mut source = String::from("model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n");
    for id in plugin_ids {
        writeln!(source, "[[plugin]]\nid = \"{id}\"").unwrap();
    }
    let path = tree.dir.path().join("config.toml");
    fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

/// The names in the `<available_skills>` block, in order.
fn skill_names(system: &str) -> Vec<&str> {
    system
        .lines()
        .filter_map(|line| line.trim().strip_prefix("<name>")?.strip_suffix("</name>"))
        .collect()
}

/// The paths of the `<project_instructions>` blocks, in order.
fn context_paths(system: &str) -> Vec<&str> {
    system
        .lines()
        .filter_map(|line| {
            line.strip_prefix("<project_instructions path=\"")?
                .strip_suffix("\">")
        })
        .collect()
}

#[tokio::test]
async fn the_bundled_skill_is_offered_lazily_without_installing_any_files() {
    let tree = Tree::new();

    let started = start(&tree, Tools::Both).await;

    assert!(
        started.system.contains("\n\nSECTION\n\n"),
        "{}",
        started.system
    );
    assert_eq!(skill_names(&started.system), ["velox"]);
    assert!(
        started.system.contains("is not a file: do not read it"),
        "{}",
        started.system
    );
    assert!(
        started
            .system
            .contains("<location>run `vx docs skill` with bash; this is not a file</location>"),
        "{}",
        started.system
    );
    assert!(
        !started
            .system
            .contains("Do not trigger `/reload` yourself."),
        "the skill body must load on demand"
    );
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn the_model_needs_bash_to_load_the_bundled_skill_but_the_user_does_not() {
    let tree = Tree::new();
    for tools in [Tools::Read, Tools::Neither] {
        let started = start(&tree, tools).await;
        assert!(
            skill_names(&started.system).is_empty(),
            "{}",
            started.system
        );
        assert!(started.warnings.is_empty(), "{:?}", started.warnings);
        assert!(
            started.system.ends_with("\n\nSECTION"),
            "{}",
            started.system
        );
    }
    let started = start(&tree, Tools::Bash).await;
    assert_eq!(skill_names(&started.system), ["velox"]);
    assert!(
        started
            .system
            .contains("run the command it names with bash"),
        "{}",
        started.system
    );
}

#[tokio::test]
async fn skills_and_context_files_follow_the_plugin_sections_in_that_order() {
    let tree = Tree::new();
    tree.skill(
        "project/.agents/skills/review/SKILL.md",
        "review",
        "Reviews code.",
    );
    tree.write("project/AGENTS.md", "Be kind.");

    let started = start(&tree, Tools::Read).await;

    let expected = format!(
        "\n\nSECTION\n\n\
         The following skills provide specialized instructions for specific tasks.\n\
         Use the read tool to load a skill's file when the task matches its description.\n\
         When a skill file references a relative path, resolve it against the skill directory \
         (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands.\n\
         \n\
         <available_skills>\n  \
         <skill>\n    \
         <name>review</name>\n    \
         <description>Reviews code.</description>\n    \
         <location>{}</location>\n  \
         </skill>\n\
         </available_skills>\n\n\
         Project-specific instructions and guidelines:\n\n\
         <project_instructions path=\"{}\">\nBe kind.\n</project_instructions>",
        tree.path("project/.agents/skills/review/SKILL.md"),
        tree.path("project/AGENTS.md"),
    );
    let (_, after_base) = started
        .system
        .split_once("Current date: 2026-10-17")
        .unwrap();
    assert_eq!(after_base, expected);
}

#[tokio::test]
async fn skill_roots_rank_project_velox_then_agents_then_global_then_home_agents() {
    let tree = Tree::new();
    tree.skill(
        "project/crates/app/.velox/skills/dup/SKILL.md",
        "dup",
        "from velox",
    );
    tree.skill("project/.agents/skills/dup/SKILL.md", "dup", "from agents");
    tree.skill(
        "home/.config/velox/skills/dup/SKILL.md",
        "dup",
        "from global",
    );
    tree.skill(
        "home/.agents/skills/dup/SKILL.md",
        "dup",
        "from home agents",
    );
    tree.skill("home/.agents/skills/only-home/SKILL.md", "only-home", "x");
    tree.skill(
        "home/.config/velox/skills/only-global/SKILL.md",
        "only-global",
        "x",
    );
    tree.skill(
        "project/crates/.agents/skills/only-crates/SKILL.md",
        "only-crates",
        "x",
    );
    tree.skill(
        "project/.agents/skills/only-root/SKILL.md",
        "only-root",
        "x",
    );

    let started = start(&tree, Tools::Read).await;

    assert_eq!(
        skill_names(&started.system),
        [
            "dup",
            "only-crates",
            "only-root",
            "only-global",
            "only-home"
        ]
    );
    assert!(
        started
            .system
            .contains("<description>from velox</description>")
    );
    assert_eq!(
        started.warnings,
        [
            format!(
                "skill `dup` at {} ignored: {} already provides it",
                tree.path("project/.agents/skills/dup/SKILL.md"),
                tree.path("project/crates/app/.velox/skills/dup/SKILL.md"),
            ),
            format!(
                "skill `dup` at {} ignored: {} already provides it",
                tree.path("home/.config/velox/skills/dup/SKILL.md"),
                tree.path("project/crates/app/.velox/skills/dup/SKILL.md"),
            ),
            format!(
                "skill `dup` at {} ignored: {} already provides it",
                tree.path("home/.agents/skills/dup/SKILL.md"),
                tree.path("project/crates/app/.velox/skills/dup/SKILL.md"),
            ),
        ]
    );
}

#[tokio::test]
async fn the_agents_walk_stops_at_the_git_root() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/inside/SKILL.md", "inside", "x");
    tree.skill(".agents/skills/outside/SKILL.md", "outside", "x");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["inside"]);
}

#[tokio::test]
async fn a_skill_directory_is_not_searched_further_but_other_directories_are() {
    let tree = Tree::new();
    let skills = "project/.agents/skills";
    tree.skill(&format!("{skills}/outer/SKILL.md"), "outer", "x");
    tree.skill(&format!("{skills}/outer/inner/SKILL.md"), "inner", "x");
    tree.skill(&format!("{skills}/group/nested/SKILL.md"), "nested", "x");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["nested", "outer"]);
}

#[tokio::test]
async fn loose_markdown_files_count_only_directly_in_a_root_and_only_with_a_description() {
    let tree = Tree::new();
    let skills = "project/.agents/skills";
    tree.write(
        &format!("{skills}/quick.md"),
        "---\ndescription: A loose one.\n---\n",
    );
    tree.write(&format!("{skills}/notes.md"), "just notes\n");
    tree.write(
        &format!("{skills}/group/deep.md"),
        "---\ndescription: Too deep.\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["quick"]);
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn hidden_entries_and_ignored_paths_are_skipped() {
    let tree = Tree::new();
    let skills = "project/.agents/skills";
    tree.skill(&format!("{skills}/kept/SKILL.md"), "kept", "x");
    tree.skill(&format!("{skills}/.hidden/SKILL.md"), "hidden", "x");
    tree.skill(&format!("{skills}/drafts/wip/SKILL.md"), "wip", "x");
    tree.skill(&format!("{skills}/scratch/SKILL.md"), "scratch", "x");
    tree.write(&format!("{skills}/.gitignore"), "drafts/\n");
    tree.write(&format!("{skills}/.fdignore"), "scratch\n");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["kept"]);
}

#[tokio::test]
async fn a_symlinked_skill_is_followed_and_listed_once() {
    let tree = Tree::new();
    tree.skill("elsewhere/linked/SKILL.md", "linked", "x");
    fs::create_dir_all(tree.project().join(".agents/skills")).unwrap();
    for root in [
        tree.project().join(".agents/skills/a"),
        tree.project().join(".agents/skills/b"),
    ] {
        std::os::unix::fs::symlink(tree.dir.path().join("elsewhere/linked"), root).unwrap();
    }

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["linked"]);
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn a_skill_reserved_for_the_user_stays_out_of_the_prompt() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/manual/SKILL.md",
        "---\nname: manual\ndescription: x\ndisable-model-invocation: true\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert!(!started.system.contains("<available_skills>"));
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn the_directory_names_a_skill_without_a_name() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/from-dir/SKILL.md",
        "---\ndescription: x\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["from-dir"]);
}

#[tokio::test]
async fn a_skill_with_a_bad_name_still_loads_with_a_warning() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/odd/SKILL.md", "Odd--Name-", "x");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["Odd--Name-"]);
    let path = tree.path("project/.agents/skills/odd/SKILL.md");
    assert_eq!(
        started.warnings,
        [
            format!("skill {path}: name must be lowercase a-z, 0-9 and hyphens only"),
            format!("skill {path}: name must not start or end with a hyphen"),
            format!("skill {path}: name must not contain consecutive hyphens"),
        ]
    );
}

#[tokio::test]
async fn a_skill_without_a_description_is_skipped_with_a_warning() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/empty/SKILL.md",
        "---\nname: empty\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert!(!started.system.contains("<available_skills>"));
    assert_eq!(
        started.warnings,
        [format!(
            "skill {}: description is required, skill skipped",
            tree.path("project/.agents/skills/empty/SKILL.md")
        )]
    );
}

#[tokio::test]
async fn broken_frontmatter_skips_the_skill_with_a_warning() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/broken/SKILL.md",
        "---\ndescription: [unclosed\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert_eq!(started.warnings.len(), 1, "{:?}", started.warnings);
    assert!(
        started.warnings[0].contains("invalid frontmatter"),
        "{:?}",
        started.warnings
    );
}

#[tokio::test]
async fn skill_text_is_escaped_for_the_xml_block() {
    let tree = Tree::new();
    tree.skill(
        "project/.agents/skills/tags/SKILL.md",
        "tags",
        "Use \"x\" when <b> & it's",
    );

    let started = start(&tree, Tools::Read).await;

    assert!(
        started.system.contains(
            "<description>Use &quot;x&quot; when &lt;b&gt; &amp; it&apos;s</description>"
        ),
        "{}",
        started.system
    );
}

#[tokio::test]
async fn context_files_run_from_global_through_the_root_down_to_the_working_directory() {
    let tree = Tree::new();
    tree.write("home/.config/velox/AGENTS.md", "global");
    tree.write("project/AGENTS.md", "root");
    tree.write("project/crates/AGENTS.md", "middle");
    tree.write("project/crates/app/AGENTS.md", "here");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(
        context_paths(&started.system),
        [
            tree.path("home/.config/velox/AGENTS.md"),
            tree.path("project/AGENTS.md"),
            tree.path("project/crates/AGENTS.md"),
            tree.path("project/crates/app/AGENTS.md"),
        ]
    );
}

#[tokio::test]
async fn one_context_file_per_directory_override_then_agents_then_claude() {
    let tree = Tree::new();
    tree.write("project/crates/app/AGENTS.override.md", "override");
    tree.write("project/crates/app/AGENTS.md", "agents");
    tree.write("project/crates/CLAUDE.md", "claude");
    tree.write("project/AGENTS.md", "\u{feff}agents root");

    let started = start(&tree, Tools::Read).await;

    assert_eq!(
        context_paths(&started.system),
        [
            tree.path("project/AGENTS.md"),
            tree.path("project/crates/CLAUDE.md"),
            tree.path("project/crates/app/AGENTS.override.md"),
        ]
    );
    assert!(started.system.contains("\nagents root\n"));
    assert!(!started.system.contains("\nagents\n"));
}

#[tokio::test]
async fn without_a_read_tool_skills_are_left_out_and_the_user_is_warned() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/a/SKILL.md", "a", "x");
    tree.skill("project/.agents/skills/b/SKILL.md", "b", "x");
    tree.write("project/AGENTS.md", "still here");

    let started = start(&tree, Tools::Neither).await;

    assert!(!started.system.contains("<available_skills>"));
    assert!(started.system.contains("still here"));
    assert_eq!(
        started.warnings,
        [
            "2 skill(s) found but no plugin supplies a `read` or `bash` tool to load them with, \
             so they are left out of the system prompt"
        ]
    );
}

#[tokio::test]
async fn bash_alone_can_load_skills_and_the_hint_says_so() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/a/SKILL.md", "a", "x");

    let started = start(&tree, Tools::Bash).await;

    assert!(
        started
            .system
            .contains("Use bash to load a skill's file when the task matches its description.")
    );
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn read_is_preferred_over_bash_whatever_the_config_order() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/a/SKILL.md", "a", "x");

    let started = start(&tree, Tools::Both).await;

    assert!(
        started
            .system
            .contains("Use the read tool to load a skill's file")
    );
    assert!(!started.system.contains("Use bash"));
}

#[tokio::test]
async fn frontmatter_fields_of_the_wrong_type_count_as_absent() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/typed/SKILL.md",
        "---\nname: 2024\ndescription: x\ndisable-model-invocation: \"true\"\n---\n",
    );

    let started = start(&tree, Tools::Read).await;

    assert_eq!(skill_names(&started.system), ["typed"]);
    assert_eq!(started.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn no_skills_and_no_read_tool_is_not_worth_a_warning() {
    let tree = Tree::new();

    let started = start(&tree, Tools::Neither).await;

    assert_eq!(started.warnings, Vec::<String>::new());
}

/// A Core on `tree` with a file-reading tool and the fake provider, for tests that type input.
async fn core_on(tree: &Tree) -> (Core, FakeProviderHandle) {
    let (fake, provider) = fake_plugin();
    let registry = Registry::new()
        .with("fake", fake)
        .with("reader", read_plugin("reader"));
    let core = Core::start(
        config(tree, &["reader"]),
        registry,
        tree.environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .unwrap();
    (core, provider)
}

/// Submits `text`, answers the run, and returns the last message the request carried: the one
/// `text` became.
async fn last_message_sent(core: &Core, provider: &mut FakeProviderHandle, text: &str) -> Message {
    let events = core.submit(text).unwrap();
    let pending = provider.next_request().await.unwrap();
    let last = pending.request().messages.last().cloned().unwrap();
    pending.finish();
    collect(events).await;
    last
}

#[tokio::test]
async fn the_bundled_skill_is_listed_and_expands_from_embedded_source() {
    let tree = Tree::new();
    let (core, mut provider) = core_on(&tree).await;
    let commands = core.commands();
    let bundled = commands
        .iter()
        .find(|command| command.name == "velox")
        .unwrap();
    assert_eq!(bundled.kind, CommandKind::Skill);
    assert!(bundled.description.contains("plugins"));

    let Some(text) = last_message_sent(&core, &mut provider, "/velox add a tool")
        .await
        .user_text()
    else {
        panic!("a user message");
    };
    assert!(text.contains("vx docs list"), "{text}");
    assert!(text.contains("~/.config/velox/plugins/"), "{text}");
    assert!(text.contains("ask the user to run `/reload`"), "{text}");
    assert!(text.ends_with("</skill>\n\nadd a tool"), "{text}");
    assert_eq!(
        velox_engine::split_skill_message(&text),
        Some((vec!["velox"], "/velox add a tool".to_owned()))
    );
}

#[tokio::test]
async fn a_file_backed_velox_skill_overrides_the_bundled_one() {
    let tree = Tree::new();
    tree.skill(
        "project/.agents/skills/velox/SKILL.md",
        "velox",
        "Project instructions",
    );
    let (core, mut provider) = core_on(&tree).await;

    let Some(text) = last_message_sent(&core, &mut provider, "/velox")
        .await
        .user_text()
    else {
        panic!("a user message");
    };
    assert!(text.ends_with("# velox\n</skill>"), "{text}");
    assert_eq!(
        core.commands()
            .iter()
            .filter(|command| command.name == "velox")
            .count(),
        1
    );
    assert!(core.warnings().is_empty(), "{:?}", core.warnings());
}

#[tokio::test]
async fn typing_a_skills_name_sends_its_instructions_and_what_follows() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/review/SKILL.md",
        "---\nname: review\ndescription: Reviews code\n---\n\n# Review\n\nLook closely.\n",
    );
    let (core, mut provider) = core_on(&tree).await;

    let sent = last_message_sent(&core, &mut provider, "/review src/lib.rs please").await;

    let location = tree.path("project/.agents/skills/review/SKILL.md");
    let directory = tree.path("project/.agents/skills/review");
    assert_eq!(
        sent,
        Message::user(format!(
            "<skill name=\"review\" location=\"{location}\">\n\
             References are relative to {directory}.\n\n\
             # Review\n\nLook closely.\n\
             </skill>\n\nsrc/lib.rs please"
        ))
    );
}

#[tokio::test]
async fn a_skill_named_anywhere_in_the_text_is_attached_and_the_text_stays_as_typed() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    tree.skill("project/.agents/skills/tidy/SKILL.md", "tidy", "x");
    let (core, mut provider) = core_on(&tree).await;
    let typed = "look at src/lib.rs /tidy\nthen /review it, and /tidy again";

    let Some(text) = last_message_sent(&core, &mut provider, typed)
        .await
        .user_text()
    else {
        panic!("a user message");
    };

    let blocks: Vec<_> = text.match_indices("<skill name=\"").collect();
    assert_eq!(blocks.len(), 2, "one block for each skill: {text}");
    assert!(text.starts_with("<skill name=\"tidy\""), "{text}");
    assert!(
        text.ends_with(&format!("# review\n</skill>\n\n{typed}")),
        "{text}"
    );
    assert_eq!(
        velox_engine::split_skill_message(&text),
        Some((vec!["tidy", "review"], typed.to_owned()))
    );
    let again = last_message_sent(&core, &mut provider, &text).await;
    assert_eq!(again, Message::user(text), "expanded once only");
}

#[tokio::test]
async fn a_skill_that_starts_the_text_goes_back_there_when_others_follow() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    tree.skill("project/.agents/skills/tidy/SKILL.md", "tidy", "x");
    let (core, mut provider) = core_on(&tree).await;

    let Some(text) = last_message_sent(&core, &mut provider, "/review src then /tidy")
        .await
        .user_text()
    else {
        panic!("a user message");
    };

    assert!(
        text.ends_with("# tidy\n</skill>\n\nsrc then /tidy"),
        "{text}"
    );
    assert_eq!(
        velox_engine::split_skill_message(&text),
        Some((vec!["review", "tidy"], "/review src then /tidy".to_owned()))
    );
}

#[tokio::test]
async fn a_skill_typed_alone_sends_only_its_instructions() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    let (core, mut provider) = core_on(&tree).await;

    let Some(text) = last_message_sent(&core, &mut provider, "/review")
        .await
        .user_text()
    else {
        panic!("a user message");
    };

    assert!(text.ends_with("# review\n</skill>"), "{text}");
}

#[tokio::test]
async fn a_skill_reserved_for_the_user_can_still_be_typed() {
    let tree = Tree::new();
    tree.write(
        "project/.agents/skills/manual/SKILL.md",
        "---\nname: manual\ndescription: Only by hand\ndisable-model-invocation: true\n---\nDo it.\n",
    );
    let (core, mut provider) = core_on(&tree).await;

    let Some(text) = last_message_sent(&core, &mut provider, "/manual")
        .await
        .user_text()
    else {
        panic!("a user message");
    };

    assert!(text.contains("Do it."), "{text}");
    let listed: Vec<_> = core
        .commands()
        .into_iter()
        .filter(|command| command.kind == CommandKind::Skill)
        .map(|command| (command.name, command.description))
        .collect();
    assert_eq!(
        listed.first(),
        Some(&("manual".to_owned(), "Only by hand".to_owned()))
    );
    assert_eq!(
        listed
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["manual", "velox"]
    );
}

#[tokio::test]
async fn a_slash_that_names_nothing_is_ordinary_text() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    let (core, mut provider) = core_on(&tree).await;

    for text in [
        "/usr/bin/env is where?",
        "/reviewer",
        "/",
        "/ review",
        "see /review/notes.md or docs/review, not /review.",
    ] {
        let sent = last_message_sent(&core, &mut provider, text).await;
        assert_eq!(sent, Message::user(text));
    }
}

#[tokio::test]
async fn a_skill_named_like_a_command_is_hidden_and_the_user_is_told() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/model/SKILL.md", "model", "x");
    let (core, mut provider) = core_on(&tree).await;

    for text in ["/model fast", "which /model is fast"] {
        let sent = last_message_sent(&core, &mut provider, text).await;
        assert_eq!(sent, Message::user(text));
    }
    assert_eq!(
        core.warnings(),
        ["skill `model` cannot be typed as `/model`, a command has the name"]
    );
    assert!(
        !core
            .commands()
            .iter()
            .any(|command| command.name == "model" && command.kind == CommandKind::Skill)
    );
}

#[tokio::test]
async fn a_steer_that_names_a_skill_is_expanded_too() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    let (core, mut provider) = core_on(&tree).await;
    let events = core.submit("go").unwrap();
    let first = provider.next_request().await.unwrap();

    core.steer("/review now").await.unwrap();
    first.finish();
    let second = provider.next_request().await.unwrap();
    let Some(text) = second
        .request()
        .messages
        .last()
        .and_then(Message::user_text)
    else {
        panic!("the steer is the last message");
    };
    second.finish();
    collect(events).await;

    assert!(text.starts_with("<skill name=\"review\""), "{text}");
    assert!(text.ends_with("</skill>\n\nnow"), "{text}");
}

#[tokio::test]
async fn a_skill_whose_file_vanished_is_an_error_not_text_for_the_model() {
    let tree = Tree::new();
    tree.skill("project/.agents/skills/review/SKILL.md", "review", "x");
    let (core, _provider) = core_on(&tree).await;
    fs::remove_file(tree.path("project/.agents/skills/review/SKILL.md")).unwrap();

    let error = core.submit("/review").unwrap_err();

    assert!(
        error
            .to_string()
            .starts_with("could not read skill `review`"),
        "{error}"
    );
}
