# Santi

开始工作、交付前及关闭 Issue 前，阅读 [PerishLab 交付治理](https://github.com/PerishLab/.github/blob/main/GOVERNANCE.md)。

## Question

一个 Soul 能否让多个 Strand 跨 Turn、渠道和外部工作项持续思考与行动，并在中断后凭原生记录恢复？此前，调用方须自行衔接上下文、恢复执行，并查证输入与外部动作是否落定。

## Responsibility

Soul 保存个体身份、判断和学习所得，Strand 保存各自的思考连续性。Inbox 接收输入，Turn 运行 provider round 与工具，Job 承载独立执行，receipt 和 effect 保存交付、完成与外部动作证据。Compact 压缩历史以延续思考，Material 以显式修订组装上下文。外部渠道是通信窗口，其 Strand 映射表达可调整的工作偏好。显式 alarm 向现有 Strand 安排未来输入，Keel 持有声明，adaptor 负责与平台幂等收敛及恢复。

## Invariants

### 持久执行与观察

- Inbox 接受即交付，消费独立。Turn 内在途请求继续，推理选择与额度冻结。工具结果齐备后，新输入才可进入普通 round。维护、停止、额度不足或批次超窗时留待合格 round 或下一 Turn。`prepared` MessageEvent 的 `kind: input_prepared` 仅证明选入已准备请求。`execution.handoff` 默认关闭。开启后仅轮次触及预留且工具交换及副作用已结清时，原子完成 Turn 并在原 Strand 续接，免 compact，重新准入。连续最多三次，超限停止。自然结束不续接，其他压力仍走维护。输入预算见 `santi.example.toml`。
- `Service::observe`、Strand 的 `/activity` 与 `/activity/events` 共享进程内 epoch/revision 最新值。无订阅也保留，可合并更新。旧执行或 round 不得覆盖或清理新状态。重开换 epoch，不重放。Round 0 为首轮前准备，responding 表示已观察到 provider 活动，invoking 表示处理工具。Activity 不含推理文本，空值不能判定空闲、完成或失败。凭 receipt/Turn 查结果，凭 Turn/round 和选择记录查输入。
- `santi query` 和 `santi job query` 是有界、只读的 Job 查询，不刷新进程状态。`santi job list` 与 `GET /api/v1/jobs` 保持原契约。原生 Keel 以 `tag` 为公开 Job ID，无 `id` 别名，查询须声明 `limit` 或 `count`。结构化查询默认 20 行，`--count` 独立统计所选范围内符合过滤条件的全部 Job。`--all-strands` 覆盖 `SANTI_STRAND_ID`，只与显式 `--strand` 冲突。
- Incident 列表保留 active 和 resolved 记录，按首次出现时间、ID 降序分页，以末条 ID 作 `before`，新到项从首页读取。按确切 ID 检视时，投递确认后仍可读取持久化的 opened/resolved 快照。重复报告保留首条和最新摘要及计数。历史随所属 Soul 或 Strand，已清退记录不可读。

### Estate、记忆与上下文

- Keel estate 与其 sudo possession 是备份、恢复和迁移的同一单元。所有归属与引用均为 Keel relation，每个资源至多一个 root，字段不得存放供读者解析的其他 row tag。
- System prompt 表达稳定结构，Soul memory 保存个体身份、判断和经验。运行事实按需从 Santi 取证，已有权威的信息优先引用或实时读取。
- Material 由 metadata 与 blobs 组成，显式记录 revision、binding 和 consumption。Bucket metadata 归 object ledger，memory 读取与渲染检视各有独立类型和数据流。旧 Strand material POST 与 CLI `--kind` 保留渲染适配和原 wire 行为，禁止写入 binding。Keel 负责 bucket ledger 的一次性资源改名并保留身份。
- Material source 解析为内容修订。已发布的 PerishLab Skill 目录保留上游托管形态，来源记录不足以证明远端真实性。已绑定修订的字节留在 estate，独立于来源可用性。组装、估算和请求捕获共享同一次选择。Binding 变更从下一 provider round 生效，drop 只移除自身 binding，compact 保留 binding，维护期间 material 工具仍可 query/drop。
- Compact 保留精确时间线边界。新 head/tail relation 指向 StrandEntry，旧 first/last Message relation 仍可读。`first`/`last` 接受固定投影的 Message 或可证完整的 exchange 锚点及结果，`from`/`to` 沿用 Message 序号。默认保留最新 Message 和整个活跃 exchange，可压缩更早的纯工具 exchange，无需伪造 assistant 文本。选择、预览和提交采用同一安全校验，查询、占用、投影与 fork 使用同一 entry 范围。`covered_entry_range` 暴露这些记录 ID，`covered_message_range` 保留为历史 wire 别名。

### 推理选择、凭据与迁移

- Service、Soul、Strand 以完整路径选择 scenario，例如 `gateway/alpha/recall.correction`。Provider 与 family 各为一个 ASCII 小写单词，scenario 为一至三个以点分隔的同类单词。按精确路径选择 preference，缺失即失败。Preferred candidate 的 offering 提供原样 wire model ID，access 指明传输，reasoning effort 可独立继承或覆盖。当前选择见 `effective.scenario`，新 Turn 准入选择见 `turn.inference.scenario`，来源见 `source.scenario`。旧快照原样保留 `provider` 与 `source.provider`，包括字段原值为 scenario 路径的情形。准入若记录了实际供应商，从该 Turn 的 route 读取。
- 迁移客户端时，用 `scenario` 替换旧 `[inference]` 的 provider/model，或移除覆盖以继承。CLI 写入前清除 `SANTI_INFERENCE_PROVIDER`、`SANTI_INFERENCE_MODEL`，用 `SANTI_INFERENCE_SCENARIO` 设客户端默认值。`santi inference strand set ID --clear scenario` 恢复 Strand 的 scenario 继承，保留独立 reasoning effort。
- Access 定义只存 `custody://` 引用。操作者托管凭据与传输策略，endpoint 和 protocol 须匹配 access。Chat 和 Gemini profile 可保留准入时的 continuation identity。请求 header 模板须使用私有 policy seal，并与传输配置共同保管以便恢复。HTTP 写入使用客户端 `operator` 与服务端 `server.operator` 各自指向的私有文件，两端配置同一份至少 32 字符的随机 token。实际凭据留在 Git 忽略的 `santi.toml`，跟踪配置示例用 `santi.example.toml`。
- 运行时独立选择历史。Thinking summary 供检视，原始协议 continuation state 单独记录在 provider round。协议需要时，Chat profile 须显式启用 `replay = "history"`，adaptor 只重放所选历史里的兼容状态。Compact 不重载归档推理，估算与 compact 预览共用 provider 投影。Responses 保持无状态。
- 迁移旧 TOML 时，每个 `[providers.NAME]` 对应一条 `[profiles.NAME]` 映射，含 `provider`、`access`、`custody` 名称与 wire model 到 family 的 `offerings` 映射。`aliases` 是可选目录元数据。未暴露模型的 transport 可用空 `offerings`，`default_in_custody = true` 可跳过未公开的默认 model。每个 scenario 使用的 wire model 均须注册 offering，导入也检查旧 Service 和 Soul 的 model 声明是否被覆盖。
- 迁移从旧配置和映射投影 protocol、公开 endpoint 与 custody handle。目标 `[custody.NAME]` 须单独配置，保留凭据、headers、limits、protocol 和 endpoint，移除旧 `model`。CLI 检查本地输入绑定，不解析环境变量引用，也不联系推理 provider。
- v1 JSON archive 保留原生公开字段，以名称引用取代 estate ID。Offering 引用形如 `[access, model]`，candidate 引用形如 `[access, model, scenario]`。Scenario criterion 与 candidate evidence 是公开目录文本，禁止存放私密信息。
- 导入的 dry-run 和 apply 都回读目标并校验整张图。Dry-run 无需写 token，apply 仅为缺失记录使用 `SANTI_OPERATOR`，按依赖顺序 POST 并从目标解析 ID。相同记录跳过，冲突即停止。单次创建各有原生事务，整批无锁，须协调并发改名、删除及其他编辑。拒绝或结果未知的写入不回滚、不自动重试，重新 dry-run、核对并处理人工变更后再 apply。

### Feishu 交付与回复

- 事件 ID 走持久交付门禁，解密 envelope 的 fingerprint 检测同 ID 冲突复用。`webhooks.feishu.acknowledge` 可选配一个原生 Runseal profile。持久接收后，adaptor 为 receipt 保留一次 acknowledgement，显式用 bot actor 发送大小写固定的 `Get` emoji。接收确认独立返回，检视 API 单独保留 acknowledgement 的意图、状态与完整进程结果。Startup 将中断发送标为 unknown 并禁止自动重放。Unknown 阻止 Strand 清退，须经原生 Runseal 检视确切消息的 reaction，再用显式确认端点记录操作者判断并结清。该端点不调用平台，判断与原始结果分存，确认失败不授权重跑任务。
- Feedback 以 `webhooks.feishu.feedback`（原生 Runseal profile）与 `application`（预期 App ID）独立启用。接收事务为每个 accepted receipt 建立一个 Window，其有界记录只含外部渠道绑定、有限意图与结果，禁止内嵌 estate row tag。首次原生 post 的链接使用固定 a.href `https://github.com/PerishLab/santi#feishu-feedback-v1`，最终 Soul 正文省略。v1 可延迟发送一行粗粒度 receipt 状态，快速完成时跳过过时的自动提示。Completed 仅表示运行轮次结束，细粒度阶段须有确切 input/Turn/round 证据，禁止从日志重建。
- Window 的可选 input relation 在 drain/absorb 创建 Message 的同一事务中写入。Provider 组装批量读取当前 Strand 的这些 relation，在对应 Message 的标准 header 后投影 `[reply INBOX]`。原始正文保持原样，预览和预算共用投影，fork 不继承父 Strand 的回复权。用该 receipt 和当前 Strand 执行 `santi reply`。
- Soul 接管不可逆，取消排队的自动意图，并等待唯一已发操作落定。接管后若创建成功，以该操作返回的确切消息为最终编辑目标。同操作及 payload 返回原意图，第二次最终操作拒绝。未知或中断的写入冻结后续发送并阻止 Strand 清退。显式解决须有原远端请求已落定的证据，仅凭当前正文无法排除迟到写入。原进程结果与解决记录分存。
- Adaptor 的 Get 与 feedback 写入按显式 Runseal profile 共享进程生命周期内的 Radicula factory，避免凭据会话争用。等待 gate 的 feedback 仍在队列中，Soul 可取消。Receipt 串行化是持久的平台操作顺序权威，进程内 gate 不提供远端 fencing 或跨进程协调。

## Non-goals

产品角色、业务流程、业务完成判定与显式启用的 receipt 回复窗口之外的开始或进度通知，由运行时消费者负责。渠道失败后禁止新建替代消息、自动重放或重跑任务。发布责任止于制品发布，主机部署属独立运维工作。

## Authorities

- CLI `--help` 与服务端 OpenAPI 导出定义公开接口。Keel 原生记录提供所有权、执行与恢复证据，`crates/santi-estate/tests/ledger/model.rs` 分类全部文本字段。执行与恢复从 `crates/santi-core/src/service/flow` 追到 `crates/santi-estate/src/store`，receipt、completion、effect 的验证见 `crates/santi-estate/tests/completion`、`crates/santi-estate/tests/operations/terminal.rs`、`crates/santi-estate/tests/effects`。
- `crates/santi-core/src/assembly/prompt.rs` 定义 Soul/Strand 内建宪章，以可观察输入诊断 Soul 行为见 [#187](https://github.com/PerishLab/santi/issues/187)。`crates/santi-core/src/assembly/skill.rs` 定义 Harness 按需指引与所学记忆的纠偏指引，见 [#242](https://github.com/PerishLab/santi/issues/242)。`crates/santi-core/src/library` 解析 Material 修订，`crates/santi-core/src/service/flow/memory.rs` 管理记忆压力与维护。
- `santi inference sources` 管理 provider、family、access、alias、offering、scenario、candidate、preference。用 `list`、`get KIND ID` 和 `explain PROVIDER FAMILY SCENARIO` 检视原生目录，explain 给出各候选的 access、model、protocol 与 evidence。Create 接收 JSON 定义，update 接收 `expected` 与 `replacement`，delete 接收最后观测到的记录。版本冲突与引用阻塞须报告原因。
- Workspace manifest 定义 crate 成员及依赖边界。`plumb.toml` 定义发布目标与制品放置，`packaging/deb` 定义 Debian 集成，交付以 Plumb 与 Wharf 当前 help 为准。`santi skill --help` 定义托管 CLI 指引，Plumb 持有安装账本及版本绑定，Depot 每次发布只持有一份 `SKILL.md` generation。运行时 Harness 指引由自身权威维护。
- 设计与契约记录见 [estate #226](https://github.com/PerishLab/santi/issues/226)、[Strand 清退 #251](https://github.com/PerishLab/santi/issues/251) 与 [清退证据 #279](https://github.com/PerishLab/santi/issues/279)、[Incident #253](https://github.com/PerishLab/santi/issues/253)、[Job 查询 #401](https://github.com/PerishLab/santi/issues/401)、[Material 来源 #256](https://github.com/PerishLab/santi/issues/256)、[绑定 #257](https://github.com/PerishLab/santi/issues/257) 与 [bucket #266](https://github.com/PerishLab/santi/issues/266)、[Compact #274](https://github.com/PerishLab/santi/issues/274)、[DeepSeek #237](https://github.com/PerishLab/santi/issues/237) 与 [Responses #216](https://github.com/PerishLab/santi/issues/216)、[Feishu acknowledgement #304](https://github.com/PerishLab/santi/issues/304)、[activity #376](https://github.com/PerishLab/santi/issues/376) 与 [Feishu 投影 #373](https://github.com/PerishLab/santi/issues/373)。

## Verification

仓库结构变更前后执行 `plumb doctor .` 和 `ectropy .`。Rust 工作区检查如下。

```sh
cargo fmt --all
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

对准目标实例检查迁移计划，确认后执行 apply。导出后的 JSON 可对目标实例先做 dry-run。

```sh
santi inference sources import legacy.toml --mapping map.toml --dry-run
santi inference sources import legacy.toml --mapping map.toml --apply
santi inference sources export > catalog.json
santi inference sources import catalog.json --dry-run
```

鉴定候选时使用独立服务、estate、custody 与 operator token，所有命令对准该实例。先用 `explain` 与 `list` 查本地 candidate ID 和 criterion。已有 preference 时，下面的 `get` 读取 `expected`，再执行 update。首次设置时用 `create preference.json`，定义为 `{"kind":"preference","candidate":ID}`，其中 ID 为本地数值。每个候选用新 Strand、等价初始上下文和同一任务，按 receipt 查确切 Turn 的准入 route，用同一 criterion 判断响应并把证据记到 candidate。比较后才调整正式 preference，使用目标目录自身的 ID。

```sh
santi --base-url "$trial_url" inference sources explain gateway alpha recall.correction
santi --base-url "$trial_url" inference sources list
santi --base-url "$trial_url" inference sources get preference "$preference_id" |
  jq --argjson candidate "$candidate_id" '{expected: ., replacement: {kind: "preference", candidate: $candidate}}' > trial.json
santi --base-url "$trial_url" inference sources update trial.json
santi --base-url "$trial_url" inference strand set "$strand" --scenario gateway/alpha/recall.correction
santi --base-url "$trial_url" inference strand get "$strand"
santi --base-url "$trial_url" strand send --watch "$strand" "$trial_task"
```

真实 provider 验证使用测试 estate 的私有 custody 和已鉴定 scenario。启动 `santi-api --config santi.toml serve`，客户端对准该 listener。

```sh
SID=$(santi strand create | jq -r .strand.id)
SANTI_STRAND_ID=$SID santi strand send 'Reply with exactly: OK' --watch
```

若 watch 结果未知，按已接受的输入查 `santi receipt <inbox>` 与 `santi strand runtime <strand>`，检查后停止测试服务。

## Exit

- **Split / Fuse**。一份章程与一份使用承诺无法覆盖的独立职责应拆分。若职责合并后能由同一章程与承诺承接，须显式确认原生记录的权威及迁移责任。职责边界变更由 Issue 声明。
- **Handoff**。接管或迁移实例须一并交接 Keel estate 与其 sudo possession，以及恢复所需的私有 transport 配置和 policy seal。以原生 receipt、Turn、Job 和 effect 查证未结执行。
- **Retire**。仅以 `santi strand end <id>` 或 `DELETE /api/v1/strands/{strand}` 清退显式指定的空闲 Strand。待处理输入、未完成 Turn 或 receipt、活跃或未确认的 Job、未结 effect（含未知的渠道写入）及存活 fork 在同一结束事务内阻止清退。Keel 同事务移除 Strand 所有资源并在所属 Soul 下保留清退证据，返回 Strand ID、清退时间、结束的 Job ID 以及所属 Message、Turn 的计数。文件以提交后的 estate 为准，尽力清理，启动扫描回收无存活 row 认领的字节，物理回收遵循 Keel retention。用 `santi strand retirement <id>` 或 `GET /api/v1/strands/{strand}/retirement` 精确读取清退证据。
