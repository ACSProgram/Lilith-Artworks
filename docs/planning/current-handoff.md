# 当前任务交接

更新时间：2026-12-04

本文件只记录**当前状况**：当前版本、基线、下一步与未完成事项的指针。整批实施与验证记录已
归入 `archive/`，未完成事项只写 `todo.md`。规则见文末「文档约束」。

## 当前版本

`dev` 上已切 `0.4.0-alpha.3`（过渡版本，未打标签）；五处版本字段、CHANGELOG 带日期小节、
`verify-metadata.mjs` 的版本→schema 登记（v7）与 README 版本 badge 已同步。批 1–12 与
alpha.4 的缺陷修复都已落地，alpha.4 尚未切版本。

`0.4.0-alpha.4` 是专门的缺陷修复版本：两轮代码审查剩余的 20 条 P2、两项从 `todo.md` 收编的
补强，以及复核时发现的离线作品调度饥饿，全部实施并通过自动验证。记录见
`archive/plans/2026-12-03-0.4-alpha4-defect-remediation.md` 与
`archive/records/2026-12-04-0.4-alpha4-closeout.md`。同一版本还追加架构收口与重复消除
（`2026-12-04-0.4-architecture-consolidation.md` 的 A/B 两批，约 30–40 个文件、940–1400 行）；
两批完成后一并切版本。

## 下一步

1. **实施架构收口**：按 `2026-12-04-0.4-architecture-consolidation.md` 完成 A 批（结构收口）与
   B 批（重复消除）；A2 先于 B3，其余可并行。
2. **切 alpha.4**：版本号、标签与切分时机由维护者决定；切版本时把 `CHANGELOG.md` 的
   `Unreleased` 落成带日期小节，并按 `docs/guides/release-policy.md` 同步五处版本字段与登记。
3. 验收缺口按 `todo.md` 的「0.4 验收待补」补齐；人工验收与压力测试仍只在维护者安排时执行，
   口径见 `docs/guides/validation.md`。修复缺陷不等于通过验收。
4. 0.3 线只接受修正：`main` 停在 `v0.3.0`；0.4 改动全部进 `dev`。
5. 版本号按实际切分确定，不预先固定 alpha 的数量或后续版本序列；alpha 版本不是正式版。

## 当前基线

- 分支模型：`main` = 0.3 发布线（停在 `v0.3.0` → `01d7c12`，只接 0.3 线修正）；`dev` =
  0.4 开发线，从 `01d7c12` 继续。
- 版本：五处版本字段为 `0.4.0-alpha.3`（过渡版本，未打标签）；最新标签仍是 `v0.3.0` →
  `01d7c12`。已切版本都对应 repository schema v7；批 10–12 与 alpha.4 不新增表或列，
  `artworks.storage_root` 与根队列 `external_directory` 仍用 v7 预留位。
- repository schema v7（每作品一库；0.3.0 基线是 v6，v4 → v5 随 0.3 alpha3、v5 → v6 随
  0.3 alpha5 落地）。GUI 自批 5 起按 v7 打开，旧仓库经开始界面显式升级；高于当前版本的
  仓库由旧程序直接拒绝。
- 0.3 的对比基线仍在 `archive/records/2026-10-18-0.3-baseline.md`（0.2 → 0.3.0-beta.1 的
  对比报告）；长期回归对照用 `stress_bench`。
- 运行要求：Windows + WebView2；素材板另需支持 WebGPU 与 BC7 纹理压缩的图形适配器（见
  `README.md` 的「运行环境」）。
- 签名：Authenticode 证书当前不可用，按发行政策走未签名发布并在发布说明中披露 SmartScreen
  影响；签名相关的人工门槛项暂无法执行。
- 平台层：`src-tauri/src/platform/` 是产品代码里平台分支的唯一入口（路径表示、文件管理器、
  剪贴板、进程信息），业务文件不写 `cfg` 分支，由 Windows CI 的 grep 检查把关；规则、例外登记表
  与「加平台清单」见 `docs/guides/platform.md`。这不等于已经支持 macOS。
- 项目定位：平面美术个人项目的资源、版本管理与发布工具。领域模块为 Library（作品树）、
  History/Backup（分支与增量历史）、Authenticity（成品与 C2PA/TrustMark）、Pin-board（素材板）。

## 文档约束

- 当前功能契约以 `docs/architecture/`、`docs/modules/` 与 `docs/guides/` 为准。
- **表层文档只保留当前状况、未完成事项与规划**：本文件与 `todo.md` 不累积历史——已完成批次、
  已通过的人工验收、被替代的计划与其他历史增量一律移入 `docs/planning/archive/`，并同步更新
  `docs/planning/archive/README.md` 的索引。
- 未完成事项只写入 `docs/planning/todo.md`；某项通过并归档后，同时从 `todo.md` 的待办/待验收
  段落与本文件中删除，不在表层留下“已通过”的痕迹。
- 历史增量的详细记录归 `archive/` 下对应日期的日志；版本、标签、人工门槛与产物口径归
  `docs/guides/release-policy.md`。
