use super::*;

const NORMAL: &str = "Context maintenance offers query and compact. Exceeding the maintenance byte allowance pauses this strand until explicit recovery; inbox input remains stored.";
const REMIND: &str = "Input token reminder. Keep tool output short. Plan a compact summary. Exceeding the maintenance byte allowance pauses this strand; inbox input remains stored.";
const PREPARE: &str = "Prepare to compact settled history. Query slots for a safe range now. Exceeding the maintenance byte allowance pauses this strand; inbox input remains stored.";
const _: () = assert!(NORMAL.len() == REMIND.len() && NORMAL.len() == PREPARE.len());

impl Service {
    pub(in crate::service) fn advise(
        &self,
        turn: &str,
        request: &mut santi_provider::Request,
        tokens: &budget::Tokens,
    ) {
        if tokens.window.mode != budget::Mode::Enforce || self.settlement(turn).is_some() {
            return;
        }
        let hint = match tokens.stage {
            budget::Stage::Remind => REMIND,
            budget::Stage::Prepare => PREPARE,
            _ => return,
        };
        if let Some(santi_provider::Item::Message { role, content }) = request.input.last_mut()
            && role == "system"
            && content.starts_with("<system_message>\nkind: context_budget\n")
        {
            *content = content.replace(NORMAL, hint);
        }
    }

    pub(in crate::service) fn suffix(
        &self,
        provider: &dyn santi_provider::Provider,
        request: &mut santi_provider::Request,
    ) {
        let Some(cap) = self.budget(provider) else {
            return;
        };
        let index = request.input.len();
        request.input.push(santi_provider::Item::Message {
            role: "system".into(),
            content: suffix(0, &cap),
        });
        let used = crate::gauge::gauged(request, provider).total;
        request.input[index] = santi_provider::Item::Message {
            role: "system".into(),
            content: suffix(used, &cap),
        };
    }
}

fn suffix(used: i64, cap: &budget::Cap) -> String {
    format!(
        "<system_message>\nkind: context_budget\nnormal_bytes: {:020}\nmaintenance_bytes: {:020}\nused_bytes: {:020}\nremaining_bytes: {:020}\nstate: {NORMAL}\n</system_message>",
        cap.bytes.max(0),
        cap.ceiling().max(0),
        used.max(0),
        cap.ceiling().saturating_sub(used).max(0)
    )
}
