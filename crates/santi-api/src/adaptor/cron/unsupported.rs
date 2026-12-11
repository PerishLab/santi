use santi_core::{alarm, service::alarms::Endpoint};
use std::path::PathBuf;

#[path = "expression.rs"]
mod expression;

pub struct Cron;

impl Cron {
    pub fn new(_: PathBuf, _: Vec<PathBuf>, _: String, _: PathBuf) -> Self {
        Self
    }

    pub(crate) fn current() -> Self {
        Self
    }
}

impl Endpoint for Cron {
    fn validate(&self, draft: &alarm::Draft) -> Result<(), String> {
        expression::validate(&draft.cron)
    }

    fn apply(&self, _: &[alarm::Alarm]) -> Result<alarm::Projection, String> {
        Err("alarm cron endpoint requires Linux".into())
    }
}
