//! The driven fake provider.
//!
//! The test awaits [`FakeProviderHandle::next_request`], inspects the request, then pushes
//! events one at a time. Not pushing is pausing mid-stream, and a cancelled call ends with
//! `Cancelled`, which is what makes steering and abort tests deterministic.

use std::sync::Arc;

use tokio::sync::{Mutex, mpsc, watch};
use velox_sdk::{
    AuthMethod, CostRates, Credential, EventSink, Modality, Model, ModelCost, Plugin,
    PluginBuilder, Provider, ProviderCx, ProviderError, ProviderErrorKind, ProviderEvent, Request,
    StopReason, ThinkingLevel, ToolCall, Usage, cost,
};

/// The id the fake provider, its plugin and its single model share.
pub(crate) const ID: &str = "fake";

/// The API key a keyed fake provider's `refresh` hands back.
pub const RENEWED_API_KEY: &str = "renewed";

/// The API key of a credential a keyed fake provider's `refresh` refuses to renew.
pub const UNRENEWABLE_API_KEY: &str = "unrenewable";

/// The way a keyed fake provider logs in: with an API key, from no environment variable.
pub(crate) fn api_key_method() -> AuthMethod {
    AuthMethod::ApiKey {
        env_vars: Vec::new(),
    }
}

/// The model every fake provider offers first. It does not reason. Its tokens cost $1 per
/// million in, $2 out and $0.125 read from the cache.
pub(crate) fn fake_model() -> Model {
    Model {
        id: "fake-1".to_owned(),
        name: "Fake 1".to_owned(),
        context_window: 100_000,
        max_output: 8_192,
        input: vec![Modality::Text],
        thinking_levels: vec![ThinkingLevel::Off],
        cost: Some(ModelCost {
            rates: CostRates {
                input: 1.0,
                output: 2.0,
                cache_read: 0.125,
                ..CostRates::default()
            },
            tiers: Vec::new(),
        }),
    }
}

/// The model every fake provider offers second: it reasons, at `off`, `low` and `high`.
pub(crate) fn reasoning_model() -> Model {
    Model {
        id: "fake-2".to_owned(),
        name: "Fake 2".to_owned(),
        thinking_levels: vec![ThinkingLevel::Off, ThinkingLevel::Low, ThinkingLevel::High],
        ..fake_model()
    }
}

enum Step {
    Event(ProviderEvent),
    Finish,
    Fail(ProviderError),
}

/// A provider driven by a test through its [`FakeProviderHandle`].
pub struct FakeProvider {
    pending: mpsc::UnboundedSender<PendingRequest>,
    recorded: Arc<Mutex<Vec<Request>>>,
    auth: Vec<AuthMethod>,
    /// `models` answers once this is `true`.
    catalog_open: watch::Receiver<bool>,
    /// What `refresh` waits for and tells.
    renewals: Renewals,
}

/// How a fake provider's `refresh` is held back, and how it says it was asked.
struct Renewals {
    /// `refresh` answers once this is `true`.
    open: watch::Receiver<bool>,
    /// Told each time `refresh` is called.
    asked: mpsc::UnboundedSender<()>,
}

/// The test's side of a [`FakeProvider`].
pub struct FakeProviderHandle {
    pending: mpsc::UnboundedReceiver<PendingRequest>,
    recorded: Arc<Mutex<Vec<Request>>>,
}

/// Holds back the models of a gated fake provider until the test opens it.
pub struct CatalogGate {
    open: watch::Sender<bool>,
}

impl CatalogGate {
    /// Lets the provider answer `models`, now and from then on.
    pub fn open(&self) {
        self.open.send_replace(true);
    }
}

/// Holds back the renewals of a gated-refresh fake provider until the test opens it.
pub struct RefreshGate {
    open: watch::Sender<bool>,
    asked: mpsc::UnboundedReceiver<()>,
}

impl RefreshGate {
    /// Lets the provider answer `refresh`, now and from then on.
    pub fn open(&self) {
        self.open.send_replace(true);
    }

    /// Waits for the next time the Core asks the provider to renew a credential.
    pub async fn asked(&mut self) {
        self.asked.recv().await;
    }
}

/// A request the provider received and is waiting on the test to answer.
pub struct PendingRequest {
    request: Request,
    credential: Option<Credential>,
    steps: mpsc::UnboundedSender<Step>,
}

