use super::{Projection, called, reasoned, replied};
use santi_estate::Store;
use santi_model::strand::{Entry, Target};
use santi_provider::Item;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const LIMIT: usize = 128;

pub(super) async fn select(
    store: &Store,
    entries: &[Entry],
    projection: &mut Projection,
) -> VecDeque<Option<Item>> {
    let calls = tags(entries, Target::Call).count();
    let results = tags(entries, Target::Result).count();
    if calls != results {
        projection.path = "incomplete";
    } else if calls < 6 {
        projection.path = "short";
    } else if let Ok(items) = read(store, entries, projection).await {
        projection.path = "batch";
        projection.pairs = calls;
        return items;
    } else {
        projection.path = "fallback";
    }
    VecDeque::new()
}

fn tags(entries: &[Entry], kind: Target) -> impl Iterator<Item = &str> {
    entries
        .iter()
        .filter(move |entry| entry.kind == kind)
        .map(|entry| entry.target.as_str())
}

async fn read(
    store: &Store,
    entries: &[Entry],
    projection: &mut Projection,
) -> Result<VecDeque<Option<Item>>, String> {
    let mut calls = tags(entries, Target::Call);
    let mut results = tags(entries, Target::Result);
    let mut segments = tags(entries, Target::Thinking);
    let mut spans = VecDeque::new();
    let mut invocations = BTreeMap::new();
    let mut outcomes = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut pending = BTreeMap::new();
    let mut items = VecDeque::new();
    for entry in entries {
        let tag = entry.target.as_str();
        let item = match entry.kind {
            Target::Call => {
                if !seen.insert(tag) {
                    return Err("duplicate tool call".into());
                }
                if invocations.is_empty() {
                    let keys = calls.by_ref().take(LIMIT).collect::<Vec<_>>();
                    invocations = store.invocations(&keys).await?;
                    projection.chunks += 1;
                }
                let call = invocations.remove(tag).ok_or("tool call changed")?;
                Some(called(call, &mut pending)?)
            }
            Target::Result => {
                if outcomes.is_empty() {
                    let keys = results.by_ref().take(LIMIT).collect::<Vec<_>>();
                    outcomes = store.outcomes(&keys).await?;
                }
                let reply = outcomes.remove(tag).ok_or("tool result changed")?;
                let (wire, created) = pending.remove(&reply.call).ok_or("unmatched tool result")?;
                Some(replied(reply, wire, Some(created))?)
            }
            Target::Thinking => {
                if spans.is_empty() {
                    let keys = segments.by_ref().take(LIMIT).collect::<Vec<_>>();
                    spans = store.segments(&keys).await?.into();
                }
                let span = spans
                    .pop_front()
                    .filter(|span| span.id == tag)
                    .ok_or("thinking changed")?;
                reasoned(span)
            }
            _ => continue,
        };
        items.push_back(item);
    }
    Ok(items)
}
