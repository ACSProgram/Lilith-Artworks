# 当前任务交接

更新时间：2026-12-02

本文件只记录**当前状况**：当前批次状态、当前基线，以及未完成事项的指针。历史增量（已完成批次、
已通过的人工验收、被替代的计划）一律在 `archive/`，不在本文件累积；未完成事项只写 `todo.md`。
规则见文末「文档约束」。

## 当前批次状态

0.4 在 `dev` 上实施，基线是 `0.3.0`（标签 `v0.3.0` → `01d7c12`），repository schema v6，
目标是 v7（每作品一库）。计划分 `0.4.0-alpha.1`（批 1–6）与 `0.4.0-alpha.2`（批 7–9），
正文见 `0.4-artwork-database-upgrade-scheduling-and-identification-plan-draft-2026-10-22.md`。

批 1–6 的代码已落地并提交（v7 双库、作品级命令与句柄、拆库迁移、升级执行器、跨作品多库化、
开始界面与启动路由），版本已切到 `0.4.0-alpha.1`（过渡版本，未打标签）：五处版本字段、
版本→schema 登记、CHANGELOG 与用户文档已同步。运行期自批 5 起按 v7 打开：主界面只在
开始界面确认「有地址 + 可读 + v7 + 无待处理升级」后挂载，旧仓库经显式升级后进入，新建
仓库直接建 v7。首次打开升级后的仓库会跑自检，通过后正常退出时删除旧根库。headless 仍按
v6（`library::current_schema_version()`）判断仓库版本，v1–v5 不再静默迁移。

**alpha.1 的已知限制**：识别搜索与按标识符解码仍只查根库 `certification_records`，在 v7
仓库上不可用，已记入 CHANGELOG 的 Known limitations；计划 §8.2 把改用根库
`certification_index` 排在批 8。素材板、认证（默认配置、记录查询、发布目标）与重置作品历史
的跨库 SQL 已于 2026-12-02 修复并补了 v7 每作品一库的夹具与回归；验收用例在中断矩阵等场景
上仍有缺口。两类事项都写在 `todo.md`，核查范围与证据见
`archive/reviews/2026-12-01-0.4-alpha1-acceptance.md`。

## 下一步

1. 补齐 alpha.1 的验收用例：§11.2 中断矩阵、升级后逐节点 restore 比对、根库与作品库的
   完整性断言、命令作用域与作品库路径旁路守护、多库备份单库损坏、新建仓库边界。
2. 批 7：锁与调度（owner lock 引用计数、每作品闸门、跨作品屏障与锁序、成本档位与
   `TaskBudget`、有界长任务池、前台优先 + FIFO、状态列表与定向取消）。
3. 批 8：把识别搜索与按标识符解码改到根库 `certification_index`（命中后回作品库取完整
   记录），消除 alpha.1 的已知限制。
4. 批 10 排在 alpha.2 之后（0.5.0）：外置作品——作品库与载荷放在仓库之外的盘，入口是作品
   列表右键菜单。设计见计划 §15；v7 根库已预置 `artworks.storage_root`（无读写），因此不涉及
   schema 变更，也不需要 v8 迁移。
5. 0.3 线只接受修正：`main` 停在 `v0.3.0`；0.4 改动全部进 `dev`。
6. 发布前压力测试、`manual` 8 GiB 档与 GUI 验收仍只在维护者安排时执行，口径见
   `docs/guides/validation.md`。

## 当前基线

- 分支模型：`main` = 0.3 发布线（停在 `v0.3.0` → `01d7c12`，只接 0.3 线修正）；`dev` =
  0.4 开发线，从 `01d7c12` 继续。
- 版本：五处版本字段为 `0.4.0-alpha.1`（过渡版本，未打标签）；最新标签仍是 `v0.3.0` →
  `01d7c12`。`0.4.0-alpha.2` 切版本时按 `docs/guides/release-policy.md` 改五处字段并登记
  schema 映射（v7）。
- repository schema v7（每作品一库；0.3.0 基线是 v6，v4 → v5 随 0.3 alpha3、v5 → v6 随
  0.3 alpha5 落地）。0.4 的 alpha.1 与 alpha.2 都对应 v7；GUI 自批 5 起按 v7 打开，旧仓库
  经开始界面显式升级。高于当前版本的仓库由旧程序直接拒绝。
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
