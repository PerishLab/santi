use super::{Store, outcome, read, span};
use crate::store::timeline::round;
use keel::{Pack, Row, form};
use santi_model::thinking;
use std::collections::{BTreeMap, BTreeSet};

struct Reader<'a>(&'a Store);

impl Store {
    pub async fn segments(&self, tags: &[&str]) -> Result<Vec<thinking::Span>, String> {
        if tags.is_empty() {
            return Ok(Vec::new());
        }
        if tags.len() > 128 {
            return Err("invalid thinking batch size".into());
        }
        let reader = Reader(self);
        let pack = reader.rows("ThinkingSpan", "tag", tags).await?;
        let mut spans = BTreeMap::new();
        let mut owners = BTreeSet::new();
        let mut keys = Vec::new();
        for row in pack.rows() {
            let tag = read::text(row, "tag")?;
            if spans.insert(tag, row).is_some() {
                return Err(format!("duplicate thinking tag {tag}"));
            }
            owners.insert(read::int(row, "turn")?.to_string());
            keys.push(row.key().to_string());
        }
        if keys.is_empty() {
            return Err(format!("thinking {} missing", tags[0]));
        }
        let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
        let owners = owners.iter().map(String::as_str).collect::<Vec<_>>();
        let complete = reader.rows("ThinkingCompletion", "thinking", &keys).await?;
        let failed = reader.rows("ThinkingFailure", "thinking", &keys).await?;
        let turns = reader.rows("Turn", "id", &owners).await?;
        let rounds = reader.rows("Round", "thinking", &keys).await?;
        let complete = index(&complete, "thinking")?;
        let failed = index(&failed, "thinking")?;
        let turns = index(&turns, "id")?;
        let rounds = index(&rounds, "thinking")?;
        let mut result = Vec::with_capacity(tags.len());
        for &tag in tags {
            let row = spans
                .get(tag)
                .ok_or_else(|| format!("thinking {tag} missing"))?;
            let key = row.key();
            let outcome = outcome(complete.get(&key).copied(), failed.get(&key).copied())?;
            let owner = read::int(row, "turn")?;
            let turn = turns
                .get(&owner)
                .ok_or_else(|| format!("Turn {owner} missing"))?;
            let mut span = span(
                row,
                tag.to_string(),
                read::text(turn, "tag")?.to_string(),
                outcome,
            )?;
            span.round = rounds.get(&key).copied().map(round::decode).transpose()?;
            result.push(span);
        }
        Ok(result)
    }
}

impl Reader<'_> {
    async fn rows(&self, unit: &str, field: &str, keys: &[&str]) -> Result<Pack, String> {
        self.0
            .core
            .ask(&form(unit).any(field, keys))
            .await
            .map_err(read::error)
    }
}

fn index<'a>(pack: &'a Pack, field: &str) -> Result<BTreeMap<i64, &'a Row>, String> {
    let mut rows = BTreeMap::new();
    for row in pack.rows() {
        let key = if field == "id" {
            row.key()
        } else {
            read::int(row, field)?
        };
        if rows.insert(key, row).is_some() {
            return Err(format!("duplicate {field} relation {key}"));
        }
    }
    Ok(rows)
}
