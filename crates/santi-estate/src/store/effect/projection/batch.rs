use super::{Identity, Store, project, read};
use keel::{Row, form};
use santi_model::effect;
use std::collections::{BTreeMap, BTreeSet};

type Tags = BTreeMap<i64, Result<String, String>>;

pub(super) struct Links {
    turns: BTreeMap<i64, Row>,
    calls: Tags,
    strands: Tags,
}

impl Links {
    pub(super) async fn load(store: &Store, rows: &[Row]) -> Result<Self, String> {
        let turns = fetch(store, "Turn", keys(rows.iter(), "turn"), Row::clone).await?;
        let calls = fetch(store, "ToolCall", keys(rows.iter(), "call"), tag).await?;
        let strands = fetch(store, "Strand", keys(turns.values(), "strand"), tag).await?;
        Ok(Self {
            turns,
            calls,
            strands,
        })
    }

    pub(super) fn decode(&self, row: &Row) -> Result<effect::Effect, String> {
        let turn = self
            .turns
            .get(&read::int(row, "turn")?)
            .ok_or_else(|| "effect turn missing".to_string())?;
        let call = row
            .int("call")
            .map(|key| related(&self.calls, "ToolCall", key))
            .transpose()?;
        let identity = Identity {
            id: read::text(row, "tag")?.to_string(),
            strand: related(&self.strands, "Strand", read::int(turn, "strand")?)?,
            call,
        };
        project(row, turn, identity)
    }
}

fn keys<'a>(rows: impl Iterator<Item = &'a Row>, field: &str) -> BTreeSet<i64> {
    rows.filter_map(|row| row.int(field)).collect()
}

async fn fetch<T>(
    store: &Store,
    unit: &str,
    keys: BTreeSet<i64>,
    value: impl Fn(&Row) -> T,
) -> Result<BTreeMap<i64, T>, String> {
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    let keys = keys.iter().map(i64::to_string).collect::<Vec<_>>();
    let held = keys.iter().map(String::as_str).collect::<Vec<_>>();
    let pack = store
        .core
        .ask(&form(unit).any("id", &held))
        .await
        .map_err(read::error)?;
    Ok(pack
        .rows()
        .iter()
        .map(|row| (row.key(), value(row)))
        .collect())
}

fn tag(row: &Row) -> Result<String, String> {
    read::text(row, "tag").map(str::to_string)
}

fn related(tags: &Tags, unit: &str, key: i64) -> Result<String, String> {
    tags.get(&key)
        .ok_or_else(|| format!("{unit} {key} missing"))?
        .clone()
}
