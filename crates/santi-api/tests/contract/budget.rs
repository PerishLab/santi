#[test]
fn budget() {
    let text = santi_api::openapi().unwrap();
    let document: serde_json::Value = serde_json::from_str(&text).unwrap();
    let schemas = &document["components"]["schemas"];
    let execution = &document["components"]["schemas"]["budget.Execution"];
    assert_eq!(execution["properties"]["handoff"]["type"], "boolean");
    assert!(
        !execution["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field == "handoff")
    );
    let timeout = &execution["properties"]["timeout"];
    assert_eq!(timeout["default"], 60);
    assert_eq!(timeout["minimum"], 1);
    assert_eq!(timeout["maximum"], 3600);
    let snapshot = &schemas["budget.Snapshot"];
    assert_eq!(
        snapshot["properties"]["tokens"]["oneOf"][1]["$ref"],
        "#/components/schemas/budget.Tokens"
    );
    assert!(
        !snapshot["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "tokens")
    );
    assert_eq!(
        schemas["budget.Tokens"]["properties"]["estimate"]["type"],
        "integer"
    );
}