/// A fake provider and the handle that drives it.
#[must_use]
pub fn fake_provider() -> (FakeProvider, FakeProviderHandle) {
    fake_provider_with(Vec::new())
}

fn fake_provider_with(auth: Vec<AuthMethod>) -> (FakeProvider, FakeProviderHandle) {
    let (_, catalog_open) = watch::channel(true);
    fake_provider_listing(auth, catalog_open)
}

fn fake_provider_listing(
    auth: Vec<AuthMethod>,
    catalog_open: watch::Receiver<bool>,
) -> (FakeProvider, FakeProviderHandle) {
    let (_, renewals_open) = watch::channel(true);
    let (provider, handle, _) = fake_provider_gated(auth, catalog_open, renewals_open);
    (provider, handle)
}

/// A fake provider whose `models` and `refresh` wait for their gates, and the receiver that
/// hears each `refresh` call.
fn fake_provider_gated(
    auth: Vec<AuthMethod>,
    catalog_open: watch::Receiver<bool>,
    renewals_open: watch::Receiver<bool>,
) -> (
    FakeProvider,
    FakeProviderHandle,
    mpsc::UnboundedReceiver<()>,
) {
    let (asked, heard) = mpsc::unbounded_channel();
    let (pending_sender, pending_receiver) = mpsc::unbounded_channel();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    (
        FakeProvider {
            pending: pending_sender,
            recorded: Arc::clone(&recorded),
            auth,
            catalog_open,
            renewals: Renewals {
                open: renewals_open,
                asked,
            },
        },
        FakeProviderHandle {
            pending: pending_receiver,
            recorded,
        },
        heard,
    )
}

/// Like [`fake_plugin`], but the provider needs an API key. Its `refresh` answers
/// [`RENEWED_API_KEY`], except for [`UNRENEWABLE_API_KEY`], which it refuses.
#[must_use]
pub fn keyed_fake_plugin() -> (Arc<dyn Plugin>, FakeProviderHandle) {
    let (provider, handle) = fake_provider_with(vec![api_key_method()]);
    (PluginBuilder::new(ID).provider(provider).build(), handle)
}

/// Like [`keyed_fake_plugin`], but `refresh` does not answer until the returned gate is opened,
/// as a provider does while its token endpoint is out on the network.
#[must_use]
pub fn gated_refresh_fake_plugin() -> (Arc<dyn Plugin>, FakeProviderHandle, RefreshGate) {
    let (_, catalog_open) = watch::channel(true);
    let (open, renewals_open) = watch::channel(false);
    let (provider, handle, asked) =
        fake_provider_gated(vec![api_key_method()], catalog_open, renewals_open);
    (
        PluginBuilder::new(ID).provider(provider).build(),
        handle,
        RefreshGate { open, asked },
    )
}

/// A plugin `fake` contributing one fake provider `fake` with the models `fake-1` and `fake-2`.
#[must_use]
pub fn fake_plugin() -> (Arc<dyn Plugin>, FakeProviderHandle) {
    fake_plugin_named(ID)
}

/// Like [`fake_plugin`], but the plugin reports `plugin_id`; the provider is still `fake`.
#[must_use]
pub fn fake_plugin_named(plugin_id: &str) -> (Arc<dyn Plugin>, FakeProviderHandle) {
    let (provider, handle) = fake_provider();
    (
        PluginBuilder::new(plugin_id).provider(provider).build(),
        handle,
    )
}

/// Like [`fake_plugin`], but the provider does not answer `models` until the returned gate is
/// opened, as a provider does while its catalog is out on the network.
#[must_use]
pub fn gated_fake_plugin() -> (Arc<dyn Plugin>, FakeProviderHandle, CatalogGate) {
    let (open, catalog_open) = watch::channel(false);
    let (provider, handle) = fake_provider_listing(Vec::new(), catalog_open);
    (
        PluginBuilder::new(ID).provider(provider).build(),
        handle,
        CatalogGate { open },
    )
}

impl FakeProviderHandle {
    /// Waits for the next request. `None` once the provider is gone.
    pub async fn next_request(&mut self) -> Option<PendingRequest> {
        self.pending.recv().await
    }

    /// Every request the provider has received so far, in order.
    pub async fn recorded(&self) -> Vec<Request> {
        self.recorded.lock().await.clone()
    }
}

