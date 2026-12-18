use super::*;

impl Service {
    pub async fn audit(&self, strand: &str) -> Result<Option<budget::Snapshot>, String> {
        let Some(strand) = self.store.strand(strand).await? else {
            return Ok(None);
        };
        let execution = self.rationed(&strand.id);
        let usage = if execution.is_some() {
            Some(self.usage(&strand.id).await?)
        } else {
            None
        };
        let composition = self.composition(&strand.id).await?;
        let provider = self.current(&strand.id).await?;
        let estimate = self
            .weighed(provider.as_ref(), &strand.id, composition.text)
            .await?;
        let cap = self.budget(provider.as_ref());
        let ceiling = cap.as_ref().map(budget::Cap::ceiling);
        let (pressure, mut tokens) = if cap.is_some() || provider.window().is_some() {
            let (gauge, request, _) = self.metered(&strand.id, true, provider.as_ref()).await?;
            let pressure = gauge.ceiling.map(|ceiling| budget::Pressure {
                basis: "ordinary_tools".into(),
                pending: true,
                active: gauge.active,
                ceiling,
            });
            (
                pressure,
                self.calibrate(provider.as_ref(), &strand.id, &request)
                    .map(|r| r.tokens),
            )
        } else {
            (None, None)
        };
        if let Some(t) = &mut tokens
            && matches!(
                t.stage,
                budget::Stage::Prepare | budget::Stage::Maintain | budget::Stage::Refuse
            )
        {
            t.archive = self.store.settled(&strand.id).await?;
        }
        Ok(Some(budget::Snapshot {
            tokens,
            strand: strand.id.clone(),
            request: budget::Request {
                basis: "offered_tools".into(),
                pending: true,
                estimate,
                ceiling,
            },
            pressure,
            materials: composition.components,
            budget: cap,
            slots: self.occupancy(&strand.id).await?,
            execution,
            usage,
            incident: self
                .store
                .incident(
                    &crate::budget::Error::Context
                        .descriptor()
                        .key("strand", &strand.id),
                )
                .await?,
        }))
    }
}
