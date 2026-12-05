# RunSift 0.8 代码走查

走查对象：`581dc5d feat: turn logs into structured queries and a diagnosis card`（0.8.0 发布提交）。
方式：三名只读走查者分别负责三块代码（不修改仓库、不跑 `cargo`），全部结论要求给出
`文件:行号`、可复现的输入、修法与置信度；主开发者逐条复现后才动手修。

| 走查范围 | 覆盖文件 | 发现数 |
|---|---|---|
| 结论层 | `src/card.rs`、`tests/query.rs` | 11 |
| 抽取层 | `src/fields.rs`、`src/logs.rs`（新增路径）、`src/pattern.rs`、`src/redact.rs`、`src/query.rs` | 12 |
| 对外接口层 | `src/ai.rs`、`src/mcp.rs`、`src/cli.rs`、`src/main.rs`、`src/lib.rs`、`src/model.rs` + 文档 | 12 |

共 35 条，其中 5 条 blocker/major 会造成实际问题，全部修复并补了回归测试。

## 最严重的五条

1. **脱敏被绕过（blocker）**。规则只认 `\b(api_key|password|secret)\b` 加 ASCII 分隔符，
   `SECRET_KEY=...`、`DB_PASSWORD=...`、PEM 私钥、`Authorization: Basic ...`、JSON 键
   （`"password":"..."`）以及嵌套对象里的 `api_key` 全部原样写进 `logs/`、`events.jsonl`、
   `patterns.json` 和 `summary.md`。修法：重写 `src/redact.rs` 的键模式（允许前后缀与引号）、
   增加 Basic / PEM / `auth Token` 规则、脱敏值保留引号以维持 JSON 可解析；字段值同样
   按 `is_secret_key` 处理，并对字符串化后的嵌套对象再跑一遍文本规则。
2. **live 采集完全不脱敏（blocker）**。`parse_events` 里写死 `redact_enabled: false`，
   `runsift run` 的 `events.jsonl` 里 `password=`、`token=` 是明文。修法：把采集的脱敏开关
   传进解析，补 `run` 端到端测试。
3. **结论引用了预算外证据（major）**。`diagnosis.first_cause.event_id` 不在
   `response_contract.allowed_evidence_ids` 里时，模型照抄会被校验拒绝。修法：先把被卡片
   引用的候选排到预算前面，预算仍放不下就直接报可操作的错误，而不是生成一份无法引用的上下文。
4. **时间线把失败截掉（major）**。`truncate(40)` 取的是最早的 40 条，60 条 INFO 的对象
   失败事件根本进不了卡片。修法：以首因为中心取窗口、按时间排序，并在卡片里输出
   `timeline_omitted`。
5. **首因可能属于另一个对象（major）**。跨对象日志里卡片会拿别的对象的失败当首因；
   显式 `--entity` 未命中时还会改诊断无关对象。修法：首因、信号、时间线、分布全部限定在
   锚点对象内；请求对象不存在时输出 `requested_object_not_found` 缺口。

## 其余修复

- `read_capped` 在 cap 内没有换行时保留半条记录，产生看似合法的字节区间；现在宁可不采。
- 结构化时间戳：14 位 ISO basic 格式被当成毫秒 epoch 解析成年份 2612；单引号时间戳解析不出；
  浮点 epoch 丢失。统一加合理性窗口（1970–2100）与三种编码。
- 截断来源的 `segments[].byte_end` 写的是整文件大小而非已采集字节数。
- `--entities` 早于过滤构建，所有过滤条件被静默忽略；现在过滤先生效，`matched` 与 `filter` 一起返回。
- 实体值/分组截断无提示；现在输出 `returned`/`truncated` 与 `values_omitted`。
- `query --limit 0` 被接受；现在 `1..=100` 校验。`card --json --output` 同时给出；现在互斥。
- MCP：批量数组请求被静默丢弃（客户端会挂死），改为 `-32600`；声明过的 `max_chars`/
  `context_lines`/`limit` 边界现在真的执行。
- 字段抽取对引号值也裁尾部标点（`msg="deploy finished."` 变成 `deploy finished`）；只对裸值裁。
- 归一化：UUID 只认 v1–v5（UUIDv7 每条一个模板）、`5s`/`12ms` 不折叠；放宽 UUID 各段、
  给数字加单位后缀。
- 文档：v3 上下文示例的字段名与真实输出不一致、错误文案说「v3+」实际接受 v2、
  `mcp --help` 工具清单缺两个工具、根帮助说「只有 analyze 调模型」漏了 `investigate`。

## 验证

- `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 干净。
- `cargo test` 96 个测试全过（走查前 76 个，新增 20 个覆盖上述问题）。
- 手工复现：凭证串导入后全包 grep 无泄漏；cap 小于单条记录时 `event_count = 0`；
  结构化的 14 位、单引号、浮点时间戳都能落到正确年份；MCP 批量请求回 `-32600`。
- 20,008 行结构化日志与 `examples/historical_failure.log` 的卡片、查询、上下文行为与修复前一致，
  仅时间线截断与首因归属变得更准确。