impl PendingRequest {
    /// The request the provider received.
    #[must_use]
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// The credential the Core sent with the request.
    #[must_use]
    pub fn credential(&self) -> Option<&Credential> {
        self.credential.as_ref()
    }

    /// Streams one event to the Core.
    pub fn push(&self, event: ProviderEvent) {
        self.send(Step::Event(event));
    }

    /// Streams a text delta.
    pub fn text(&self, text: &str) {
        self.push(ProviderEvent::TextDelta {
            text: text.to_owned(),
        });
    }

    /// Streams a thinking delta.
    pub fn thinking(&self, text: &str) {
        self.push(ProviderEvent::ThinkingDelta {
            text: text.to_owned(),
        });
    }

    /// Ends the thinking block being streamed, with the data its provider needs back.
    pub fn thinking_end(&self, provider_data: serde_json::Value) {
        self.push(ProviderEvent::ThinkingEnd {
            provider_data: Some(provider_data),
        });
    }

    /// Streams `usage` with its cost filled in from the fake model's rates, as a real provider
    /// does.
    pub fn usage(&self, usage: Usage) {
        let cost = cost::calculate(&fake_model(), &usage);
        self.push(ProviderEvent::Usage(Usage { cost, ..usage }));
    }

    /// Streams a complete tool call.
    pub fn tool_call(&self, id: &str, name: &str, args: serde_json::Value) {
        self.push(ProviderEvent::ToolCall(ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            args,
        }));
    }

    /// Pushes `Done { Stop }` and ends the call successfully.
    pub fn finish(&self) {
        self.finish_with(StopReason::Stop);
    }

    /// Pushes `Done { ToolUse }` and ends the call successfully.
    pub fn finish_tool_use(&self) {
        self.finish_with(StopReason::ToolUse);
    }

    fn finish_with(&self, stop_reason: StopReason) {
        self.push(ProviderEvent::Done { stop_reason });
        self.send(Step::Finish);
    }

    /// Ends the call without a `Done` event, as a provider that lost its stream might.
    pub fn end_without_done(&self) {
        self.send(Step::Finish);
    }

    /// Fails the call.
    pub fn fail(&self, error: ProviderError) {
        self.send(Step::Fail(error));
    }

    fn send(&self, step: Step) {
        // The provider call may already be gone (cancelled); a test has nothing to do then.
        self.steps.send(step).ok();
    }
}

impl Provider for FakeProvider {
    fn id(&self) -> &str {
        ID
    }

    fn auth(&self) -> Vec<AuthMethod> {
        self.auth.clone()
    }

    async fn refresh(&self, credential: Credential) -> Result<Credential, ProviderError> {
        self.renewals.asked.send(()).ok();
        // A gate dropped while closed means the test is over, and the answer no longer matters.
        self.renewals.open.clone().wait_for(|open| *open).await.ok();
        if credential.as_api_key() == Some(UNRENEWABLE_API_KEY) {
            Err(ProviderError::new(
                ProviderErrorKind::Auth,
                "the key cannot be renewed",
            ))
        } else {
            Ok(Credential::api_key(RENEWED_API_KEY))
        }
    }

    async fn models(&self, _cx: &ProviderCx) -> Result<Vec<Model>, ProviderError> {
        // A gate dropped while closed means the test is over, and the answer no longer matters.
        self.catalog_open.clone().wait_for(|open| *open).await.ok();
        Ok(vec![fake_model(), reasoning_model()])
    }

    async fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        self.recorded.lock().await.push(request.clone());
        let (steps, mut script) = mpsc::unbounded_channel();
        if self
            .pending
            .send(PendingRequest {
                request,
                credential: cx.credential().cloned(),
                steps,
            })
            .is_err()
        {
            return Err(ProviderError::new(
                ProviderErrorKind::Other,
                "the test dropped its provider handle",
            ));
        }
        loop {
            tokio::select! {
                () = cx.cancel().cancelled() => {
                    return Err(ProviderError::new(ProviderErrorKind::Cancelled, "cancelled"));
                }
                step = script.recv() => match step {
                    Some(Step::Event(event)) => {
                        sink.push(event);
                    }
                    Some(Step::Finish) => return Ok(()),
                    Some(Step::Fail(error)) => return Err(error),
                    None => {
                        return Err(ProviderError::new(
                            ProviderErrorKind::Other,
                            "the test dropped the request without answering",
                        ));
                    }
                },
            }
        }
    }
}
