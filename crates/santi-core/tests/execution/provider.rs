use super::*;

#[derive(Clone, Default)]
pub(super) struct Budgeted {
    pub(super) requests: Arc<Mutex<Vec<Request>>>,
    pub(super) rounds: usize,
    pub(super) tokens: Option<budget::Window>,
    pub(super) window: Option<usize>,
    pub(super) command: Option<String>,
    pub(super) maintenance: bool,
    pub(super) compacts: usize,
    pub(super) later: Option<String>,
    pub(super) batch: usize,
    pub(super) thought: Option<String>,
}

#[async_trait]
impl Provider for Budgeted {
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from("output-provider"),
            model: "output-model".to_string(),
            budget: self.window.map(|bytes| santi_provider::Cap {
                bytes,
                maintenance: bytes * 2,
                source: "test".into(),
            }),
        }
    }

    fn window(&self) -> Option<(&str, &budget::Window, &[u8])> {
        Some(("windows.isolated", self.tokens.as_ref()?, b"isolated"))
    }

    fn projection(&self, request: &Request) -> Option<serde_json::Value> {
        let items = request
            .input
            .iter()
            .map(|item| match item {
                Item::Output { call, .. } if call == "call_0_0" || call == "call_1_0" => {
                    "x".repeat(10000)
                }
                item => format!("{item:?}"),
            })
            .collect::<Vec<_>>();
        Some(json!({"input":items}))
    }

    async fn stream(&self, request: Request) -> Result<Streaming, String> {
        let round = {
            let mut requests = self.requests.lock().unwrap();
            let round = requests.len();
            requests.push(request);
            round
        };
        if round < self.rounds {
            let command = self
                .command
                .clone()
                .unwrap_or_else(|| format!("printf '{}'", "x".repeat(100)));
            let compact = self.maintenance && maintenance(&self.requests, round);
            let arguments = if compact {
                json!({"summary": "The caller's work continues; completed tool results remain in history."})
            } else {
                json!({"command": command})
            };
            let count = if compact {
                self.compacts.max(1)
            } else {
                self.batch.max(1)
            };
            let mut events = Vec::new();
            if let Some(thought) = &self.thought {
                events.push(Ok(Event::Started {
                    response: Some(format!("response_{round}")),
                }));
                events.push(Ok(Event::Thought(thought.clone())));
            }
            events.push(Ok(Event::Text(format!("round {round}"))));
            for index in 0..count {
                events.push(Ok(Event::Called(Call {
                    response: format!("response_{round}"),
                    mark: None,
                    item: json!({"type": "function_call"}),
                    call: format!("call_{round}_{index}"),
                    name: if compact {
                        "compact".into()
                    } else if round == 1 {
                        self.later.clone().unwrap_or_else(|| "shell".into())
                    } else {
                        "shell".into()
                    },
                    raw: arguments.to_string(),
                    arguments: arguments.clone(),
                })));
            }
            events.push(Ok(Event::Completed {
                response: Some(format!("response_{round}")),
            }));
            return Ok(Box::pin(stream::iter(events)));
        }
        Ok(Box::pin(stream::iter(vec![
            Ok(Event::Text("bounded output".to_string())),
            Ok(Event::Completed {
                response: Some("response_done".to_string()),
            }),
        ])))
    }
}

fn maintenance(requests: &Mutex<Vec<Request>>, round: usize) -> bool {
    requests.lock().unwrap()[round]
        .tools
        .as_ref()
        .is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| serde_json::to_value(tool).unwrap()["Function"]["name"] == "compact")
        })
}
