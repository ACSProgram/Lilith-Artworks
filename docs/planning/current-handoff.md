# 当前任务交接

更新时间：2026-12-03

本文件只记录**当前状况**：当前版本、基线、下一步与未完成事项的指针。整批实施与验证记录已
归入 `archive/`，未完成事项只写 `todo.md`。规则见文末「文档约束」。

## 当前版本

`dev` 上已切 `0.4.0-alpha.2`（过渡版本，未打标签）：五处版本字段、CHANGELOG 带日期小节、
`verify-metadata.mjs` 的版本→schema 登记（v7）与 README 版本 badge 已同步。批 1–6（基础：
拆库与显式升级）与批 7–9（功能：按作品并行、识别投影、素材板文字样式）的代码均已落地，
实施与验证记录见 `archive/records/2026-12-02-0.4-alpha.2-batches-7-9.md` 及此前各批次记录。
批 10（外置作品底座）、批 11（生命周期：移出库/清理数据、回收站勾选、`external_directory`
清理、空间两栏）与批 12（备份外置选择与清单 v3、作品级锁、批量重新定位、外置作品管理页、
转到库内）代码已在 `dev` 上落地但未切版本：作品根与受管条目、句柄带物理根、逻辑路径
零迁移、清理边界、按作品根的扫描与 temp 清扫、作品状态徽标、作品库版本守卫、右键导入，
删除与扫描语义，以及外置作品的互斥锁与跨机器恢复路径；行为变化记在 `CHANGELOG.md` 的
`Unreleased`。批 10–12 的实施与一次只读审查后的整改见
`archive/records/2026-12-03-0.4-batches-10-12-external-artworks.md`。

## 下一步

1. 按 `todo.md` 补齐剩余验收缺口：多库备份指名损坏作品、画板回收站隔离、新建仓库三种拒绝、
   开始界面 13 个状态，以及批 7/8/9 的验收用例；这些项在切版本前已存在，切版本不等于验收通过。
2. 人工验收与压力测试仍只在维护者安排时执行，口径见 `docs/guides/validation.md`。
3. 批 10–12 代码已落地，验收缺口见 `todo.md`；下一步是维护者安排的人工验收与换机器恢复演练
   （含以备份包 `external-artworks` 批量重新定位）。外置作品整体计划对应 `0.4.0-alpha.3`，
   版本号按实际切分确定，范围与阶段拆分见归档计划
   `archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md` §15。
4. 0.3 线只接受修正：`main` 停在 `v0.3.0`；0.4 改动全部进 `dev`。
5. 版本号按实际切分确定，不预先固定 alpha 的数量或后续版本序列；alpha 版本不是正式版。

## 当前基线

- 分支模型：`main` = 0.3 发布线（停在 `v0.3.0` → `01d7c12`，只接 0.3 线修正）；`dev` =
  0.4 开发线，从 `01d7c12` 继续。
- 版本：五处版本字段为 `0.4.0-alpha.2`（过渡版本，未打标签）；最新标签仍是 `v0.3.0` →
  `01d7c12`。已切版本都对应 repository schema v7；批 10 不新增表或列，`artworks.storage_root`
  与根队列 `external_directory` 仍用 v7 预留位。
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
