use santi_estate::Store;
use santi_model::{budget, compact, message, strand, thinking};
use santi_provider::Item;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

mod batch;

mod overlay;
mod render;
#[cfg(test)]
mod tests;
mod timing;

pub struct Preview<'a> {
    pub report: &'a compact::Report,
    pub summary: &'a str,
    pub metadata: &'a serde_json::Value,
}

struct Timeline<'a> {
    store: &'a Store,
    strand: &'a str,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Projection {
    pub elapsed: Duration,
    pub pairs: usize,
    pub path: &'static str,
    pub chunks: usize,
}

pub(crate) struct History {
    pub projection: Projection,
    pub input: Vec<Item>,
    pub slots: Vec<budget::Slot>,
}

pub async fn assemble(store: &Store, strand: &str) -> Result<Vec<Item>, String> {
    Ok(history(store, strand).await?.input)
}

pub(crate) async fn history(store: &Store, strand: &str) -> Result<History, String> {
    Timeline { store, strand }.assemble(None).await
}

pub async fn preview(
    store: &Store,
    strand: &str,
    preview: Preview<'_>,
) -> Result<Vec<Item>, String> {
    let compact = compact::Compact {
        id: preview.report.compact.clone(),
        strand: strand.to_string(),
        summary: preview.summary.to_string(),
        head: preview.report.head.clone(),
        last: preview.report.last.clone(),
        created: None,
        metadata: Some(preview.metadata.clone()),
    };
    let preview = overlay::Preview {
        compact,
        range: render::Range {
            from: preview.report.from,
            to: preview.report.to,
            collapsed: preview.report.collapsed,
        },
        absorbed: &preview.report.absorbed,
    };
    Ok(Timeline { store, strand }
        .assemble(Some(preview))
        .await?
        .input)
}

impl Timeline<'_> {
    async fn assemble(&self, preview: Option<overlay::Preview<'_>>) -> Result<History, String> {
        let started = Instant::now();
        let mut projection = Projection::default();
        let previewing = preview.is_some();
        let entries = self.store.entries(self.strand).await?;
        let receipts = self.store.receptions(self.strand).await?;
        let (overlays, slots) = overlay::build(self.store, self.strand, &entries, preview).await?;
        let mut batch = if overlays.is_empty() {
            batch::select(self.store, &entries, &mut projection).await
        } else {
            projection.path = if previewing { "preview" } else { "covered" };
            Default::default()
        };
        let mut input = Vec::new();
        let mut calls = BTreeMap::new();
        let mut cursor = 0usize;
        let mut overlaid = false;
        for entry in entries {
            while cursor < overlays.len() && overlays[cursor].to < entry.seq {
                cursor += 1;
                overlaid = false;
            }
            if cursor < overlays.len() && overlays[cursor].from <= entry.seq {
                if !overlaid {
                    input.push(Item::Message {
                        role: "system".to_string(),
                        content: overlays[cursor].content.clone(),
                    });
                    overlaid = true;
                }
                continue;
            }
            if matches!(
                entry.kind,
                strand::Target::Call | strand::Target::Result | strand::Target::Thinking
            ) && let Some(item) = batch.pop_front()
            {
                input.extend(item);
                continue;
            }
            let pending = calls.len();
            if let Some(item) = self.project(&entry, &mut calls, &receipts).await? {
                projection.pairs += usize::from(calls.len() < pending);
                input.push(item);
            }
        }
        projection.elapsed = started.elapsed();
        Ok(History {
            input,
            slots,
            projection,
        })
    }

    async fn project(
        &self,
        entry: &strand::Entry,
        calls: &mut BTreeMap<String, (String, String)>,
        receipts: &BTreeMap<String, String>,
    ) -> Result<Option<Item>, String> {
        match entry.kind {
            strand::Target::Message => self.message(&entry.target, receipts).await,
            strand::Target::Thinking => {
                let span = self
                    .store
                    .thinking(&entry.target)
                    .await?
                    .ok_or_else(|| format!("thinking {} missing", entry.target))?;
                Ok(reasoned(span))
            }
            strand::Target::Call => self.call(&entry.target, calls).await,
            strand::Target::Result => self.reply(&entry.target, calls).await,
            strand::Target::Compact => Err("compact cannot be a strand occurrence".to_string()),
        }
    }

    async fn message(
        &self,
        target: &str,
        receipts: &BTreeMap<String, String>,
    ) -> Result<Option<Item>, String> {
        let placed = self
            .store
            .message(target)
            .await?
            .ok_or_else(|| format!("message {target} missing"))?;
        let item = projected(&placed);
        Ok(match receipts.get(target) {
            Some(inbox) => addressed(item, inbox),
            None => item,
        })
    }

    async fn call(
        &self,
        target: &str,
        calls: &mut BTreeMap<String, (String, String)>,
    ) -> Result<Option<Item>, String> {
        let call = self
            .store
            .call(target)
            .await?
            .ok_or_else(|| format!("tool call {target} missing"))?;
        called(call, calls).map(Some)
    }

    async fn reply(
        &self,
        target: &str,
        calls: &mut BTreeMap<String, (String, String)>,
    ) -> Result<Option<Item>, String> {
        let reply = self
            .store
            .reply(target)
            .await?
            .ok_or_else(|| format!("tool result {target} missing"))?;
        let (wire, created) = match calls.remove(&reply.call) {
            Some((wire, created)) => (wire, Some(created)),
            None => {
                let call = self
                    .store
                    .call(&reply.call)
                    .await?
                    .ok_or_else(|| format!("tool call {} missing", reply.call))?;
                (call.call.unwrap_or(call.id), None)
            }
        };
        replied(reply, wire, created).map(Some)
    }
}

