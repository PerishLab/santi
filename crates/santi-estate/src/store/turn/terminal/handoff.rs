use super::success::{Completion, Finish};
use super::{Store, read};

impl Store {
    pub async fn handoff(
        &self,
        draft: Finish<'_>,
        inbox: crate::store::Arrival<'_>,
    ) -> Result<Completion, String> {
        let tag = draft.turn.to_string();
        let event = self
            .core
            .batch(async |tx| complete(tx, draft, &inbox).await)
            .await
            .map_err(read::error)?;
        let turn = self
            .turn(&tag)
            .await?
            .ok_or_else(|| "completed turn missing".to_string())?;
        Ok(Completion { turn, event })
    }
}

pub(in crate::store::turn) async fn complete(
    tx: &mut keel::Tx<'_, keel::adapt::db::Sqlite>,
    draft: Finish<'_>,
    inbox: &crate::store::Arrival<'_>,
) -> Result<Option<santi_model::event::Event>, keel::adapt::Error> {
    let turn = check(tx, draft.turn, inbox.strand).await?;
    if inbox
        .source
        .is_some_and(|source| source.kind == santi_model::budget::HANDOFF)
    {
        exchanged(tx, turn).await?;
    }
    let content = serde_json::to_string(inbox.content)
        .map_err(|error| keel::adapt::Error::Adapt(error.to_string()))?;
    let metadata = inbox
        .source
        .and_then(|source| source.metadata.as_ref())
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| keel::adapt::Error::Adapt(error.to_string()))?;
    let event = super::success::finish(tx, draft).await?;
    crate::store::inbox::write::insert(
        tx,
        crate::store::inbox::write::Acceptance {
            draft: inbox,
            gate: 500,
            content: &content,
            metadata: metadata.as_deref(),
        },
    )
    .await?;
    Ok(event)
}

pub(in crate::store::turn) async fn check(
    tx: &mut keel::Tx<'_, keel::adapt::db::Sqlite>,
    turn: &str,
    strand: &str,
) -> Result<i64, keel::adapt::Error> {
    let row = super::Reader(tx).admitted(turn).await?;
    let strand = crate::store::read::need(tx, "Strand", "tag", strand).await?;
    if row.int("strand") != Some(strand) {
        return Err(keel::adapt::Error::Adapt(
            "handoff strand differs from turn".into(),
        ));
    }
    Ok(row.key())
}

async fn exchanged(
    tx: &mut keel::Tx<'_, keel::adapt::db::Sqlite>,
    turn: i64,
) -> Result<(), keel::adapt::Error> {
    use keel::{Op, form};
    let key = turn.to_string();
    let effects = tx
        .ask(&form("StrandEffect").when("turn", Op::Eq, &key))
        .await?;
    for effect in effects.rows() {
        if !matches!(
            effect.text("state"),
            Some("settled_applied" | "settled_not_applied")
        ) {
            return Err(keel::adapt::Error::Adapt(
                "unsettled effect blocks round handoff".into(),
            ));
        }
    }
    let calls = tx.ask(&form("ToolCall").when("turn", Op::Eq, &key)).await?;
    if calls.rows().is_empty() {
        return Err(keel::adapt::Error::Adapt(
            "round handoff requires tool calls".into(),
        ));
    }
    for call in calls.rows() {
        let results = tx
            .ask(&form("ToolResult").when("call", Op::Eq, &call.key().to_string()))
            .await?;
        if results.rows().len() != 1 {
            return Err(keel::adapt::Error::Adapt(
                "incomplete tool exchange blocks round handoff".into(),
            ));
        }
    }
    Ok(())
}
