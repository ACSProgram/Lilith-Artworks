# 规划归档索引

本目录只保存已经完成、被替代或不再作为当前执行依据的规划、批次记录与验收结论，是**历史增量的唯一归属**。
表层文档只保留当前状况与未完成事项：进行中的工作读 `../current-handoff.md`，未完成事项读 `../todo.md`。

## 目录与命名

| 目录 | 收什么 |
| --- | --- |
| `handoff/` | 每日与批次的交接日志，含实施记录、验证结果与人工验收结论 |
| `plans/` | 独立计划与其逐批实施记录（含已被模块文档取代的原始规划） |
| `reviews/` | 审阅意见、审计报告与对比复核 |
| `records/` | 基线、压力测试轮次、迁移与版本重置、验收记录等一次性记录 |

- 命名：`YYYY-MM-DD-<主题>.md`，**日期在前**；跨若干天的文档写 `YYYY-MM-DD-to-YYYY-MM-DD-<主题>.md`
  （该区间只有一份主日志时可省略主题）。
- 同一天有多份同类文档时，主日志用纯日期，其余加主题后缀，如 `handoff/2026-10-09.md` 与
  `handoff/2026-10-09-pin-board.md`。
- 类型由目录表达，文件名不再重复写 `plan` 或 `handoff-log`；版本线写进主题，如
  `plans/2026-10-22-0.3-closeout-and-authenticity-refactor.md`。
- 新增归档时先归入对应目录，再按下表补一行；已被模块文档吸收的结论只写去向，不在本文件重述细节。
- 同一项工作既有计划正文又有按日期汇总的批次记录时，分别归入 `plans/` 与 `handoff/`，不互相复制。

## handoff

| 文档 | 内容 |
| --- | --- |
| [2026-09-12-to-2026-10-08.md](handoff/2026-09-12-to-2026-10-08.md) | 素材板迁入、任务调度总控、清理体系 A–F、压力测试批次 1–8、素材板退出握手等批次的实施细节、落实偏差与验证记录。 |
| [2026-10-09.md](handoff/2026-10-09.md) | 两个批次的人工验收，以及版本口径修正与用户文档分离等维护者决策。 |
| [2026-10-09-pin-board.md](handoff/2026-10-09-pin-board.md) | 素材板拖放导入、`Ctrl+A`、Shift 旋转吸附与「切换作品卡死」的调查与修复。 |
| [2026-10-16.md](handoff/2026-10-16.md) | 从表层清出的已验收批次与验收结果，含 0.2.0-rc 阶段的切分与发布门槛现状。 |
| [2026-10-18.md](handoff/2026-10-18.md) | 0.2 收口（切分 0.2.0、rc.4 压测口径、分支模型）与 0.3 alpha1 逐阶段记录。 |
| [2026-10-19.md](handoff/2026-10-19.md) | alpha1 压测收尾与子进程 CPU 时间度量；alpha2 收口，阶段 9 改向空闲完整性检查。 |
| [2026-10-20.md](handoff/2026-10-20.md) | alpha3 收口：阶段 7–9、缩略图悬停预览、检查点精简、拖放暂存清理与后台结算。 |
| [2026-10-21.md](handoff/2026-10-21.md) | alpha5 阶段 2–5 验收、画板内复制/橡皮擦/导出收敛，以及多批 GUI 验收。 |
| [2026-10-22.md](handoff/2026-10-22.md) | 错误边界与上下文拆分、本地 CI 预检、测试体检两批、alpha5/alpha6 切分等批次摘要。 |
| [2026-10-25.md](handoff/2026-10-25.md) | beta.1 发布前全量压力测试、版本切分、维护者逐项验收与表层文档收尾。 |
| [2026-11-03.md](handoff/2026-11-03.md) | 无头探针验收（51 条断言）与两轮 UI 验收，以及 0.3 收尾 UI 修正批次。 |
| [2026-11-04.md](handoff/2026-11-04.md) | beta.2 切分、文档纪律整改，以及 beta.1 虚拟机验收与两批修复。 |
| [2026-12-01.md](handoff/2026-12-01.md) | rc.1/dev 构建上按维护者日常使用清点的人工复验结论：通过项与仍缺环境的项。 |
| [2026-12-01-auth-cleanup-banner.md](handoff/2026-12-01-auth-cleanup-banner.md) | 发布与认证页清理失败横幅的网格布局修复、静态验证结果与待手工复查项。 |
| [2026-12-01-full-doc-review.md](handoff/2026-12-01-full-doc-review.md) | 正式版前逐字全量复查结论：已修正的事实与数字、删除的历史堆积、刻意保留的基线与元数据登记核对。 |

