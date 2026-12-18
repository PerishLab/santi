use crate::service::{Service, Settlement, address::Address};

const REPLIES: usize = 2;

impl Service {
    pub(in crate::service) fn press(&self, turn: &str) {
        self.settlements.lock().unwrap().insert(turn.to_string(), Settlement {
            reason: "context_budget".into(),
            detail: "<system_message>\nkind: context_maintenance\nstate: Call the `compact` tool now. Put the facts needed to continue in its `summary` argument. On success, the runtime completes this turn and schedules continuation.\n</system_message>".into(),
            replies: 0,
            through: None,
        });
    }

    pub(in crate::service) async fn reserve(
        &self,
        strand: &str,
        turn: &str,
        round: usize,
        calls: usize,
    ) -> Result<bool, String> {
        let Some(budget) = self.rationed(strand) else {
            return Ok(false);
        };
        if budget.rounds < 2 || self.settlement(turn).is_some() {
            return Ok(false);
        }
        let usage = self.usage(strand).await?;
        let ceiling = budget.calls - (budget.calls / 8).max(1);
        let output = budget.output - (budget.output / 8).max(1);
        if usage.calls.saturating_add(calls) <= ceiling
            && output.saturating_sub(usage.output) >= calls
        {
            return Ok(false);
        }
        let reason = if usage.calls.saturating_add(calls) > ceiling {
            "calls"
        } else {
            "output"
        };
        let detail = format!(
            "<system_message>\nkind: execution_maintenance\nturn: {turn}\nprovider_round: {round}\nrequested_calls: {calls}\nreason: {reason}\nstate: This tool batch was not admitted into the reserved allowance. Call the `compact` tool now. Put the facts needed to continue in its `summary` argument. On success, the runtime completes this turn and schedules continuation.\n</system_message>"
        );
        self.settlements.lock().unwrap().insert(
            turn.to_string(),
            Settlement {
                reason: reason.into(),
                detail,
                replies: 0,
                through: None,
            },
        );
        Ok(true)
    }

    pub(in crate::service) fn settlement(&self, turn: &str) -> Option<String> {
        self.settlements
            .lock()
            .unwrap()
            .get(turn)
            .map(|state| state.detail.clone())
    }

    pub(in crate::service) fn restricted(&self, turn: &str) -> bool {
        self.reason(turn).as_deref() == Some("context_budget")
            && self.pinned(turn).is_ok_and(|provider| {
                provider
                    .window()
                    .is_some_and(|(_, w, _)| w.mode == crate::budget::Mode::Enforce)
            })
    }

    pub(in crate::service) fn through(&self, turn: &str) -> Option<i64> {
        self.settlements.lock().unwrap().get(turn)?.through
    }

    pub(in crate::service) fn freeze(&self, turn: &str, through: i64) {
        if let Some(state) = self.settlements.lock().unwrap().get_mut(turn) {
            state.through = Some(through);
        }
    }

    pub(in crate::service) fn replied(&self, turn: &str) -> bool {
        let mut settlements = self.settlements.lock().unwrap();
        match settlements.get_mut(turn) {
            Some(state) if state.reason == "context_budget" && state.replies < REPLIES => {
                state.replies += 1;
                true
            }
            _ => false,
        }
    }

    pub(in crate::service) fn reason(&self, turn: &str) -> Option<String> {
        self.settlements
            .lock()
            .unwrap()
            .get(turn)
            .map(|state| state.reason.clone())
    }

    pub(in crate::service) fn unsettle(&self, turn: &str) {
        self.settlements.lock().unwrap().remove(turn);
    }

    pub(in crate::service) async fn boundary(
        &self,
        Address { strand, turn }: Address<&str>,
        round: usize,
        provider: &dyn santi_provider::Provider,
        projection: &mut crate::assembly::timeline::Projection,
    ) -> Result<bool, String> {
        if self.settlement(turn).is_some() {
            return Ok(false);
        }
        let enabled = self.rationed(strand).is_some_and(|budget| budget.handoff);
        if enabled && self.probe(strand, provider, projection).await? {
            self.press(turn);
            return Ok(false);
        }
        let handoff = self.settling(strand, turn, round).await?;
        if !enabled
            && self.settlement(turn).is_none()
            && self.probe(strand, provider, projection).await?
        {
            self.press(turn);
        }
        Ok(handoff)
    }

    pub(in crate::service) async fn settling(
        &self,
        strand: &str,
        turn: &str,
        round: usize,
    ) -> Result<bool, String> {
        let Some(budget) = self.rationed(strand) else {
            return Ok(false);
        };
        if budget.rounds < 2 || self.settlement(turn).is_some() {
            return Ok(false);
        }
        let usage = self.usage(strand).await?;
        let due = round > budget.rounds - (budget.rounds / 8).max(1);
        let reason = if due && !budget.handoff {
            Some("provider_rounds")
        } else if usage.calls >= budget.calls - (budget.calls / 8).max(1) {
            Some("calls")
        } else if usage.output >= budget.output - (budget.output / 8).max(1) {
            Some("output")
        } else if due {
            return Ok(true);
        } else {
            None
        };
        if let Some(reason) = reason {
            let detail = format!(
                "<system_message>\nkind: execution_maintenance\nturn: {turn}\nreason: {reason}\nprovider_round: {round}\nprovider_round_limit: {}\ncalls: {}\noutput_bytes: {}\nstate: Call the `compact` tool now. Put the facts needed to continue in its `summary` argument. On success, the runtime completes this turn and schedules continuation.\n</system_message>",
                budget.rounds, usage.calls, usage.output
            );
            self.settlements.lock().unwrap().insert(
                turn.to_string(),
                Settlement {
                    reason: reason.into(),
                    detail,
                    replies: 0,
                    through: None,
                },
            );
        }
        Ok(false)
    }
}
