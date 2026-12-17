use super::super::Begin;
use super::codec::Pending;
use keel::Row;

pub(super) enum Opened {
    Refused(super::Refusal),
    Started(Vec<String>, u64),
    Running(String),
    Idle,
}

#[derive(Clone)]
pub(super) struct Written {
    pub key: i64,
    pub tag: String,
    pub sequence: i64,
}

pub(super) struct Assigned {
    pub pending: Pending,
    pub message: Written,
}

pub(super) struct Message<'a, 'draft> {
    pub strand: &'a Row,
    pub kind: &'a str,
    pub content: &'a str,
    pub draft: &'a Begin<'draft>,
}
