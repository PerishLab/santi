use santi_model::tool;

use crate::store::Store;
use crate::store::support::read;

pub(super) async fn call(store: &Store, row: &keel::Row) -> Result<tool::Call, String> {
    let turn = read::related(&store.core, "Turn", read::int(row, "turn")?).await?;
    called(row, turn)
}

pub(super) fn called(row: &keel::Row, turn: String) -> Result<tool::Call, String> {
    Ok(tool::Call {
        id: read::text(row, "tag")?.to_string(),
        call: row.text("call").map(str::to_string),
        turn,
        tool: read::text(row, "tool")?.to_string(),
        arguments: serde_json::from_str(read::text(row, "arguments")?)
            .map_err(|error| error.to_string())?,
        created: read::text(row, "created")?.to_string(),
    })
}

pub(super) async fn reply(store: &Store, row: &keel::Row) -> Result<tool::Reply, String> {
    let key = row.key().to_string();
    let output = read::one(&store.core, "ToolOutput", "result", &key).await?;
    let failure = read::one(&store.core, "ToolFailure", "result", &key).await?;
    let (output, error) = outcome(output.as_ref(), failure.as_ref())?;
    Ok(tool::Reply {
        id: read::text(row, "tag")?.to_string(),
        call: read::related(&store.core, "ToolCall", read::int(row, "call")?).await?,
        output,
        error,
        created: read::text(row, "created")?.to_string(),
    })
}

pub(super) fn outcome(
    output: Option<&keel::Row>,
    failure: Option<&keel::Row>,
) -> Result<(Option<serde_json::Value>, Option<String>), String> {
    match (output, failure) {
        (Some(output), None) => Ok((
            Some(
                serde_json::from_str(read::text(output, "output")?)
                    .map_err(|error| error.to_string())?,
            ),
            None,
        )),
        (None, Some(failure)) => Ok((None, Some(read::text(failure, "error")?.to_string()))),
        (None, None) => Err("tool result has no outcome".to_string()),
        (Some(_), Some(_)) => Err("tool result has conflicting outcomes".to_string()),
    }
}
