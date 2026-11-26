//! The `ask_user_question` tool.

use velox_sdk::{
    DialogKind, ExecutionMode, Reply, StyledLine, Tool, ToolCx, ToolError, ToolOutput, ToolResult,
};

use crate::args::Args;
use crate::card;
use crate::reply::{self, NOT_SHOWN};
use crate::validate::validate;

/// The name the model calls the tool by.
pub(crate) const NAME: &str = "ask_user_question";

const DESCRIPTION: &str = "Ask the user up to four multiple-choice questions in one dialog and \
wait for their answers. Use it when a decision belongs to the user and you can't proceed well \
without it: unclear requirements, a choice between approaches, a preference. Don't use it for \
something you can find out by reading the code or docs.\n\
\n\
Put all the questions you have now into one call instead of making several calls in a row.\n\
\n\
Each question offers 2 to 4 distinct options. Each option has a short label (1 to 5 words) and a \
description of what choosing it means or costs. Every question also gets a row where the user \
can type their own answer, so don't add an \"Other\" or \"Type something.\" option: those labels \
are rejected. Set `multi_select` when more than one option can apply. If you recommend an \
option, put it first and end its label with \" (Recommended)\".\n\
\n\
Give an option a `preview` when the user needs to compare concrete artifacts such as code, a \
config or an ASCII mockup. It is shown as Markdown beside or below the options. Previews are \
allowed on single-select questions only. Leave them out when the label and description say \
enough.\n\
\n\
The user may leave questions unanswered, add a note to one question or to the whole \
questionnaire, or decline to answer at all.";

/// Puts the model's questions to the user as a questionnaire. It runs alone, so its dialog
/// never waits behind another tool's.
pub(crate) struct AskUserQuestion;

impl Tool for AskUserQuestion {
    const NAME: &'static str = NAME;
    const DESCRIPTION: &'static str = DESCRIPTION;
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    const ASKS: &'static [DialogKind] = &[DialogKind::Questionnaire];
    type Args = Args;

    async fn call(&self, args: Args, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let questions = args.questions();
        validate(&questions)?;
        let reply = tokio::select! {
            reply = cx.core().questionnaire(questions.clone(), None) => reply?,
            () = cx.cancel().cancelled() => return Err(ToolError::new("Questions cancelled")),
        };
        match reply {
            Reply::Answered(answer) => Ok(reply::submitted(&questions, answer)),
            // Without a timeout it can't run out; if it did, the user saw it and let it be.
            Reply::Cancelled | Reply::TimedOut => Ok(reply::declined()),
            Reply::NotShown => Err(ToolError::new(NOT_SHOWN)),
        }
    }

    fn display_call(&self, args: &Args) -> Option<Vec<StyledLine>> {
        Some(card::header(&args.questions()))
    }

    fn display_result(
        &self,
        args: &Args,
        result: &ToolResult,
        partial: bool,
    ) -> Option<Vec<StyledLine>> {
        if partial {
            return None;
        }
        card::body(&args.questions(), result)
    }
}
