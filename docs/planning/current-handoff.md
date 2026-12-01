# 当前任务交接

更新时间：2026-12-01

本文件只记录**当前状况**：当前批次状态、当前基线，以及未完成事项的指针。历史增量（已完成批次、
已通过的人工验收、被替代的计划）一律在 `archive/`，不在本文件累积；未完成事项只写 `todo.md`。
规则见文末「文档约束」。

## 当前批次状态

0.4 在 `dev` 上实施，基线是 `0.3.0`（标签 `v0.3.0` → `01d7c12`），repository schema v6，
目标是 v7（每作品一库）。计划分 `0.4.0-alpha.1`（批 1–6）与 `0.4.0-alpha.2`（批 7–9），
正文见 `0.4-artwork-database-upgrade-scheduling-and-identification-plan-draft-2026-10-22.md`。

批 1–3 已完成 v7 双库定稿、作品级命令与句柄化、拆库迁移底座；批 6 已完成跨作品多库化
（投影 outbox、树/搜索、删除与清理、空间统计、整仓备份、调度候选与空闲校验）。批次记录见
`archive/records/2026-12-01-0.4-batch-1-v7-schema-layout.md`、
`archive/records/2026-12-01-0.4-batch-2-artwork-scope-commands.md`、
`archive/records/2026-12-01-0.4-batch-3-split-migration.md` 与
`archive/records/2026-12-01-0.4-batch-6-cross-artwork-multi-db.md`。

运行期仍是 v6 单库：`ArtworkHandle` 只在根库为 v7 时打开作品库，升级执行器（批 4）与
开始界面（批 5）尚未接线，因此产品入口还不会打开 v7 仓库。v7 的多库路径由单测夹具覆盖。

## 下一步

- 批 4：升级执行器——维护租约、载荷指纹、SQLite 快照、暂存目录、原子提交、批次标识、
  回退、自检与旧根库清理、中断恢复、headless；直接复用批 3 的探测、源库准备与拆库入口，
  并在启动流程调用 `projection::replay_all`。
- 批 5：开始界面 13 个状态、升级进度、备份入口、失败决策与启动路由；与批 4 的后端契约衔接。
- 批 7 在批 6 之后可并行准备（锁与调度），但依赖批 6 的多库读取已落地。
- 批 10 排在 alpha.2 之后（0.5.0）：外置作品——作品库与载荷放在仓库之外的盘，入口是作品列表
  右键菜单。设计见计划 §15；v7 根库已预置 `artworks.storage_root`（无读写），因此不涉及
  schema 变更，也不需要 v8 迁移。
- 0.3 线只接受修正：`main` 停在 `v0.3.0`；0.4 改动全部进 `dev`。
- 发布前压力测试、`manual` 8 GiB 档与 GUI 验收仍只在维护者安排时执行，口径见
  `docs/guides/validation.md`。

## 当前基线

- 分支模型：`main` = 0.3 发布线（停在 `v0.3.0` → `01d7c12`，只接 0.3 线修正）；`dev` =
  0.4 开发线，从 `01d7c12` 继续。
- 版本：五处版本字段为 `0.3.0`；最新标签 `v0.3.0` 指向 `01d7c12`。0.4 切版本时按
  `docs/guides/release-policy.md` 一起改五处字段并登记 schema 映射。
- repository schema v6（v4 → v5 随 0.3 alpha3 落地，v5 → v6 随 0.3 alpha5 落地）；0.4 目标
  是 v7（每作品一库），alpha.1 与 alpha.2 都对应 v7。高于当前版本的仓库由旧程序直接拒绝。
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
