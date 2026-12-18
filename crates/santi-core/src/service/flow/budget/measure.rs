use super::*;
use crate::assembly::timeline;
use crate::gauge::gauged;
use santi_provider::Item;

impl Service {
    pub(in crate::service) async fn weight(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
        pending: bool,
    ) -> Result<budget::Estimate, String> {
        Ok(gauged(
            &self.baseline(provider, strand, pending).await?.0,
            provider,
        ))
    }

    pub(in crate::service) async fn baseline(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
        pending: bool,
    ) -> Result<(santi_provider::Request, timeline::Projection), String> {
        let history = timeline::history(&self.store, strand).await?;
        let mut input = history.input;
        if pending {
            input.extend(self.pending(strand).await?);
        }
        let instructions = self.wording(strand).await?;
        let request = self.ordinary((provider, strand), input, instructions)?;
        Ok((request, history.projection))
    }

    pub(in crate::service) fn ordinary(
        &self,
        route: (&dyn santi_provider::Provider, &str),
        input: Vec<Item>,
        instructions: String,
    ) -> Result<santi_provider::Request, String> {
        self.projected(route, input, instructions, crate::service::tools::tools())
    }

    pub(in crate::service) async fn estimate(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
    ) -> Result<budget::Estimate, String> {
        self.weighed(provider, strand, self.wording(strand).await?)
            .await
    }

    pub(in crate::service) async fn weighed(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
        instructions: String,
    ) -> Result<budget::Estimate, String> {
        let mut input = crate::assemble(&self.store, strand).await?;
        input.extend(self.pending(strand).await?);
        let tools = self.offered(strand).await?;
        let request = self.projected((provider, strand), input, instructions, tools)?;
        Ok(gauged(&request, provider))
    }

    pub(in crate::service) fn projected(
        &self,
        (provider, strand): (&dyn santi_provider::Provider, &str),
        input: Vec<Item>,
        instructions: String,
        tools: Vec<santi_provider::Tool>,
    ) -> Result<santi_provider::Request, String> {
        let mut request = Self::prepare((provider, strand), input, instructions, tools)?;
        self.suffix(provider, &mut request);
        Ok(request)
    }

    pub(in crate::service) fn prepare(
        (provider, strand): (&dyn santi_provider::Provider, &str),
        input: Vec<Item>,
        instructions: String,
        tools: Vec<santi_provider::Tool>,
    ) -> Result<santi_provider::Request, String> {
        provider.prepare(santi_provider::Request {
            strand: Some(strand.into()),
            model: provider.metadata().model,
            instructions: Some(instructions),
            input,
            tools: Some(tools),
            previous: None,
        })
    }

    pub(in crate::service) async fn pending(&self, strand: &str) -> Result<Vec<Item>, String> {
        Ok(self
            .store
            .inboxes(strand)
            .await?
            .into_iter()
            .filter_map(|inbox| {
                let content = inbox.content.rendered();
                (!content.trim().is_empty()).then(|| Item::Message {
                    role: match inbox.kind {
                        crate::message::Kind::Text => "user",
                        crate::message::Kind::System => "system",
                    }
                    .to_string(),
                    content,
                })
            })
            .collect())
    }
}
