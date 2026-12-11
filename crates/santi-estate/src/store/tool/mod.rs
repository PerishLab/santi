use super::{Store, read, write};
use keel::{Op, Rank, form};
use santi_model::tool;

pub struct Call<'a> {
    pub tag: &'a str,
    pub turn: &'a str,
    pub tool: &'a str,
    pub arguments: &'a serde_json::Value,
    pub created: &'a str,
}

#[derive(Clone, Copy)]
pub struct Reply<'a> {
    pub tag: &'a str,
    pub call: &'a str,
    pub output: Option<&'a serde_json::Value>,
    pub error: Option<&'a str>,
    pub created: &'a str,
}

mod bound;
mod tally;
pub use bound::{bounded, curbed};

mod decode;
mod history;
#[cfg(test)]
mod tests;

pub use tally::{Spent, Tally};

impl Store {
    pub async fn calling(&self, draft: Call<'_>) -> Result<tool::Call, String> {
        let tag = draft.tag.to_string();
        let arguments =
            serde_json::to_string(draft.arguments).map_err(|error| error.to_string())?;
        self.core
            .batch(async |tx| call(tx, draft, None, &arguments).await)
            .await
            .map_err(read::error)?;
        self.call(&tag)
            .await?
            .ok_or_else(|| "created tool call missing".to_string())
    }

    pub async fn call(&self, tag: &str) -> Result<Option<tool::Call>, String> {
        let Some(row) = read::one(&self.core, "ToolCall", "tag", tag).await? else {
            return Ok(None);
        };
        decode::call(self, &row).await.map(Some)
    }

    pub async fn called(&self, turn: &str) -> Result<Vec<tool::Call>, String> {
        let turn = read::one(&self.core, "Turn", "tag", turn)
            .await?
            .ok_or_else(|| "turn not found".to_string())?;
        let rows = self
            .core
            .ask(
                &form("ToolCall")
                    .when("turn", Op::Eq, &turn.key().to_string())
                    .order("created", Rank::Asc)
                    .order("tag", Rank::Asc),
            )
            .await
            .map_err(read::error)?;
        let mut calls = Vec::with_capacity(rows.rows().len());
        for row in rows.rows() {
            calls.push(decode::call(self, row).await?);
        }
        Ok(calls)
    }

    pub async fn replying(&self, draft: Reply<'_>) -> Result<tool::Reply, String> {
        let output = draft
            .output
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| error.to_string())?;
        self.core
            .batch(async |tx| reply(tx, draft, output.as_deref()).await)
            .await
            .map_err(read::error)?;
        self.reply(draft.tag)
            .await?
            .ok_or_else(|| "created tool reply missing".to_string())
    }

    pub async fn reply(&self, tag: &str) -> Result<Option<tool::Reply>, String> {
        let Some(row) = read::one(&self.core, "ToolResult", "tag", tag).await? else {
            return Ok(None);
        };
        decode::reply(self, &row).await.map(Some)
    }

    pub async fn replied(&self, turn: &str) -> Result<Vec<tool::Reply>, String> {
        let calls = self.called(turn).await?;
        let mut replies = Vec::new();
        for call in calls {
            let Some(row) = read::one(&self.core, "ToolCall", "tag", &call.id).await? else {
                return Err(format!("tool call {} missing", call.id));
            };
            let rows = self
                .core
                .ask(
                    &form("ToolResult")
                        .when("call", Op::Eq, &row.key().to_string())
                        .order("created", Rank::Asc)
                        .order("tag", Rank::Asc),
                )
                .await
                .map_err(read::error)?;
            for row in rows.rows() {
                replies.push(decode::reply(self, row).await?);
            }
        }
        replies.sort_by(|left, right| {
            left.created
                .cmp(&right.created)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(replies)
    }
}

pub(in crate::store) async fn call(
    tx: &mut keel::Tx<'_, keel::adapt::db::Sqlite>,
    draft: Call<'_>,
    call_id: Option<&str>,
    arguments: &str,
) -> Result<(), keel::adapt::Error> {
    let turn = tx
        .one(&form("Turn").when("tag", Op::Eq, draft.turn))
        .await?
        .ok_or_else(|| keel::adapt::Error::Missing(draft.turn.into()))?;
    let strand = turn
        .int("strand")
        .ok_or_else(|| keel::adapt::Error::Adapt("turn strand missing".into()))?;
    let strand = tx
        .one(&form("Strand").when("id", Op::Eq, &strand.to_string()))
        .await?
        .ok_or_else(|| keel::adapt::Error::Missing("turn strand".into()))?;
    let turn = turn.key().to_string();
    let mut fields = vec![
        ("tag", draft.tag),
        ("tool", draft.tool),
        ("arguments", arguments),
        ("created", draft.created),
        ("turn", turn.as_str()),
    ];
    if let Some(call_id) = call_id {
        fields.push(("call", call_id));
    }
    let call = tx.put("ToolCall", &fields).await?;
    write::append(
        tx,
        write::Entry::new(&strand, "tool_call", call, draft.created),
    )
    .await?;
    Ok(())
}

pub(in crate::store) async fn reply(
    tx: &mut keel::Tx<'_, keel::adapt::db::Sqlite>,
    draft: Reply<'_>,
    output: Option<&str>,
) -> Result<(), keel::adapt::Error> {
    if output.is_some() == draft.error.is_some() {
        return Err(keel::adapt::Error::Adapt(
            "tool reply needs exactly one outcome".into(),
        ));
    }
    let call = tx
        .one(&form("ToolCall").when("tag", Op::Eq, draft.call))
        .await?
        .ok_or_else(|| keel::adapt::Error::Missing(draft.call.into()))?;
    let turn = call
        .int("turn")
        .ok_or_else(|| keel::adapt::Error::Adapt("call turn missing".into()))?;
    let turn = tx
        .one(&form("Turn").when("id", Op::Eq, &turn.to_string()))
        .await?
        .ok_or_else(|| keel::adapt::Error::Missing("call turn".into()))?;
    let strand = turn
        .int("strand")
        .ok_or_else(|| keel::adapt::Error::Adapt("turn strand missing".into()))?;
    let strand = tx
        .one(&form("Strand").when("id", Op::Eq, &strand.to_string()))
        .await?
        .ok_or_else(|| keel::adapt::Error::Missing("turn strand".into()))?;
    let result = tx
        .put(
            "ToolResult",
            &[
                ("tag", draft.tag),
                ("created", draft.created),
                ("call", &call.key().to_string()),
            ],
        )
        .await?;
    match (output, draft.error) {
        (Some(output), None) => {
            tx.put(
                "ToolOutput",
                &[("output", output), ("result", &result.to_string())],
            )
            .await?;
        }
        (None, Some(error)) => {
            tx.put(
                "ToolFailure",
                &[("error", error), ("result", &result.to_string())],
            )
            .await?;
        }
        _ => unreachable!("tool reply outcome was validated"),
    }
    write::append(
        tx,
        write::Entry::new(&strand, "tool_result", result, draft.created),
    )
    .await?;
    Ok(())
}
