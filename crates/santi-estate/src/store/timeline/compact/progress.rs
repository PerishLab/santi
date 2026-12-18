use super::{
    Limits, Store, read,
    scope::{self, Scope},
};
use keel::{
    Op, Tx,
    adapt::{Error, db::Sqlite},
    form,
};
use santi_model::compact;
use serde_json::Value;

impl Store {
    pub async fn recoverable(
        &self,
        strand: &str,
        through: Option<i64>,
        limits: Limits,
    ) -> Result<Option<i64>, String> {
        self.core
            .batch(async |tx| {
                let mut scope = scope::load(tx, strand).await?;
                let end = match through {
                    Some(end) => end,
                    None => scope.frontier(tx, strand).await?,
                };
                scope.restrict(end);
                Ok(scope.remaining(limits).then_some(end))
            })
            .await
            .map_err(read::error)
    }

    pub async fn archive(
        &self,
        strand: &str,
        through: Option<i64>,
    ) -> Result<Option<compact::Range>, String> {
        self.core
            .batch(async |tx| {
                let mut scope = scope::load(tx, strand).await?;
                if let Some(end) = through {
                    scope.restrict(end);
                }
                Ok(scope.settled().ok())
            })
            .await
            .map_err(read::error)
    }
}

impl Scope {
    async fn frontier(&self, tx: &mut Tx<'_, Sqlite>, strand: &str) -> Result<i64, Error> {
        let mut end = self.boundaries.last().map_or(0, |entry| entry.sequence);
        let key = read::need(tx, "Strand", "tag", strand).await?;
        let pending = tx
            .ask(
                &form("StrandInbox")
                    .when("strand", Op::Eq, &key.to_string())
                    .when("source_type", Op::Eq, "execution_pause"),
            )
            .await?;
        for row in pending.rows() {
            if let Some(metadata) = row.text("source_metadata")
                && let Some(limit) = decode(metadata)?["through"].as_i64()
            {
                end = end.min(limit);
            }
        }
        for entry in self
            .boundaries
            .iter()
            .rev()
            .take_while(|entry| entry.message)
        {
            let message = read::need(tx, "Message", "tag", &entry.tag).await?;
            let event = tx
                .one(
                    &form("MessageEvent")
                        .when("message", Op::Eq, &message.to_string())
                        .when("action", Op::Eq, "insert"),
                )
                .await?;
            let Some(payload) = event.as_ref().and_then(|row| row.text("payload")) else {
                break;
            };
            let data = decode(payload)?;
            if data["kind"] != "inbox_drain" {
                break;
            }
            let source = &data["source"];
            if source["type"] == "execution_pause"
                && let Some(limit) = source["metadata"]["through"].as_i64()
            {
                end = end.min(limit);
            }
        }
        Ok(end)
    }

    pub(super) fn restrict(&mut self, end: i64) {
        self.boundaries.retain(|entry| entry.sequence <= end);
    }

    fn remaining(&self, limits: Limits) -> bool {
        if self.spans.len() > limits.slots
            || self.spans.iter().map(|span| span.bytes).sum::<usize>() > limits.settled
        {
            return true;
        }
        let latest = self.latest();
        let candidates = self
            .boundaries
            .iter()
            .filter(|entry| entry.fixed && Some(entry.sequence) != latest)
            .map(|entry| entry.sequence)
            .filter(|at| {
                !self
                    .spans
                    .iter()
                    .any(|span| span.from <= *at && *at <= span.to)
            })
            .collect::<Vec<_>>();
        self.available(&candidates).is_some()
    }

    pub(super) fn progress(
        &self,
        range: &compact::Range,
        summary: &str,
        limits: Limits,
    ) -> Result<(), String> {
        let from = self
            .boundaries
            .iter()
            .find(|entry| entry.tag == range.head)
            .ok_or("missing maintenance start")?
            .sequence;
        let to = self
            .boundaries
            .iter()
            .find(|entry| entry.tag == range.last)
            .ok_or("missing maintenance end")?
            .sequence;
        if self.latest().is_some_and(|at| from <= at && at <= to) {
            return Err("[compact.live] keep the latest message preceding maintenance".into());
        }
        if let Some(span) = self
            .spans
            .iter()
            .find(|span| span.from <= from && to <= span.to)
            && !(self.spans.iter().map(|s| s.bytes).sum::<usize>() > limits.settled
                && summary.trim().len() < span.bytes)
        {
            return Err(
                "[compact.progress] include unarchived history or merge adjacent slots".into(),
            );
        }
        Ok(())
    }
}

fn decode(text: &str) -> Result<Value, Error> {
    serde_json::from_str(text).map_err(|error| Error::Adapt(error.to_string()))
}
