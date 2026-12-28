//! The `tool_call` hook: asks the user before a call that needs it runs.

use std::sync::{Arc, Mutex, PoisonError, RwLock};

use velox_sdk::{
    Choice, CoreHandle, HookCx, NotifyLevel, PluginError, Question, QuestionnaireAnswer, Reply,
    ToolCall, ToolCallAction, ToolCallHook,
};

use crate::allowed::Allowed;
use crate::ask::{Ask, Grant};

const ONCE: &str = "Allow once";
const FOR_SESSION: &str = "Allow for this session";
const ALWAYS: &str = "Always allow";
const DENY: &str = "Deny";

/// What the model is told when nobody could answer.
const UNANSWERED: &str = "Blocked: this call needs the user's approval, and nobody can give it \
here (print mode or a subagent). It runs unattended only once the user allows it in the config \
of the `approval` plugin.";

/// What the user allowed in the config, as it stands after the latest handshake.
pub(crate) type Saved = Arc<RwLock<Allowed>>;

/// Asks the user about the calls [`Ask`] picks out, unless the config or an answer given earlier
/// in the session allows them.
pub(crate) struct Guard {
    saved: Saved,
    session: Mutex<Session>,
}

/// What the user allowed for one session.
#[derive(Default)]
struct Session {
    /// The Core's count of sessions when this one started.
    generation: u64,
    allowed: Allowed,
}

impl Guard {
    pub(crate) fn new(saved: Saved) -> Self {
        Self {
            saved,
            session: Mutex::default(),
        }
    }

    fn saved(&self) -> Allowed {
        self.saved
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The allowances of session `generation`, which start empty with each new session.
    fn session(&self, generation: u64) -> std::sync::MutexGuard<'_, Session> {
        let mut session = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        if session.generation != generation {
            *session = Session {
                generation,
                allowed: Allowed::default(),
            };
        }
        session
    }

    fn permits(&self, ask: &Ask, generation: u64) -> bool {
        // Together, since one command line can need both.
        let mut allowed = self.saved();
        allowed.merge(&self.session(generation).allowed);
        allowed.permits(ask)
    }

    /// Saves `grant` to the config. When that fails the user is told, and it holds for the
    /// session.
    async fn save(
        &self,
        grant: Grant,
        core: &CoreHandle,
        generation: u64,
    ) -> Result<(), PluginError> {
        let mut saved = self.saved();
        saved.add(grant.clone());
        let config = serde_json::to_value(&saved)
            .map_err(|error| PluginError::new(format!("encode the config: {error}")))?;
        match core.set_config(config).await {
            Ok(()) => *self.saved.write().unwrap_or_else(PoisonError::into_inner) = saved,
            Err(error) => {
                core.notify_user(
                    NotifyLevel::Warning,
                    format!(
                        "Could not save the approval ({error}); it holds for this session only."
                    ),
                )
                .await?;
                self.session(generation).allowed.add(grant);
            }
        }
        Ok(())
    }
}

impl ToolCallHook for Guard {
    async fn tool_call(&self, call: ToolCall, cx: &HookCx) -> Result<ToolCallAction, PluginError> {
        let core = cx.core();
        let info = core.info().await?;
        let generation = info.session_generation;
        let Some(ask) = Ask::of(&call, &info.cwd) else {
            return Ok(go_on(call));
        };
        if self.permits(&ask, generation) {
            return Ok(go_on(call));
        }
        let grant = ask.grant();
        let reply = core
            .questionnaire(vec![question(&ask, grant.as_ref())], None)
            .await?;
        let (decision, said) = decide(reply, grant);
        match decision {
            Decision::Unanswered => return Ok(block(UNANSWERED.to_owned())),
            Decision::Deny => return Ok(block(denied(&call.name, said.as_deref()))),
            Decision::Once => {}
            Decision::ForSession(grant) => self.session(generation).allowed.add(grant),
            Decision::Always(grant) => self.save(grant, core, generation).await?,
        }
        if let Some(said) = said {
            core.notify_agent(format!(
                "Approving your `{}` call, the user said: {said}",
                call.name
            ))
            .await?;
        }
        Ok(go_on(call))
    }
}

fn go_on(call: ToolCall) -> ToolCallAction {
    ToolCallAction::Continue { args: call.args }
}

fn block(reason: String) -> ToolCallAction {
    ToolCallAction::Block { reason }
}

fn denied(tool: &str, said: Option<&str>) -> String {
    match said {
        Some(said) => format!("The user denied this `{tool}` call and said: {said}"),
        None => format!("The user denied this `{tool}` call."),
    }
}

