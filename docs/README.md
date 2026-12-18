# Lilith Artworks 文档

文档按读者分两层：`docs/user/` 面向使用者，只描述外部行为与可靠性保证，不写内部契约；
`architecture/`、`modules/`、`guides/`、`planning/` 面向开发者与代理，只记录当前有效的实现
约束，不写批次叙事与历史沿革。根目录的 `README.md`、`SECURITY.md`、`THIRD_PARTY_NOTICES.md`
同属使用者文档。

## 面向使用者

- [可靠性压力测试报告](user/stress-test-report.md)：极端情况下作品数据会怎样、实测数字与不保证的
  边界。
- [README](../README.md)：产品定位、当前状态、使用声明与数据可靠性边界；另有
  [English](../README.en-US.md) 与 [日本語](../README.ja-JP.md) 译本。
- [安全策略](../SECURITY.md)：漏洞报告渠道与安全敏感区域。
- [第三方许可摘要](../THIRD_PARTY_NOTICES.md)：人工维护的主要组件许可与告知义务。

## 面向开发者与代理

入口：

- [AI 阅读引导](architecture/ai-reading-guide.md)：代码任务的第一入口，按问题选择一条路由。
- [系统架构](architecture/overview.md)：分层、应用生命周期、存储布局与运行锁。
- [当前任务交接](planning/current-handoff.md)：当前批次状态与当前基线。
- [待办清单](planning/todo.md)：未完成、未验证与待决策事项的唯一清单。

领域模块：

- [Artwork 树模块](modules/library.md)
- [历史与增量备份模块](modules/history-and-backup.md)
- [成品与真实性模块](modules/authenticity.md)
- [素材板模块](modules/pin-board.md)

流程与计划：

- [验证策略](guides/validation.md)：分层验证、压力测试边界与持续集成。
- [压力测试实测证据](guides/stress-test-evidence.md)：逐组明细、实测数字、口径与已知边界，
  面向开发者与审计。
- [可移植性规范](guides/platform.md)：平台分支唯一入口 `src-tauri/src/platform/`、例外登记表与「加平台清单」。
- [发行政策](guides/release-policy.md)：滞后版本号、`Unreleased` 暂存段、发布门槛与产物。
- [多语言与界面文案集中化计划](planning/archive/plans/2026-12-18-multilingual-support.md)：
  已归档的实施依据：多语言四阶段（结构化错误、进度与报表、前端文案表、目标语言翻译、语言设置
  与托盘）；当前有效规则见 [界面语言与文案](guides/i18n.md)，剩余边界见 `planning/todo.md`。
- [0.4 alpha.4 架构收口与重复消除计划](planning/archive/plans/2026-12-04-0.4-architecture-consolidation.md)：
  已归档的实施依据：同一版本追加的 A/B 两批——作品访问校验收成一个入口、识别搜索标注回收站、
  可达判据改名、维护种类单点，以及备份候选、外置候选 SQL、投影谓词等去重项；含落地位置、
  与计划的偏差与验证结论。
- [0.4 alpha.4 缺陷修复计划](planning/archive/plans/2026-12-03-0.4-alpha4-defect-remediation.md)：
  已归档的实施依据：两轮代码审查剩余的 20 条 P2 与两项收编补强，按 A–G 七批排的修法与验证
  方式；收尾与验证结果见 `planning/archive/records/2026-12-04-0.4-alpha4-closeout.md`。
- [0.4 仓库拆分、显式升级与并发调度计划](planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md)：
  已归档的实施依据，含 v7 每作品一库、显式升级与回退、按作品并行、识别独立化与外置作品的
  批次与验收清单；已落地的契约已并入模块文档，缺陷残留由 alpha.4 计划承接，未完成的验收与
  补强项见 `planning/todo.md`。
- [日志与诊断规范](guides/logging.md)：日志分档、新增日志的取舍与格式约定。
- [界面语言与文案](guides/i18n.md)：源语言与目标语言的登记模型、文案表与渲染规则、语言设置
  与托盘、译文长度与字体、守门脚本、「加一门语言」清单与新增文案的写法。
- [中文界面文案规范](guides/i18n-zh.md)：中文句式与标点口径、三语共用术语主表、内部概念
  改写表与保留不译清单；英文与日文的名词一律以这张主表为准。
- [日文界面文案规范](guides/i18n-ja.md)：日文用词对照（参照 Clip Studio Paint / Photoshop /
  Windows 惯例）、句式与标点规则、不译清单、简体字禁忌、字体与排版注意。
- [0.2 基线对比报告](planning/archive/records/2026-10-18-0.3-baseline.md)：0.2 → 0.3.0-beta.1
  的同机实测对照，覆盖锁等待、任务耗时、取消延迟、深链恢复、调度扫描、清理查询与灾备 I/O；
  `stress_baseline` 组已退役，长期回归对照用 `stress_bench`。
- [规划归档](planning/archive/README.md)：已完成或被替代的规划、批次记录与人工验收结论，不再作为
  执行依据；按 `handoff` / `plans` / `reviews` / `records` 四类分目录，索引与命名约定见该目录的
  `README.md`。0.3 与 0.4 的计划正文、逐批记录与各批验收结论都在其中；仍未完成的验收与补强项
  只在 `planning/todo.md`。

## 目录分工

- `architecture/`：跨模块的分层、生命周期、存储布局与运行锁等长期有效的约束。
- `modules/`：各领域模块的上下文入口、契约（DTO / 命令 / 表结构）与领域行为。
- `guides/`：验证、发布与日志规范。
- `planning/current-handoff.md`：当前批次状态与当前基线，只写"现在"。
- `planning/todo.md`：未完成、未验证或待决策事项的唯一清单。
- `planning/` 顶层的日期计划：尚未实施、当前有效的计划正文；实施完成或被替代后移入
  `planning/archive/plans/`。当前没有进行中的日期计划，归档索引见 `planning/archive/README.md`。
- `planning/archive/`：已完成或被替代的规划、批次记录与人工验收结论，即"历史增量"的唯一归属；
  按性质分为 `handoff/`（每日与批次日志）、`plans/`（计划与实施记录）、`reviews/`（审阅与审计）、
  `records/`（基线与验收记录）四类，文件名统一为 `YYYY-MM-DD-<主题>.md`。某批次或某项验收通过
  并归档后，其记录从 `current-handoff.md` 与 `todo.md` 同步删除，不在表层留下"已通过"的痕迹。