## plans

| 文档 | 内容 |
| --- | --- |
| [2026-09-12-pin-board.md](plans/2026-09-12-pin-board.md) | 素材板自 Lilith Client 迁入的原始规划（P1–P4）；契约已并入 `docs/modules/pin-board.md`。 |
| [2026-10-03-task-control.md](plans/2026-10-03-task-control.md) | 任务调度总控与空闲链路校验（alpha3 批次 A–D）；契约并入 `history-and-backup.md`。 |
| [2026-10-04-cleanup-system.md](plans/2026-10-04-cleanup-system.md) | 统一清理体系批次 A–F；契约并入 history-and-backup、pin-board 与 overview。 |
| [2026-10-04-stress-test.md](plans/2026-10-04-stress-test.md) | 压力测试批次 1–8 的规划，以独立进程调用真实可执行文件。 |
| [2026-10-05-0.3-architecture-algorithm.md](plans/2026-10-05-0.3-architecture-algorithm.md) | 0.3 计划裁剪后的正文：批次划分、阶段 6–9 设计与 alpha2/alpha3 实施顺序；阶段 1–5 见原文快照。 |
| [2026-10-05-0.3-architecture-algorithm-alpha1.md](plans/2026-10-05-0.3-architecture-algorithm-alpha1.md) | 从上述计划裁出的 alpha1（阶段 1–5）原文快照，保留原 § 编号。 |
| [2026-10-18-alpha1-stress-failure-fix.md](plans/2026-10-18-alpha1-stress-failure-fix.md) | alpha1 压测 8 条未通过项的根因与修复（检查点膨胀、v1 快照体积、像素域回读）。 |
| [2026-10-18-repository-write-lock.md](plans/2026-10-18-repository-write-lock.md) | 同仓库写入排队的进程内闸门（Shutdown > Foreground > Interactive > Background）。 |
| [2026-10-20-backup-scheduling-fix.md](plans/2026-10-20-backup-scheduling-fix.md) | 自动备份调度与快速检查修复：指纹精度、代价感知与三段式有界管道。 |
| [2026-10-20-pin-board-strokes.md](plans/2026-10-20-pin-board-strokes.md) | 素材板笔迹、形状与图层（alpha5）：v5→v6 迁移、SDF 渲染与采样管道。 |
| [2026-10-20-platform-code-consolidation.md](plans/2026-10-20-platform-code-consolidation.md) | 平台代码集中：`platform/` 接口设计、`cfg` 边界与例外登记表。 |
| [2026-10-20-thumbnail-format-expansion.md](plans/2026-10-20-thumbnail-format-expansion.md) | 历史节点缩略图格式扩展：`.sai2` 内嵌预览、`.procreate` 与无魔数 `.tga`。 |
| [2026-10-21-pin-board-copy-eraser-export.md](plans/2026-10-21-pin-board-copy-eraser-export.md) | 画板内复制、橡皮擦与导出收敛，含整画布导出的离屏渲染通道。 |
| [2026-10-21-pin-board-structural-cleanup.md](plans/2026-10-21-pin-board-structural-cleanup.md) | 素材板结构收尾三批：行为保持的整理，外加两个正确性修复。 |
| [2026-10-22-0.3-closeout-and-authenticity-refactor.md](plans/2026-10-22-0.3-closeout-and-authenticity-refactor.md) | 0.3 收尾与认证模块结构整改七批的正文与逐批实施记录。 |
| [2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md](plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md) | 0.4 的 12 批计划正文：v7 每作品一库、显式升级与回退、按作品并行与识别独立化、外置作品（批 10–12）的范围与验收口径；批 1–12 均已实施，缺陷残留由 2026-12-03 alpha.4 计划承接（alpha.3 收尾已归档），验收缺口见 `../../todo.md`。 |
| [2026-10-24-pin-board-text-inline-editing.md](plans/2026-10-24-pin-board-text-inline-editing.md) | 素材板文字就地编辑两批：保存契约、撤销粒度与放置模式。 |
| [2026-11-03-0.3-final-ui-fixes.md](plans/2026-11-03-0.3-final-ui-fixes.md) | 检查点取消文案、历史页进度条、空间页 busy 与草稿输入分级禁用。 |
| [2026-11-03-0.3-release-blocker-fix.md](plans/2026-11-03-0.3-release-blocker-fix.md) | 正式版前单批修复：垃圾扫描补 `scan_candidates`，zstd 升级清 RUSTSEC 公告。 |
| [2026-11-03-architecture-review-remediation.md](plans/2026-11-03-architecture-review-remediation.md) | 架构审查整改 B1–B5：菜单统一、摘要收敛、仓储拆分与渲染器拆分。 |
| [2026-11-04-0.3-vm-acceptance-fixes.md](plans/2026-11-04-0.3-vm-acceptance-fixes.md) | beta.1 虚拟机验收 8 条问题的定位、决策与两批修复。 |
| [2026-11-29-pin-board-follow-up.md](plans/2026-11-29-pin-board-follow-up.md) | 素材板传输切换与全屏窗口拖动修复，以及导入内存副本优化；记录已完成验证和未执行的文件直写、GUI 验收项。 |
| [2026-12-02-artwork-isolation-audit.md](plans/2026-12-02-artwork-isolation-audit.md) | 作品隔离审查整改计划：任务取消、维护状态、纹理缓存与只读识别投影。 |
| [2026-12-02-repository-backup.md](plans/2026-12-02-repository-backup.md) | 整仓备份修复、升级页统一前台任务、进度与写操作守卫的实施计划和验证记录。 |
| [2026-12-03-0.4-alpha4-defect-remediation.md](plans/2026-12-03-0.4-alpha4-defect-remediation.md) | 0.4.0-alpha.4 的缺陷修复计划正文：两轮代码审查剩余的 20 条 P2 与两项收编补强，按 A–G 七批排的修法与验证方式；七批全部实施，收尾见 `records/2026-12-04-0.4-alpha4-closeout.md`。 |
| [2026-12-04-0.4-architecture-consolidation.md](plans/2026-12-04-0.4-architecture-consolidation.md) | 0.4.0-alpha.4 追加的架构收口与重复消除：结构收口 A1–A7、重复消除 B1–B10 的落地位置、与计划的偏差（受管清单改成主文件加目录表、升级残留仍只核身份、TS 摘要字段可选）与验证结论。 |
| [2026-12-05-0.4-performance-remediation.md](plans/2026-12-05-0.4-performance-remediation.md) | 0.4 仓库级性能回退的六阶段修复与逐阶段实施记录：提交路径合并、`projection_dirty` 定向重放、调度摘要与作品级退避、`cleanup_dirty` 与空间缓存、重放边界测试，以及 2026-12-06 同机复跑与 release 基线刷新；契约并入 `library.md` / `history-and-backup.md`，数字见 `stress-test-evidence.md`。 |
| [2026-12-18-multilingual-support.md](plans/2026-12-18-multilingual-support.md) | 中英双语四阶段计划与批次记录：结构化错误、进度与报表、前端文案表、英文翻译与语言设置；规则并入 `docs/guides/i18n.md`，后续三语收口见 2026-12-19 beta.2 计划。 |
| [2026-12-19-beta2-unreleased-i18n-review.md](plans/2026-12-19-beta2-unreleased-i18n-review.md) | beta.2 未发布三语收口计划与验收记录：454 个 `msg-N` 与 88 个位置参数语义化、漏网文案与诊断/CLI 债务、运行时兜底与转义、守门脚本模块化、测试去文案耦合及历史/素材板目标语言冒烟；后续项归 `../../todo.md`。 |

