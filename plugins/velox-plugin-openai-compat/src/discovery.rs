//! Asking an endpoint which models it serves: `GET {base_url}/models`, which Ollama, vLLM,
//! `OpenRouter` and most other OpenAI-compatible servers answer.

use serde::Deserialize;
use velox_sdk::{Modality, Model, ThinkingLevel};

use crate::config::{DEFAULT_CONTEXT_WINDOW, DEFAULT_MAX_OUTPUT};

/// The body of the models endpoint. Only the OpenAI field `id` is always there; the rest is
/// what `OpenRouter` adds, used when present.
#[derive(Deserialize)]
pub(crate) struct Listing {
    data: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    name: Option<String>,
    context_length: Option<u32>,
    architecture: Option<Architecture>,
    top_provider: Option<TopProvider>,
}

#[derive(Deserialize)]
struct Architecture {
    #[serde(default)]
    input_modalities: Vec<String>,
}

#[derive(Deserialize)]
struct TopProvider {
    max_completion_tokens: Option<u32>,
}

impl Listing {
    pub(crate) fn into_models(self) -> Vec<Model> {
        self.data.into_iter().map(Listed::into_model).collect()
    }
}

impl Listed {
    fn into_model(self) -> Model {
        let context_window = self.context_length.unwrap_or(DEFAULT_CONTEXT_WINDOW);
        let max_output = self
            .top_provider
            .and_then(|provider| provider.max_completion_tokens)
            .unwrap_or(DEFAULT_MAX_OUTPUT)
            .min(context_window);
        let sees_images = self.architecture.is_some_and(|architecture| {
            architecture
                .input_modalities
                .iter()
                .any(|modality| modality == "image")
        });
        let mut input = vec![Modality::Text];
        if sees_images {
            input.push(Modality::Image);
        }
        Model {
            name: self.name.unwrap_or_else(|| self.id.clone()),
            id: self.id,
            context_window,
            max_output,
            input,
            thinking_levels: Vec::<ThinkingLevel>::new(),
            cost: None,
        }
    }
}
