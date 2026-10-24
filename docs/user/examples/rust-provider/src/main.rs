use std::future::{Future, ready};
use std::process::ExitCode;

use velox_sdk::{
    EventSink, Modality, Model, PluginBuilder, Provider, ProviderCx, ProviderError,
    ProviderErrorKind, ProviderEvent, Request, StopReason,
};

struct Greeting;

impl Provider for Greeting {
    fn id(&self) -> &'static str {
        "greeting"
    }

    fn models(
        &self,
        _cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        ready(Ok(vec![Model {
            id: "hello".to_owned(),
            name: "Offline greeting".to_owned(),
            context_window: 8192,
            max_output: 1024,
            input: vec![Modality::Text],
            thinking_levels: vec![],
            cost: None,
        }]))
    }

    fn stream(
        &self,
        _request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> impl Future<Output = Result<(), ProviderError>> + Send {
        if cx.cancel().is_cancelled() {
            return ready(Err(ProviderError::new(
                ProviderErrorKind::Cancelled,
                "cancelled",
            )));
        }
        sink.push(ProviderEvent::TextDelta {
            text: "Hello from a provider plugin!".to_owned(),
        });
        sink.push(ProviderEvent::Done {
            stop_reason: StopReason::Stop,
        });
        ready(Ok(()))
    }
}

fn main() -> ExitCode {
    velox_sdk::run(PluginBuilder::new("example-provider").provider(Greeting))
}
