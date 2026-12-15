use super::fake_http::serve_once;
use super::*;

mod listing;
mod probe;
mod resolve;

fn input(url: &str, key: &str, model: &str) -> SectionInput {
    SectionInput {
        url: url.into(),
        api_key: key.into(),
        model: model.into(),
        ..Default::default()
    }
}
