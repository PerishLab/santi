use super::render::{Range, condensed};
use santi_estate::Store;
use santi_model::{budget, compact, strand};
use std::collections::HashMap;

pub(super) struct Preview<'a> {
    pub(super) compact: compact::Compact,
    pub(super) range: Range,
    pub(super) absorbed: &'a [String],
}

pub(super) struct Overlay {
    pub(super) from: i64,
    pub(super) to: i64,
    pub(super) content: String,
}

pub(super) async fn build(
    store: &Store,
    strand: &str,
    entries: &[strand::Entry],
    preview: Option<Preview<'_>>,
) -> Result<(Vec<Overlay>, Vec<budget::Slot>), String> {
    let seats = entries
        .iter()
        .map(|entry| (entry.target.as_str(), entry.seq))
        .collect::<HashMap<_, _>>();
    let mut overlays = Vec::new();
    let mut slots = Vec::new();
    for compact in store.compacts(strand).await? {
        if preview
            .as_ref()
            .is_some_and(|preview| preview.absorbed.contains(&compact.id))
        {
            continue;
        }
        let from = seat(&seats, &compact.head)?;
        let to = seat(&seats, &compact.last)?;
        overlays.push(Overlay {
            from,
            to,
            content: condensed(
                &compact,
                Range {
                    from,
                    to,
                    collapsed: to.saturating_sub(from).saturating_add(1),
                },
            ),
        });
        slots.push(budget::Slot {
            from,
            to,
            compact: compact.id,
            bytes: compact.summary.len() as i64,
        });
    }
    if let Some(preview) = preview {
        overlays.push(Overlay {
            from: preview.range.from,
            to: preview.range.to,
            content: condensed(&preview.compact, preview.range),
        });
    }
    overlays.sort_by(|left, right| {
        left.from
            .cmp(&right.from)
            .then_with(|| left.to.cmp(&right.to))
    });
    Ok((overlays, slots))
}

fn seat(seats: &HashMap<&str, i64>, message: &str) -> Result<i64, String> {
    seats
        .get(message)
        .copied()
        .ok_or_else(|| format!("compact boundary {message} missing from strand"))
}
