use super::super::decode;
use super::{BATCH, Reader, Store, keys, need, read};
use santi_model::tool;
use std::collections::BTreeMap;

impl Store {
    pub async fn invocations(&self, tags: &[&str]) -> Result<BTreeMap<String, tool::Call>, String> {
        let reader = Reader(self);
        let rows = reader.tagged("ToolCall", tags).await?;
        let turns = reader
            .rows("Turn", "id", &keys(rows.values(), "turn")?)
            .await?;
        rows.values()
            .map(|row| {
                let turn = need(&turns, "Turn", read::int(row, "turn")?)?;
                let call = decode::called(row, read::text(turn, "tag")?.to_string())?;
                Ok((call.id.clone(), call))
            })
            .collect()
    }

    pub async fn calls(&self, strand: &str) -> Result<Vec<tool::Call>, String> {
        let reader = Reader(self);
        let entries = reader.entries(strand, "tool_call").await?;
        let mut calls = Vec::with_capacity(entries.len());
        for chunk in entries.chunks(BATCH) {
            let rows = reader
                .rows("ToolCall", "id", &keys(chunk.iter(), "call")?)
                .await?;
            let turns = reader
                .rows("Turn", "id", &keys(rows.values(), "turn")?)
                .await?;
            for entry in chunk {
                let row = need(&rows, "ToolCall", read::int(entry, "call")?)?;
                let turn = need(&turns, "Turn", read::int(row, "turn")?)?;
                calls.push(decode::called(row, read::text(turn, "tag")?.to_string())?);
            }
        }
        Ok(calls)
    }
}
