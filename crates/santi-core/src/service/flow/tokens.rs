mod route;
use crate::{
    budget,
    service::{Service, tools},
};
use budget::{Stage, Tokens, Window};
use santi_provider::{Provider, Request};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Offer {
    Ordinary,
    Maintenance,
    Other,
}

impl Offer {
    fn selected(request: &Request) -> Self {
        match request.tools.as_deref() {
            Some(held) if held == tools::tools() => Self::Ordinary,
            Some(held) if held == tools::maintenance() => Self::Maintenance,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Report {
    input: u64,
    excess: Option<&'static str>,
}

struct Credit {
    input: u64,
    delta: u64,
    basis: &'static str,
}

#[derive(Clone)]
pub(in crate::service) struct Sample {
    prefix: [u8; 32],
    count: usize,
    tools: Option<(Offer, [u8; 32])>,
    settlement: Option<[u8; 32]>,
    retained: u64,
    bytes: u64,
    input: Result<Report, &'static str>,
}

impl Sample {
    fn credit(&self, current: &Sample) -> Result<Credit, &'static str> {
        let (kept, basis) = match (self.tools, current.tools) {
            (Some((Offer::Ordinary, _)), Some((Offer::Maintenance, _))) => {
                (self.retained, "reported_input_plus_maintenance")
            }
            (prior, next) if self.settlement.is_some() => {
                if prior != next || self.settlement != current.settlement {
                    return Err("projection_changed");
                }
                (self.retained, "reported_input_plus_maintenance")
            }
            (prior, next) if prior == next => (self.bytes, "reported_input_plus_bytes"),
            _ => return Err("projection_changed"),
        };
        let delta = current
            .bytes
            .checked_sub(kept)
            .ok_or("projection_changed")?;
        let report = self.input?;
        Ok(Credit {
            input: report.input,
            delta,
            basis: report.excess.unwrap_or(basis),
        })
    }
}

pub(in crate::service) struct Reading {
    pub(in crate::service) tokens: Tokens,
    sample: Sample,
}

impl Service {
    pub(in crate::service) fn calibrate(
        &self,
        provider: &dyn Provider,
        strand: &str,
        request: &Request,
    ) -> Option<Reading> {
        self.calibrated(provider, strand, request, None)
    }

    pub(in crate::service) fn calibrated(
        &self,
        provider: &dyn Provider,
        strand: &str,
        request: &Request,
        settlement: Option<(&str, &str)>,
    ) -> Option<Reading> {
        let spec = provider.window()?;
        let last = self.samples.lock().unwrap().get(strand).cloned();
        let body = provider.projection(request);
        Some(measure(
            spec,
            body,
            last.as_ref(),
            (
                provider.metadata().budget.is_some(),
                Offer::selected(request),
                settlement,
            ),
        ))
    }

    pub(in crate::service) fn learn(
        &self,
        strand: &str,
        reading: Option<Reading>,
        round: &crate::thinking::Round,
    ) {
        let Some(mut reading) = reading else {
            return;
        };
        reading.sample.input = observed(&reading.tokens, round);
        self.samples
            .lock()
            .unwrap()
            .insert(strand.to_owned(), reading.sample);
    }
}

fn observed(tokens: &Tokens, round: &crate::thinking::Round) -> Result<Report, &'static str> {
    if round
        .model
        .as_ref()
        .is_some_and(|m| m != &tokens.window.model)
    {
        return Err("reported_model_changed");
    }
    let usage = round.usage.as_ref().ok_or("missing_usage")?;
    let input = usage.input.ok_or("missing_input")?;
    if round.incomplete.is_some() || round.code.is_some_and(|c| !(200..300).contains(&c)) {
        return Err("incomplete_response");
    }
    if input < tokens.bytes.div_ceil(16).max(1) {
        return Err("invalid_usage");
    }
    if usage.cached.is_some_and(|c| c > input) || usage.written.is_some_and(|n| n > input) {
        return Err("invalid_cache");
    }
    let excess = if input > tokens.window.capacity {
        Some("reported_input_exceeds_capacity")
    } else if input > tokens.bytes {
        Some("reported_input_exceeds_bytes")
    } else {
        None
    };
    if excess.is_none()
        && let (Some(last), Some(delta)) = (tokens.previous, tokens.delta)
        && (input.saturating_add(64) < last
            || input > last.saturating_add(delta).saturating_add(64))
    {
        return Err("usage_jump");
    }
    Ok(Report { input, excess })
}

fn stage(window: &Window, estimate: u64) -> Stage {
    if estimate > window.ceiling() {
        Stage::Refuse
    } else if estimate >= window.maintain.min(window.ceiling()) {
        Stage::Maintain
    } else if estimate >= window.prepare {
        Stage::Prepare
    } else if estimate >= window.remind {
        Stage::Remind
    } else {
        Stage::Continue
    }
}

fn measure(
    (source, window, key): (&str, &Window, &[u8]),
    body: Option<serde_json::Value>,
    last: Option<&Sample>,
    layout: (bool, Offer, Option<(&str, &str)>),
) -> Reading {
    let (sample, calibration) = projection(key, body, last, layout).unwrap_or({
        (
            Sample {
                prefix: [0; 32],
                count: 0,
                settlement: None,
                retained: 0,
                tools: None,
                bytes: u64::MAX,
                input: Err("unavailable"),
            },
            Err("projection_unavailable"),
        )
    });
    let basis = match &calibration {
        Ok(credit) => credit.basis,
        Err(reason) => *reason,
    };
    let previous = calibration.as_ref().ok().map(|c| c.input);
    let delta = calibration.as_ref().ok().map(|c| c.delta);
    let estimate = calibration
        .as_ref()
        .map_or(sample.bytes, |c| c.input.saturating_add(c.delta));
    Reading {
        tokens: Tokens {
            source: source.into(),
            window: window.clone(),
            ceiling: window.ceiling(),
            estimate,
            bytes: sample.bytes,
            basis: basis.into(),
            previous,
            delta,
            stage: stage(window, estimate),
            archive: None,
        },
        sample,
    }
}

fn instruction(field: &str, detail: &str) -> serde_json::Value {
    match field {
        "input" => {
            serde_json::json!({"role":"system","content":[{"type":"input_text","text":detail}]})
        }
        "messages" => serde_json::json!({"role":"system","content":detail}),
        _ => serde_json::json!({"role":"user","parts":[{"text":detail}]}),
    }
}

fn projection(
    key: &[u8],
    body: Option<serde_json::Value>,
    last: Option<&Sample>,
    (suffix, offer, tail): (bool, Offer, Option<(&str, &str)>),
) -> Option<(Sample, Result<Credit, &'static str>)> {
    let mut body = body?;
    let bytes = serde_json::to_vec(&body).ok()?.len() as u64;
    let field = ["input", "messages", "contents"]
        .into_iter()
        .find(|k| body[*k].is_array())?;
    if suffix {
        body[field].as_array_mut()?.pop()?;
    }
    let mut settlement = None;
    let mut retained = 0;
    if let (Offer::Maintenance, Some((turn, detail))) = (offer, tail)
        && body["tools"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    {
        let expected = instruction(field, detail);
        let items = body[field].as_array_mut()?;
        if items.last() == Some(&expected) {
            items.pop();
            settlement = Some(Sha256::digest(turn).into());
            retained = serde_json::to_vec(&body).ok()?.len() as u64;
        }
    }
    let tools = if offer != Offer::Other
        && body["tools"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    {
        let definitions = body.as_object_mut()?.remove("tools")?;
        Some((
            offer,
            Sha256::digest(serde_json::to_vec(&definitions).ok()?).into(),
        ))
    } else {
        None
    };
    if matches!(tools, Some((Offer::Ordinary, _))) {
        retained = serde_json::to_vec(&body).ok()?.len() as u64;
    }
    let history = body.as_object_mut()?.remove(field)?;
    let items = history.as_array()?;
    let mut hash = Sha256::new();
    hash.update(key);
    hash.update(field);
    hash.update([u8::from(suffix)]);
    serde_json::to_writer(&mut hash, &body).ok()?;
    let mut matched = None;
    for index in 0..=items.len() {
        if let Some(last) = last
            && index == last.count
            && last.prefix == <[u8; 32]>::from(hash.clone().finalize())
        {
            matched = Some(last);
        }
        if let Some(item) = items.get(index) {
            serde_json::to_writer(&mut hash, item).ok()?;
        }
    }
    let sample = Sample {
        prefix: hash.finalize().into(),
        count: items.len(),
        bytes,
        tools,
        settlement,
        retained,
        input: Err("missing_usage"),
    };
    let calibration = match matched {
        Some(last) => last.credit(&sample),
        None if last.is_some() => Err("projection_changed"),
        None => Err("cold"),
    };
    Some((sample, calibration))
}

#[cfg(test)]
mod tests;
