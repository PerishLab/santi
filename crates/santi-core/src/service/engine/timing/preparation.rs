use super::{Instant, Turn};
use crate::assembly::timeline::Projection;

#[derive(Default)]
pub(in crate::service) struct Preparation {
    pub admission: Projection,
    pub pressure: Projection,
    pub intake: Projection,
    pub admitted: u128,
    pub noticed: u128,
    pub checked: u128,
    pub gated: u128,
    pub absorbed: u128,
}

pub(in crate::service) fn clock() -> impl FnMut() -> u128 {
    let mut start = Instant::now();
    move || {
        let end = Instant::now();
        let elapsed = end.duration_since(start);
        start = end;
        elapsed.as_micros()
    }
}

impl Turn<'_> {
    pub(in crate::service) fn prepared(
        &self,
        round: usize,
        timing: Preparation,
        projection: Projection,
        elapsed: u128,
    ) {
        let assembly = elapsed.saturating_sub(projection.elapsed.as_micros());
        self.log(
            "preparation",
            round,
            &format!(
                "admission_us={} notice_us={} pressure_us={} gate_us={} intake_us={} assembly_us={assembly} {} {} {} {}",
                timing.admitted,
                timing.noticed,
                timing.checked,
                timing.gated,
                timing.absorbed,
                fields("admission_", timing.admission),
                fields("pressure_", timing.pressure),
                fields("intake_", timing.intake),
                fields("", projection),
            ),
        );
    }
}

fn fields(prefix: &str, projection: Projection) -> String {
    let path = match projection.path {
        "" => "skipped",
        path => path,
    };
    format!(
        "{prefix}projection_us={} {prefix}pairs={} {prefix}path={path} {prefix}chunks={}",
        projection.elapsed.as_micros(),
        projection.pairs,
        projection.chunks,
    )
}
