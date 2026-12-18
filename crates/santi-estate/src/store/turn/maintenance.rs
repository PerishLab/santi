use super::{Store, read, terminal};
use crate::store::{Arrival, Finish, Limits};
use keel::{
    Tx,
    adapt::{Error, db::Sqlite},
};
use santi_model::{compact, event, tool};

pub enum Attempt {
    Compact(Box<compact::Exec>),
    Query(serde_json::Value),
    Rejected(String),
}

pub struct Invocation {
    pub call: tool::Call,
    pub result: String,
    pub attempt: Attempt,
    pub limit: Option<usize>,
}

pub struct Maintenance<'a> {
    pub calls: &'a [Invocation],
    pub limits: Limits,
    pub completion: Finish<'a>,
    pub inbox: Arrival<'a>,
}

pub struct Settlement {
    pub calls: Vec<tool::Call>,
    pub replies: Vec<tool::Reply>,
    pub completed: bool,
    pub event: Option<event::Event>,
}

impl Store {
    pub async fn maintain(&self, draft: Maintenance<'_>) -> Result<Settlement, String> {
        self.core
            .batch(async |tx| {
                terminal::check(tx, draft.completion.turn, draft.inbox.strand).await?;
                let mut calls = Vec::with_capacity(draft.calls.len());
                let mut replies = Vec::with_capacity(draft.calls.len());
                let mut compacted = false;
                let through = draft
                    .inbox
                    .source
                    .filter(|s| s.kind == "execution_pause")
                    .and_then(|s| s.metadata.as_ref())
                    .and_then(|data| data["through"].as_i64());
                for invocation in draft.calls {
                    if invocation.call.turn != draft.completion.turn {
                        return Err(Error::Adapt("maintenance call differs from turn".into()));
                    }
                    let arguments = serde_json::to_string(&invocation.call.arguments)
                        .map_err(|error| Error::Adapt(error.to_string()))?;
                    crate::store::tool::call(
                        tx,
                        crate::store::Call {
                            tag: &invocation.call.id,
                            turn: &invocation.call.turn,
                            tool: &invocation.call.tool,
                            arguments: &invocation.call.arguments,
                            created: &invocation.call.created,
                        },
                        invocation.call.call.as_deref(),
                        &arguments,
                    )
                    .await?;
                    let result =
                        applied(tx, draft.inbox.strand, invocation, (draft.limits, through))
                            .await?;
                    compacted |= invocation.call.tool == "compact" && result.is_ok();
                    let reply = replied(tx, invocation, result).await?;
                    calls.push(invocation.call.clone());
                    replies.push(reply);
                }
                let event = if compacted {
                    terminal::handoff(tx, draft.completion, &draft.inbox).await?
                } else {
                    None
                };
                Ok(Settlement {
                    calls,
                    replies,
                    completed: compacted,
                    event,
                })
            })
            .await
            .map_err(read::error)
    }
}

async fn applied(
    tx: &mut Tx<'_, Sqlite>,
    strand: &str,
    invocation: &Invocation,
    policy: (Limits, Option<i64>),
) -> Result<Result<serde_json::Value, String>, Error> {
    let request = match &invocation.attempt {
        Attempt::Compact(request) => {
            if invocation.call.tool != "compact" {
                return Err(Error::Adapt(
                    "maintenance compact differs from call tool".into(),
                ));
            }
            request
        }
        Attempt::Query(value) => {
            if invocation.call.tool != "query" {
                return Err(Error::Adapt(
                    "maintenance query differs from call tool".into(),
                ));
            }
            return Ok(Ok(value.clone()));
        }
        Attempt::Rejected(error) => return Ok(Err(error.clone())),
    };
    if request.dry || request.capsule.is_some() {
        return Ok(Err(
            "maintenance compact accepts summary, range and absorb".into()
        ));
    }
    let bounds = crate::store::timeline::compact::selected(tx, strand, request, policy).await?;
    let choice = match bounds {
        Ok(choice) => choice,
        Err(error) => return Ok(Err(error)),
    };
    let tag = santi_model::tag("compact");
    let mut report = crate::store::timeline::compact::create(
        tx,
        &crate::store::Compact {
            tag: &tag,
            strand,
            head: &choice.range.head,
            last: &choice.range.last,
            summary: request.summary.trim(),
            metadata: None,
            expected: None,
            created: &invocation.call.created,
        },
        None,
    )
    .await?;
    report.requested = choice.requested;
    Ok(Ok(
        serde_json::to_value(report).map_err(|error| Error::Adapt(error.to_string()))?
    ))
}

async fn replied(
    tx: &mut Tx<'_, Sqlite>,
    invocation: &Invocation,
    result: Result<serde_json::Value, String>,
) -> Result<tool::Reply, Error> {
    let (output, error) = match result {
        Ok(report) => (Some(crate::store::bounded(report, invocation.limit)), None),
        Err(error) => (None, Some(crate::store::curbed(error, invocation.limit))),
    };
    let serialized = output
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| Error::Adapt(error.to_string()))?;
    crate::store::tool::reply(
        tx,
        crate::store::Reply {
            tag: &invocation.result,
            call: &invocation.call.id,
            output: output.as_ref(),
            error: error.as_deref(),
            created: &invocation.call.created,
        },
        serialized.as_deref(),
    )
    .await?;
    Ok(tool::Reply {
        id: invocation.result.clone(),
        call: invocation.call.id.clone(),
        output,
        error,
        created: invocation.call.created.clone(),
    })
}