fn reasoned(span: thinking::Span) -> Option<Item> {
    span.round.map(|round| match round.continuation {
        Some(state) => Item::Continuation(*state),
        None => Item::Boundary,
    })
}

fn called(
    call: santi_model::tool::Call,
    calls: &mut BTreeMap<String, (String, String)>,
) -> Result<Item, String> {
    let raw = serde_json::to_string(&call.arguments).map_err(|error| error.to_string())?;
    let wire = call.call.unwrap_or_else(|| call.id.clone());
    calls.insert(call.id, (wire.clone(), call.created));
    Ok(Item::Call {
        call: wire,
        name: call.tool,
        raw,
    })
}

fn replied(
    reply: santi_model::tool::Reply,
    wire: String,
    created: Option<String>,
) -> Result<Item, String> {
    let output = serde_json::to_string(&json!({
        "ok": reply.error.is_none(),
        "output": reply.output,
        "error": reply.error,
        "timing": timing::reported(created.as_deref(), &reply.created),
    }))
    .map_err(|error| error.to_string())?;
    Ok(Item::Output { call: wire, output })
}

fn spoken(content: &str) -> &str {
    let mut rest = content;
    loop {
        let (line, tail) = rest.split_once('\n').unwrap_or((rest, ""));
        if !headed(line) {
            return rest;
        }
        rest = tail;
    }
}

fn headed(line: &str) -> bool {
    line.trim()
        .strip_prefix("[message ")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|id| {
            !id.is_empty() && !id.contains(|c: char| c.is_whitespace() || c == '[' || c == ']')
        })
}

pub(crate) fn projected(placed: &message::Placed) -> Option<Item> {
    let role = match (&placed.message.role, &placed.message.kind) {
        (message::Role::Soul, _) => "assistant",
        (message::Role::System, message::Kind::Text) => "user",
        (message::Role::System, message::Kind::System) => "system",
    };
    let rendered = placed.message.content.rendered();
    let content = match placed.message.role {
        message::Role::Soul => spoken(&rendered),
        message::Role::System => rendered.as_str(),
    };
    (!content.trim().is_empty()).then(|| Item::Message {
        role: role.to_string(),
        content: match placed.message.role {
            message::Role::Soul => content.to_string(),
            message::Role::System => format!("[message {}]\n{content}", placed.message.id),
        },
    })
}

fn addressed(item: Option<Item>, inbox: &str) -> Option<Item> {
    item.map(|item| match item {
        Item::Message { role, content } => Item::Message {
            role,
            content: content.replacen('\n', &format!("\n[reply {inbox}]\n"), 1),
        },
        other => other,
    })
}