/// The question about `ask`, which offers to remember `grant` when there is one.
fn question(ask: &Ask, grant: Option<&Grant>) -> Question {
    let choice = |label: &str, description: String| Choice {
        label: label.to_owned(),
        description,
        preview: None,
    };
    let once = match grant {
        Some(_) => "Run it this time; ask again next time.",
        None => "Run it this time. A call like this can only be allowed once.",
    };
    let mut options = vec![choice(ONCE, once.to_owned())];
    if let Some(grant) = grant {
        options.push(choice(
            FOR_SESSION,
            format!("Allow {grant} without asking until this session ends."),
        ));
        options.push(choice(
            ALWAYS,
            format!("Allow {grant} without asking in every session: saved to the approval plugin's config."),
        ));
    }
    options.push(choice(
        DENY,
        "Don't run it. Or type what the agent should do instead.".to_owned(),
    ));
    Question {
        question: ask.question(),
        header: "Approve".to_owned(),
        options,
        multi_select: false,
    }
}

/// What the user decided.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Once,
    ForSession(Grant),
    Always(Grant),
    Deny,
    /// Nobody saw the question.
    Unanswered,
}

/// What `reply` decides about a call whose approval could remember `grant`, and what the user
/// said with it: a typed answer, which denies the call, or a note.
fn decide(reply: Reply<QuestionnaireAnswer>, grant: Option<Grant>) -> (Decision, Option<String>) {
    let answer = match reply {
        Reply::Answered(answer) => answer,
        Reply::Cancelled => return (Decision::Deny, None),
        Reply::NotShown | Reply::TimedOut => return (Decision::Unanswered, None),
    };
    let first = answer.answers.into_iter().next().unwrap_or_default();
    let said: Vec<String> = [first.typed.clone(), first.note, answer.note]
        .into_iter()
        .flatten()
        .collect();
    let said = (!said.is_empty()).then(|| said.join("\n"));
    let chosen = first.selected.first().map(String::as_str);
    let decision = match (chosen, grant) {
        _ if first.typed.is_some() => Decision::Deny,
        (Some(ONCE), _) => Decision::Once,
        (Some(FOR_SESSION), Some(grant)) => Decision::ForSession(grant),
        (Some(ALWAYS), Some(grant)) => Decision::Always(grant),
        _ => Decision::Deny,
    };
    (decision, said)
}

#[cfg(test)]
mod tests {
    use velox_sdk::{QuestionAnswer, QuestionnaireAnswer, Reply};

    use super::{ALWAYS, DENY, Decision, FOR_SESSION, Guard, ONCE, decide};
    use crate::ask::{Ask, Grant};

    fn chose(label: &str) -> Reply<QuestionnaireAnswer> {
        Reply::Answered(QuestionnaireAnswer {
            answers: vec![QuestionAnswer {
                selected: vec![label.to_owned()],
                ..QuestionAnswer::default()
            }],
            note: None,
        })
    }

    fn cargo_test() -> Grant {
        Grant::Commands(vec!["cargo test".to_owned()])
    }

    #[test]
    fn each_way_of_answering_decides() {
        let cargo = cargo_test();
        for (reply, expected) in [
            (chose(ONCE), Decision::Once),
            (chose(FOR_SESSION), Decision::ForSession(cargo.clone())),
            (chose(ALWAYS), Decision::Always(cargo)),
            (chose(DENY), Decision::Deny),
            (
                Reply::Answered(QuestionnaireAnswer::default()),
                Decision::Deny,
            ),
            (Reply::Cancelled, Decision::Deny),
            (Reply::NotShown, Decision::Unanswered),
            (Reply::TimedOut, Decision::Unanswered),
        ] {
            assert_eq!(decide(reply, Some(cargo_test())).0, expected);
        }
    }

    #[test]
    fn remembering_what_cannot_be_remembered_denies() {
        assert_eq!(decide(chose(ALWAYS), None).0, Decision::Deny);
    }

    #[test]
    fn what_was_allowed_for_a_session_ends_with_it() {
        let guard = Guard::new(super::Saved::default());
        let ask = Ask::Command("cargo test".to_owned());
        guard.session(1).allowed.add(cargo_test());

        assert!(guard.permits(&ask, 1));
        assert!(
            !guard.permits(&ask, 2),
            "a new session starts with nothing allowed"
        );
        assert!(!guard.permits(&ask, 1), "nor does an old one come back");
    }

    #[test]
    fn a_command_line_can_need_both_the_config_and_the_session() {
        let guard = Guard::new(super::Saved::default());
        guard.saved.write().unwrap().add(cargo_test());
        guard
            .session(1)
            .allowed
            .add(Grant::Commands(vec!["tail".to_owned()]));

        assert!(guard.permits(&Ask::Command("cargo test | tail".to_owned()), 1));
    }

    #[test]
    fn a_typed_answer_denies_and_is_passed_on_with_the_notes() {
        let reply = Reply::Answered(QuestionnaireAnswer {
            answers: vec![QuestionAnswer {
                selected: Vec::new(),
                typed: Some("use nextest".to_owned()),
                note: Some("and -p x".to_owned()),
            }],
            note: Some("thanks".to_owned()),
        });
        assert_eq!(
            decide(reply, Some(cargo_test())),
            (
                Decision::Deny,
                Some("use nextest\nand -p x\nthanks".to_owned())
            )
        );
    }
}
