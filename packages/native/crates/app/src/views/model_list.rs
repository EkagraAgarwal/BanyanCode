//! The model menu shared by the composer and the settings pages: favourites
//! from the terminal first, then every enabled model grouped by provider.

use banyan_client::{ModelInfo, ModelRef};

use crate::state::AppState;

pub struct Row {
    pub heading: bool,
    pub label: String,
    pub detail: String,
    pub model: Option<ModelRef>,
}

impl Row {
    pub fn heading(label: impl Into<String>) -> Self {
        Self { heading: true, label: label.into(), detail: String::new(), model: None }
    }
}

pub fn rows(state: &AppState, query: &str) -> Vec<Row> {
    let query = query.to_lowercase();
    let mut models: Vec<_> = state
        .store
        .models
        .iter()
        .filter(|model| model.enabled)
        .filter(|model| format!("{} {} {}", model.provider, model.name, model.id).to_lowercase().contains(&query))
        .collect();
    models.sort_by(|a, b| a.provider.cmp(&b.provider).then_with(|| a.name.cmp(&b.name)));
    let mut rows = Vec::with_capacity(models.len() + 8);
    let row = |model: &ModelInfo| Row {
        heading: false,
        label: model.name.clone(),
        detail: match model.variants.len() {
            0 => String::new(),
            1 => "1 variant".to_owned(),
            many => format!("{many} variants"),
        },
        model: Some(ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None }),
    };
    let favourites: Vec<_> = state
        .favourites
        .iter()
        .filter_map(|wanted| models.iter().find(|model| model.id == wanted.id && model.provider == wanted.provider))
        .map(|model| row(model))
        .collect();
    if !favourites.is_empty() {
        rows.push(Row::heading("Favourites"));
        rows.extend(favourites);
    }
    let mut provider = "";
    for model in models {
        if model.provider != provider {
            provider = &model.provider;
            let name = state.store.providers.iter().find(|known| known.id == provider);
            rows.push(Row::heading(name.map_or_else(|| provider.to_owned(), |known| known.name.clone())));
        }
        rows.push(row(model));
    }
    rows
}
