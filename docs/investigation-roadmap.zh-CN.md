# RunSift 运行故障调查 Agent 方案

RunSift 面向本地开发、CI 和无法复现的外场故障。开发者给出一个症状，
调查 Agent 按需查询运行证据，输出已确认的事实、定位范围、待验证的解释
以及下一步验证方法。首个场景是数据处理程序的批次漏数。

## v0.5 历史调查

1. `run` 或 `import` 生成案件证据包，保留来源和原始偏移。
2. `inspect` 提供概览、文本搜索、证据回读和批次对账，输出 JSON。
3. `investigate` 通过用户提供的本地适配器进行有轮数上限的只读调查，
   保留查询记录，校验发现及假设引用的事件 ID。

历史导入能精确映射时记录包内副本偏移，旧包继续支持解析事件回读。
字段映射由项目配置提供，底层证据查询适用于不同日志库。
批次对账依赖批次唯一性、完成标记和同口径的最终计数。阶段间预期一进一出，
合法过滤完成后再开始对账。记录差额只能说明日志中的计数不一致，
实际丢失需要输出文件、逐条确认或其他独立证据支持。

### 调查与验收

```bash
runsift import --case-id batch-demo examples/batch-shortfall.log
runsift inspect .runsift/cases/batch-demo check-batch A17 --profile examples/batch-profile.json
runsift investigate .runsift/cases/batch-demo --question 'A17 的差额出现在什么阶段？' \
  --profile examples/batch-profile.json -- ./my-adapter
```

本地适配器每轮从 stdin 接收调查 JSON，通过 stdout 返回一个动作。
完整样例应定位到 queued 与 confirmed 之间的 10 条差额。
删去最终计数应报告缺失阶段，冲突计数应保留两份证据并报告不足。
`runsift compare <before> <after> --batch A17 --profile …` 把同一份对账同时跑在两
个包上：前有差额、后平衡判 `resolved`；任一侧缺阶段判 `indeterminate`，不会当成
修好（`tests/a17.rs` 固定了这三种结果）。
现有集成测试使用模拟适配器。后续用真实模型对比直接读文件、
单次分析和多轮调查，记录定位准确性、引用可复核性、缺证据时的误判
以及人工补充步骤。大文件流式导入与资源基准仍待实现。

## v0.6 活体取证

先支持进程仍在运行但输出停滞的场景。保留有时间和空间上限的近期窗口，
记录最后一次确认推进的位置。经用户授权后，按需进行有时限的线程栈采样，
结合进度及重复采样判断持续停滞。之后接入 Release 崩溃报告或 dump，
按构建标识匹配同一次发布归档的符号。

## v1.0.0 已交付：协议冻结与第一个完整版本

1.0 不是新功能版本，而是把 0.6–0.9 的能力收成一个可以长期依赖的版本：

- 冻结证据 schema `5`、诊断上下文协议 `3`、分析信封协议 `1`、对比协议 `1`、
  MCP 工具面 v1；只允许新增可选字段，已有字段的含义在 `1.x` 内不变。
- 稳定性承诺、废弃策略和版本规则写在 [protocols.md](protocols.md)。
- 冻结版格式说明：[evidence-schema-v5.md](evidence-schema-v5.md)。
- 升级路径：[migration-1.0.md](migration-1.0.md)。
- `CHANGELOG.md`、`CONTRIBUTING.md`、`SECURITY.md` 补齐。
- 协议版本有回归测试（`tests/protocols.rs`），常量意外改动会让 CI 失败。

不做：Windows 适配（证据格式与大部分命令与平台无关，只有活体采集在
`#[cfg(unix)]` 后面）、自动重跑、内建模型。

## v0.9.0 已交付：失败链、静默窗口、基线与前后对比

0.9 解决「修了之后到底好没好」：

- 卡片增加 `chain`：首因之后的事件按 retry / cascade / recovery / terminal / progress
  分类，`seconds_after_cause` 给出相对时间。
- 卡片增加 `stalls`：同一对象时间线里 ≥30 秒、且超过 10 倍中位间隔的空洞，上限 5 条；
  同时报 `log_silence` 缺口。
- 时钟回拨检测改为按原始字节顺序（`evidence.byte_start`）而非时间戳顺序，报
  `non_monotonic_timestamps`。
- `card --baseline <bundle>`：失败模板标 `baseline_seen`，并给出 new / resolved 列表。
- `runsift compare <before> <after>`：结论 resolved / improved / unchanged / worsened /
  regressed / indeterminate，附退出码、失败测试修复/弄坏、失败事件数、模式增删改、
  缺口关闭/新增；JSON 走 `runsift.comparison` 协议 `1`（[compare-v1.md](compare-v1.md)）。
- MCP 增加 `evidence_compare`。
- `tests/fixtures/` 五份注入故障日志（坏记录、连接池耗尽、重试风暴、静默丢弃、时钟回拨），
  `tests/fixtures.rs` 断言：裁决 strong、锚点正确、首因可引用（8000 token 内）、
  期望缺口出现、卡片输出确定性。

`0.9.0` 不做：自动重跑、基线的自动发现（必须显式给 `--baseline`）、跨语言符号化。

## v0.8.0 已交付：结构化查询与诊断卡片

0.8 解决的是「日志读不出结论」：抽取层把 `key=value` 与 JSON 字段变成类型化字段，
查询层能按对象、按字段聚合，卡片层给出症状、锚点对象、候选首因、前兆、时间线、影响面
和缺口，并把结论放进 `ai/context.json` 的 `diagnosis` 段（协议 v3）。

判据与阈值见 [日志有效性判据与诊断卡片设计](log-analysis-design.zh-CN.md)。

`0.8.0` 不做：基线 diff（"这是新问题吗"仍需人判断）、`compare <before> <after>`、
`failure_chain` 产物、停滞检测、注入故障 fixtures 入库（计划随 0.9）。

## v0.7.0 已交付：有界采集与 MCP 工具面

海量日志先止血再谈分析：`--max-events` 与 `--max-log-bytes` 给内存设硬上限，
被丢弃的事件数和被截断的来源写进 `manifest.json`，并作为缺口进入
`missing_information`。解析层拆出 `RecordSource` 接口，`--log-format json-lines`
作为第二种结构化来源接入，后续格式只需新增解析实现，不改采集循环。

`runsift mcp` 提供只读 MCP stdio 工具面：`bundle_overview`、`bundle_context`、
`evidence_cite`、`evidence_search`、`code_read`、`code_grep`。Agent 不再把整份
日志塞进 prompt，而是先看概览、再按证据 ID 取原始字节、最后用栈帧的 `file:line`
去读源码。它不重跑命令、不调用模型、不往诊断包里写东西。

`0.7.0` 不做的部分：裸地址符号化（运行时地址缺 load base，留给 core 文件版本）、
以历史成功运行为基线的 diff、`failure_chain` 产物、`compare` 验证闭环。

## v0.8 修复复核和案例反馈

在同一案件中保存修复前后的证据。用相同输入或可比批次核对原失败条件、
实际输出和业务约束。Agent 可基于已确认的案例提出新的解析映射、
业务检查或调查步骤。候选规则先回放验证，再经确认启用。
更换模型时重跑同一批案例，分别评估模型变化和工具本身的贡献。