## reviews

| 文档 | 内容 |
| --- | --- |
| [2026-09-13-pin-board-client-comparison.md](reviews/2026-09-13-pin-board-client-comparison.md) | 迁入后与原模块的逐文件对比，用于确认原样迁移并定位回归。 |
| [2026-10-21-test-audit.md](reviews/2026-10-21-test-audit.md) | 13 组压力测试与单元测试的审计：建议退役的组、失效的严格门与新增建议。 |
| [2026-10-22-0.4-artwork-database-improvement-recommendations.md](reviews/2026-10-22-0.4-artwork-database-improvement-recommendations.md) | 0.4 拆库计划的第一轮架构审阅意见，采纳结论并入草案 §0.1。 |
| [2026-11-03-architecture-review-remediation-review.md](reviews/2026-11-03-architecture-review-remediation-review.md) | 对整改计划的复核意见；采纳与部分采纳的结论见该计划第 2 节。 |
| [2026-12-01-0.4-alpha1-acceptance.md](reviews/2026-12-01-0.4-alpha1-acceptance.md) | 0.4.0-alpha.1 的验收核查：自动检查结果、已核实实现、五处 v7 跨库缺陷、§11 验收用例缺口与文档同步项；结论为未通过、未切版本。 |
| [2026-12-03-0.4-alpha3-code-review.md](reviews/2026-12-03-0.4-alpha3-code-review.md) | 0.4.0-alpha.3（批 10–12 外置作品）的只读代码审查：未发现 P0，1 条 P1（`external_directory` 清理不核对作品身份）与 13 条 P2（回滚诚实性、Windows junction、错误分类、升级测试断言、回收站代次守卫），附已核对正常的点与未覆盖范围。 |
| [2026-12-03-0.4-alpha1-2-code-review.md](reviews/2026-12-03-0.4-alpha1-2-code-review.md) | 0.4.0-alpha.1–alpha.2 基础部分（批 1–9）的只读代码审查：未发现 P0，1 条 P1（升级事件仓库 key 两端不同源）与 11 条 P2；逐项核实作品隔离审计 A1/A2/A6 只落一半、B1/B3 完整落实，附已核对正常的点与未覆盖范围。 |
| [2026-12-04-0.4-architecture-review.md](reviews/2026-12-04-0.4-architecture-review.md) | 0.4 全量（`01d7c12..ec191d9`）的架构与文档一致性审查：不复列缺陷，只看收拢/抽象/补丁痕迹，给出「做 / 以后做 / 不做」判断（唯一现在做为维护任务谓词收拢）、直接修正 21 处文档与用户文档表述，并列 8 条待维护者决策。 |
| [2026-12-05-0.4-performance-audit.md](reviews/2026-12-05-0.4-performance-audit.md) | 0.4 性能审计：压力测试已暴露的仓库级回退（P4/P6/P7 三个失败门、D3 创建 O(N²)、P1 提交 +64%）与压力测试未覆盖的其余缺口（GUI 就绪校验、后台调度与待校验枚举逐作品开库、空间统计与全库校验、回收站清理重放、导入认领、启动重放线性增长、每作品库文件数与备份、前端树与搜索）；逐条标「已实测 / 仅代码推断 / 未覆盖」，按「能回 0.3 / 架构下限 / 不值得修」分类，给出 13–25 人日的三阶段量。 |

