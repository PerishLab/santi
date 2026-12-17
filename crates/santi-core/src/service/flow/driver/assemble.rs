use santi_provider::Item;

use crate::service::Service;

impl Service {
    pub(super) async fn assembled(
        &self,
        strand: &str,
        turn: &str,
    ) -> Result<(Vec<Item>, Option<String>), String> {
        self.assembly(strand, turn, &[]).await
    }

    pub(super) async fn assembly(
        &self,
        strand: &str,
        turn: &str,
        pending: &[crate::message::Placed],
    ) -> Result<(Vec<Item>, Option<String>), String> {
        let mut input = crate::assemble(&self.store, strand).await?;
        input.extend(
            pending
                .iter()
                .filter_map(crate::assembly::timeline::projected),
        );
        let settlement = self.settlement(turn);
        if let Some(detail) = settlement.clone() {
            input.push(Item::Message {
                role: "system".to_string(),
                content: detail,
            });
        }
        let Some(detail) = self.crowded(strand).await? else {
            return Ok((input, settlement));
        };
        input.push(Item::Message {
            role: "system".to_string(),
            content: detail,
        });
        Ok((input, None))
    }
}
