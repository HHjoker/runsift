# 用 LogHub 外部验证：RunSift 在标准日志数据集上的表现

这份文档不是宣传材料。它记录 RunSift 1.1 在一个**不是我们造的数据集**上跑出来的结果，包括哪些能力成立、哪些不成立、以及为什么。

## 数据集与复现方式

[LogHub](https://github.com/logpai/loghub)（ISSRE'23 的日志数据集集合）为每个数据集提供 2,000 行样本，以及按行标注的模板真值（`*_2k.log_templates.csv`）。选其中 8 个系统日志/应用日志数据集：

| 数据集 | 来源 | 典型行 |
|---|---|---|
| HDFS | Hadoop 分布式文件系统 | `081109 203615 148 INFO dfs.DataNode$PacketResponder: …` |
| BGL | BlueGene/L 超算 | `- 1117838570 2005.06.03 R02-M1-N0 … RAS KERNEL INFO …` |
| Apache | Apache HTTP 错误日志 | `[Sun Dec 04 04:47:44 2005] [error] mod_jk child …` |
| Linux | Linux syslog | `Jun 14 15:16:01 combo sshd(pam_unix)[19939]: …` |
| OpenSSH | SSH 守护进程 | `Dec 10 06:55:46 LabSZ sshd[24200]: Failed password …` |
| Zookeeper | ZooKeeper | `2015-07-29 17:41:44,747 - INFO [QuorumPeer[myid=1]/…]` |
| Windows | Windows CBS 日志 | `2016-09-28 04:30:30, Info  CBS Loaded …` |
| Mac | macOS syslog | `Jul  1 09:00:55 calvisitor-… kernel[0]: …` |

复现：

```bash
mkdir -p /tmp/loghub && cd /tmp/loghub
for d in HDFS BGL Apache Linux OpenSSH Zookeeper Windows Mac; do
  gh api "repos/logpai/loghub/contents/$d/${d}_2k.log" -H "Accept: application/vnd.github.raw" > "$d.log"
  gh api "repos/logpai/loghub/contents/$d/${d}_2k.log_templates.csv" -H "Accept: application/vnd.github.raw" > "${d}_templates.csv"
done
cargo build --release
./examples/loghub-eval.sh /tmp/loghub /tmp/loghub/bundles
```

`examples/loghub-eval.sh` 只依赖 `jq`，输出一张 TSV：verdict、事件数、解析出时间戳的事件数、pattern 数、真值模板数、锚点、首因、缺口。仓库里不存数据集本身。

## 结果（1.1.0）

| 数据集 | verdict | 时间戳 | pattern | 真值模板 | 锚点 | 主要缺口 |
|---|---|---|---|---|---|---|
| Apache | weak | 2000/2000 | **6** | 6 | 无 | no_entity_key、log_silence、non_monotonic_timestamps、unattributed_failures |
| HDFS | weak | 2000/2000 | 22 | 14 | 无 | no_entity_key |
| Zookeeper | weak | 2000/2000 | 60 | 50 | `myid=1`（错） | partial_entity_coverage、object_has_no_failures、log_silence、non_monotonic_timestamps、unattributed_failures |
| Windows | weak | 2000/2000 | 74 | 50 | 无 | no_entity_key |
| Linux | partial | 0/2000 | 142 | 118 | `user=root`（错） | missing_timestamps、unstructured_lines |
| Mac | weak | 0/2000 | 573 | 341 | `productID=…`（错） | missing_timestamps、partial_entity_coverage、object_has_no_failures、unattributed_failures |
| BGL | weak | 0/2000 | 461 | 120 | 无 | missing_timestamps、no_entity_key、unattributed_failures |
| OpenSSH | partial | 0/2000 | 187 | 27 | `user=root`（错） | missing_timestamps、object_has_no_failures、unattributed_failures |

「锚点」列里标「错」的，是启发式把 `myid=1`、`user=root` 这类配置/账号当成了失败对象——这正是下面第三条结论。

两处值得单独说的观察：

- **Apache** 样本解析出时间戳之后出现了 `non_monotonic_timestamps` 与 `log_silence`：这份错误日志本身就有乱序行和 30 秒以上的空档。RunSift 把它们报告出来，而不是按时间戳重排后假装连续——乱序恰恰是「日志本身的完整性问题」，应该被看见。
- **HDFS** 的失败行是 `WARN … Got exception while serving blk_…`，没有 ERROR 级别，所以 `first_cause` 为空。这不是缺陷而是语义：判定「一个块操作是否异常」需要基线（正常运行的 pattern 集合），这正是 `runsift compare` / `--baseline` 存在的理由；没有基线时卡片不该假装知道首因。

## 结论

### 1. 模板收敛已经可用，但只在有完整日期和可折叠标识符时

1.0.0 在这批数据上表现很差：HDFS 2,000 行被拆成 **1,131** 个模板（真值 14），BGL 1,831（真值 120），Windows 951（真值 50）。原因是归一化里的 `\b` 不把 `blk_38865049064139660` 里的数字当数字（`_` 也是词字符），每个块 ID 自成一类。

改成「标识符里的数字也折叠 + 折叠 syslog/Apache 的墙钟日期 + 折叠正负号」之后：

| 数据集 | 1.0.0 pattern | 1.1.0 pattern | 真值 |
|---|---|---|---|
| HDFS | 1131 | **22** | 14 |
| BGL | 1831 | **461** | 120 |
| Windows | 951 | **74** | 50 |
| Mac | 614 | 573 | 341 |
| Apache | 12 | **6** | 6 |
| Linux | 166 | 142 | 118 |
| OpenSSH | 193 | 187 | 27 |
| Zookeeper | 60 | 60 | 50 |

Apache 与真值完全一致；HDFS/Windows/Zookeeper 在 1.2–1.6 倍以内。BGL 与 OpenSSH 仍明显偏大，原因分别是「没有时间戳、消息体里大量地址/节点名变体」和「用户名、主机名这类没有数字的词无法折叠」——后者本质上是**字段**问题，不是模板问题。

### 2. 时间戳：支持列表之外一律诚实报缺口

1.1.0 新增解析 `[Sun Dec 04 04:47:44 2005]`（Apache）与 `081109 203615 148`（Hadoop/C 工具，YYMMDD HHMMSS）。所以 Apache 和 HDFS 从 0 变成 2000/2000，事件排序、`chain`、`stalls`、`log_silence` 才开始有意义。

拒绝解析的是**没有年份**的 syslog（Linux、OpenSSH、Mac）和**行内 epoch**（BGL）。理由不是做不到，而是做不到「正确」：给 2005 年的日志填一个当前年份，会让排序、时间线和对比全部错位。RunSift 的规矩是「不知道就报缺口」，这三份数据集的 `missing_timestamps` 就是它该说的话。要支持这类格式，正路是日志格式预设（见下）。

### 3. 诊断卡片在通用日志上仍然是 weak/partial，这是真话

8 份数据集没有一份拿到 `strong`。原因不是管道坏了（事件、ID、引用、模板、缺口都在工作），而是**没有对象**：这些格式里没有 `order_id=`/`request_id=` 这类键，卡片无法把「哪个对象失败了」钉住，`first_cause` 只能退化成「第一条 error」，锚点则被 `myid=1`、`user=root`、`productID=…` 这类非失败对象抢走。

这印证了 0.8 的设计判断：卡片的强项是**结构化日志**（我们自己的 `level=… msg=… key=value` 家族、JSON-lines），对纯文本日志它的诚实输出是「这份日志无法分析，缺 X/Y/Z」。OpenSSH 的 `object_has_no_failures` 就是它在说：`user=root` 没有失败事件，别把别人的失败算到它头上。

## 由此确定的后续工作

1. **格式预设（下一步优先）**：把「时间戳在哪一列用什么格式、级别词有哪些、实体用什么正则」做成预设包，随 `--log-format`/`--profile` 选择。目标：接入一个已知格式只需要选预设 + fixtures，不改解析代码。BGL 的 epoch、syslog 的无年份、OpenSSH 的 `user X from IP` 都属于这一类。
2. **实体抽取的正则扩展**：允许 `--entity-pattern 'blk=blk_-?\d+'` 这类配置，把 HDFS 的块、SSH 的远端 IP 变成可锚定对象，而不是靠猜键名。
3. **验收指标固定**：用这 8 份数据集 + 我们自己的 5 份注入故障 fixture 一起做回归（模板数、时间戳覆盖、首因召回、缺口真实性），写进 CI 的 `cargo test`。

## 已知局限（不掩饰）

- LogHub 只有模板真值，没有「首因」真值；本文不做首因准确率结论。
- 2,000 行是抽样，模板数与全量数据集统计不可直接比较。
- 字段抽取依赖 `key=value`/JSON；纯文本格式没有字段，`query --field` 用不上。
- 模板折叠会牺牲一点可区分性（例如 `status=500` 与 `status=502` 在消息体里都折叠成 `<num>`），字段查询仍然保留原值。