## records

| 文档 | 内容 |
| --- | --- |
| [2026-09-12-version-reset.md](records/2026-09-12-version-reset.md) | 版本基线重置为 0.1.0 / schema v1，清除全部历史候选版与迁移链。 |
| [2026-09-13-pin-board-migration.md](records/2026-09-13-pin-board-migration.md) | 素材板迁入及后续三个修复批次的完整记录与验证结果。 |
| [2026-10-18-0.3-baseline.md](records/2026-10-18-0.3-baseline.md) | 0.3 阶段 0 的一次性基线采集，现为 0.2 与 beta.1 的同机对照报告。 |
| [2026-10-18-to-10-21-stress-test-rounds.md](records/2026-10-18-to-10-21-stress-test-rounds.md) | 从用户报告清出的历史轮次：alpha1 未通过项追因与三次复跑摘要。 |
| [2026-11-04-0.3.0-beta.1-vm-acceptance.md](records/2026-11-04-0.3.0-beta.1-vm-acceptance.md) | 隔离虚拟机验收：安装启动、作品树、历史恢复、备份、发布认证与破坏性用例。 |
| [2026-11-30-standing-decisions.md](records/2026-11-30-standing-decisions.md) | 从 `todo.md` 表层清出的维护者决策去向索引，细节归发行政策、模块文档与 0.4 计划。 |
| [2026-12-01-0.3.0-rc.1-vm-test-progress.md](records/2026-12-01-0.3.0-rc.1-vm-test-progress.md) | rc.1 虚拟机测试进度原始报告归档：预检、范围决定、阶段 0–4 状态、发现项与未覆盖清单。 |
| [2026-12-01-0.3.0-rc.1-vm-acceptance.md](records/2026-12-01-0.3.0-rc.1-vm-acceptance.md) | rc.1 虚拟机验收结论：覆盖边界、未覆盖项、P1 清理横幅遮挡缺陷去向与表层文档同步项。 |
| [2026-12-01-0.3.0-release-and-0.4-baseline.md](records/2026-12-01-0.3.0-release-and-0.4-baseline.md) | 0.3.0 切分与标签事实、维护者 0.4 范围与分支模型决策、表层文档与发行政策同步项。 |
| [2026-12-01-0.4-batch-1-v7-schema-layout.md](records/2026-12-01-0.4-batch-1-v7-schema-layout.md) | 0.4 批 1：v7 双库建表与表归属清单、`artwork_meta`、作品库句柄、开库作用域改造与验证结论。 |
| [2026-12-01-0.4-batch-2-artwork-scope-commands.md](records/2026-12-01-0.4-batch-2-artwork-scope-commands.md) | 0.4 批 2：作品级命令与 DTO 带作品 ID、仓储切到 `ArtworkHandle`、前端 `api.ts` / `types.ts` 同步、素材板回收站按作品，以及验证结论。 |
| [2026-12-01-0.4-batch-3-split-migration.md](records/2026-12-01-0.4-batch-3-split-migration.md) | 0.4 批 3：只读探测、v1–v5 在线备份与冻结链、v6 → v7 拆库搬运与投影初建、单作品失败标记、迁移夹具与验证结论。 |
| [2026-12-01-0.4-batch-4-upgrade-executor.md](records/2026-12-01-0.4-batch-4-upgrade-executor.md) | 0.4 批 4：维护租约、源/载荷指纹、暂存状态、原子提交、回退、自检与旧根库清理、headless 升级入口、决策与验证结论。 |
| [2026-12-01-0.4-batch-5-startup-screen.md](records/2026-12-01-0.4-batch-5-startup-screen.md) | 0.4 批 5：开始界面 13 个状态、升级进度与失败决策、启动路由、运行期切到 v7、新建仓库直接 v7、设置页改为更换入口，以及验证结论。 |
| [2026-12-01-0.4-batch-6-cross-artwork-multi-db.md](records/2026-12-01-0.4-batch-6-cross-artwork-multi-db.md) | 0.4 批 6：投影 outbox 应用与重放、v7 作品树/搜索/删除/清理/空间统计/整仓备份/调度候选的多库口径、决策、未覆盖项与验证结论。 |
| [2026-12-02-artwork-isolation-remediation.md](records/2026-12-02-artwork-isolation-remediation.md) | 作品独立审查整改：定向取消、维护任务标记、升级取消、素材板纹理缓存与认证只读投影修复，以及对应验证。 |
| [2026-12-02-0.4-alpha.2-batches-7-9.md](records/2026-12-02-0.4-alpha.2-batches-7-9.md) | 0.4 批 7–9 的实施与验证记录：作品级调度与长任务池、识别投影、素材板文字样式、后续修正，以及 alpha.2 切分。 |
| [2026-12-03-0.4-batches-10-12-external-artworks.md](records/2026-12-03-0.4-batches-10-12-external-artworks.md) | 0.4 批 10–12 的实施与一次只读审查后的整改：作品根底座、生命周期、备份与锁；离线判据统一、中性状态、认领零写入、转库内文案与中止、按原位置分组与等价键统一，以及判定不改的三条。 |
| [2026-12-03-0.4-alpha.3-closeout.md](records/2026-12-03-0.4-alpha.3-closeout.md) | 0.4.0-alpha.3 收尾：清理条目的作品身份核对、升级事件仓库 key 同源与清理重放口径纠偏；附自动验证结果、切分动作与未覆盖项。 |
| [2026-12-03-0.4-alpha4-offline-scheduler-backoff.md](records/2026-12-03-0.4-alpha4-offline-scheduler-backoff.md) | 离线外置作品长期占住调度候选：`due_at` 不前进导致每轮重新选中、其它到期分支拿不到机会；加 5 分钟进程内退避（不改失败记录、重启清空），契约并入 `history-and-backup.md`。 |
| [2026-12-04-0.4-alpha4-closeout.md](records/2026-12-04-0.4-alpha4-closeout.md) | 0.4.0-alpha.4 收尾：E/F 两批落地、清空回收站的在途读取失效、升级用例竞态修正、验证结果与文档归档动作；含 12-04 切分动作（落版、五处字段与登记同步）。 |
| [2026-12-19-three-language-copy-rewrite.md](records/2026-12-19-three-language-copy-rewrite.md) | 三语文案整表重写与日文接入：语言登记制、中文/英文改写与日文新写、机器生成标题按写入语言、内联英文进表、守门脚本新规则与验证结论；未覆盖项指向 `todo.md`。 |
