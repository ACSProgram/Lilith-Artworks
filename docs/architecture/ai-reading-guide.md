# AI 阅读引导

这是代码任务的第一入口。按下面选择一条路由，只读对应契约与实现文件；仅当需要跨模块调用或数据库 schema 契约时才读取相邻模块。

## 路由

| 问题 | 起点文档 | 实现位置 |
| --- | --- | --- |
| 作品树、搜索、拖放、回收站 | `docs/modules/library.md` | `src/modules/library/`、`src-tauri/src/library/` |
| 仓库格式、v7 双库布局、表归属、作品库句柄、根库投影 outbox | `docs/modules/library.md` 的「仓库打开与初始化」与「v7 跨作品功能」 | `src-tauri/src/library/schema/`（`mod.rs`、`v7.rs`、`migrate.rs`、`validate.rs`、`probe.rs`、`source.rs`、`split.rs`）、`src-tauri/src/projection.rs`、`src-tauri/src/storage.rs` |
| 外置作品、作品根、导入作品文件夹、作品状态与作品库版本守卫、重新定位、转到库内 | `docs/modules/library.md` 的「外置作品与作品根」 | `src-tauri/src/storage.rs`（作品根解析、受管条目、句柄、版本守卫）、`src-tauri/src/library/repository/import.rs`、`src-tauri/src/library/repository/external_admin.rs`（列表/重新定位/转到库内）、`src-tauri/src/library/repository/tree.rs`（摘要状态）、`src/app/settings/ExternalArtworkSettingsPage.tsx`、`src/modules/library/LibraryModule.tsx` |
| 旧仓库升级、拆库迁移、升级执行器、迁移夹具 | `docs/modules/library.md` 的「仓库打开与初始化」与「开始界面与启动路由」 | `src-tauri/src/library/upgrade/`（暂存、状态、指纹、提交、回退、自检）、`src-tauri/src/library/schema/`（`probe.rs` 只读探测、`source.rs` v1–v5 在线备份与冻结链、`split.rs` v6 → v7 搬运与投影初建）、`src-tauri/src/repository_lock.rs`（维护租约）、`src-tauri/src/platform/file.rs`（原子替换与可用空间） |
| 开始界面、启动路由、新建/更换仓库、失败决策 | `docs/modules/library.md` 的「开始界面与启动路由」与 `docs/architecture/overview.md` 的「应用生命周期」 | `src/app/startup/`（`StartupScreen.tsx`、`useStartupController.ts`）、`src-tauri/src/app/startup.rs`（命令）、`src-tauri/src/app/usecases/startup.rs`（探测/新建/采用/升级/自检）、`src-tauri/src/library/repository/discovery.rs`（`initialize_v7`、v7 就绪检查） |
| 分支、提交、创建分支、恢复、精简、检查点、节点缩略图 | `docs/modules/history-and-backup.md` | `src/modules/history/`、`src-tauri/src/history/`（含根库每作品调度摘要 `schedule_summary.rs`）、`src-tauri/src/backup/`、`src-tauri/src/preview/` |
| 文件清理账本与两库清理队列（待清理条目、垃圾扫描、确认清理） | `docs/modules/history-and-backup.md` 的「上下文入口」与「模块边界」 | `src-tauri/src/cleanup.rs`（含根库 `cleanup_dirty` 标记） |
| 命令执行底座：协调器锁序、长任务配额、定向取消、typed 错误分类 | `docs/architecture/overview.md` 的「命令执行底座」 | `src-tauri/src/app/command_runtime/` |
| 错误契约、i18n 文案表与生成 key 索引 | `docs/guides/i18n.md`、`docs/architecture/overview.md` 的「命令执行底座」 | `src-tauri/src/error.rs`、`src-tauri/src/i18n/`、`src-tauri/src/app/command_runtime/error.rs`、`locales/`、`tools/ci/gen-i18n-keys.mjs`、`tools/ci/check-i18n.mjs`（规则模块在 `tools/ci/i18n/`） |
| 界面语言设置、托盘多语言、新增文案 key、加一门语言、目标语言译文与字体 | `docs/guides/i18n.md`（日文用词另读 `docs/guides/i18n-ja.md`） | `src-tauri/src/i18n/`、`src-tauri/src/platform/locale.rs`、`src-tauri/src/app/settings/`、`src/shared/i18n/`、`src/app/useSettingsController.ts`、`src/app/AppRuntimeProvider.tsx`、`locales/`、`src/styles/index.css` |
| 改界面文案的措辞、统一术语、润色中文或核对英日译文 | `docs/guides/i18n-zh.md`（中文句式与三语术语主表，术语冲突以它为准）、`docs/guides/i18n-ja.md` | `locales/zh-CN/`、`locales/en-US/`、`locales/ja-JP/`、`tools/ci/check-i18n.mjs`（规则模块在 `tools/ci/i18n/`） |
| 跨模块中立契约：引用清单与灾备完整性 provider | `docs/architecture/overview.md` 的跨模块旁路说明 | `src-tauri/src/contracts/` |
| 无界面命令行入口（headless，仅压力测试调用真实可执行文件） | `docs/architecture/overview.md` 的无界面入口段、`docs/guides/validation.md` 的「压力测试」 | `src-tauri/src/headless.rs`、`src-tauri/src/stage_markers.rs`（检查点阶段 id） |
| 发布、成品、C2PA、TrustMark、识别 | `docs/modules/authenticity.md` | `src/modules/authenticity/`、`src-tauri/src/authenticity/` |
| 素材板、画板、图片导入导出、画板回收站、笔迹、图层、整画布导出 | `docs/modules/pin-board.md` | `src/modules/pin-board/`、`src-tauri/src/pin_board/` |
| 设置、托盘、窗口生命周期 | `docs/architecture/overview.md` | `src-tauri/src/app/settings/`（`model`/`service`/`state`/`window`/`commands`）、`src/app/SettingsDialog.tsx`、`src/app/settings/`、`src-tauri/src/lib.rs` |
| 仓储空间状态（数据库记录口径、磁盘扫描） | `docs/modules/history-and-backup.md` 的「仓储空间状态」 | `src-tauri/src/storage_overview/`、`src/app/RepositoryStoragePanel.tsx` |
| 确认弹窗、滑动确认等无领域语义的共享 UI | `docs/architecture/overview.md` 的「前端共享控件」 | `src/shared/` |
| 构建、格式、静态检查 | `docs/guides/validation.md` | 只运行与改动匹配的检查 |

## 读序

1. 先读所选模块文档和 `docs/planning/current-handoff.md`（当前批次状态）；未完成事项查
   `docs/planning/todo.md`，历史批次记录见 `docs/planning/archive/`。0.4 的计划正文已归档到
   `docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`，
   需要背景或验收口径时再查对应章节。模块文档已同步 v7 双库、升级执行器、跨作品多库、
   开始界面/启动路由、锁与调度、识别投影与前台任务、素材板文字样式，以及外置作品、作品根、
   备份选择与清单 v3、作品级锁和管理页。
2. 再读前端 `types.ts`/`api.ts` 或 Rust `model.rs`/`commands.rs`，确认 DTO 与命令契约。
3. 最后读实现。数据库工作进入领域仓储；ChunkFile 格式只在必要时进入 `backup/chunk_file/`（`format.rs` 是字节布局，`store.rs` 是段读取，`snapshot.rs`/`delta.rs` 是写入与链解析），`.clip`/`.psd` 容器边界读 `format/container.rs`，节点缩略图抽取读 `preview/`。

## 边界

- 前端模块之间不互相导入；跨模块流程在 `src/app/` 编排。
- 跨模块的确认交互复用 `src/shared/ConfirmDialog.tsx`；不可逆的高风险操作置
  `slideToConfirm: true`，测试里驱动该控件用 `src/shared/slideToConfirmTesting.ts`。语义与
  共享控件清单见 `docs/architecture/overview.md` 的「前端共享控件」，不要另写第二套确认、
  拖拽或二段式点击控件。
- Tauri 命令是薄适配器：仓库入口统一经 `OperationCoordinator` 与 `CommandContext`，业务入口
  放在 `src-tauri/src/app/usecases/`，GUI 与 headless 共享；跨领域流程由 `app/workflows.rs`
  编排。分层见 `docs/architecture/overview.md` 的「命令执行底座」。
- 跨模块公开函数返回 `AppError`，Tauri 命令边界返回 `CommandError`；错误文案只写入
  `locales/` 并引用生成的 `keys::*` 常量，不在错误通道里按中文文案分类或拼接用户文案。
- `api.ts` 的调用方：读取、mutation 与运行状态由各自 controller 负责；素材板的窗口全屏、
  导出目录选择与渲染器纹理读写是直接调用它的无状态路径。controller 的请求代次、busy/错误上报
  与事件订阅分别来自 `useRequestEpoch.ts`、`useAsyncOperation.ts` 与
  `useRuntimeSubscription.ts`，不各自持有计数器或 `listen`。目录契约与各模块的分工见
  `docs/architecture/overview.md` 的「前端模块契约与事件消费」。
- `src/modules/<module>/api.ts` 是该领域 Tauri 命令的唯一前端入口。
- `history` 只管理 SQLite 图元数据，不读取 ChunkFile；`backup` 负责物化与调度。
- `preview` 只读传入的文件、返回派生缩略图，不写仓库文件也不进 ChunkFile；提交时来源是工作文件，手动刷新时由 backup 把节点内容物化到 `temp/` 再交给它；任何失败只让该节点没有预览。判断「某节点的格式有没有抽取器」走 `preview::supports_preview`，它只看分支工作文件的扩展名（节点自身存的是 ChunkFile 容器），只用于决定前端要不要给出预览占位。
- `pin_board` 直接注册 Tauri 命令（不经 `app/workflows.rs`）：浏览走 `run_read`，
  变更走 `run_repository_write`。画板不进入分支历史；持久化边界与 DDS 布局见
  `docs/modules/pin-board.md`。
- 认证发布检查点由 `src-tauri/src/app/usecases/authenticity.rs` 调用公开的
  `backup::ensure_checkpoint` 建立；`authenticity` 模块本身不导入 backup、不读取 `chunk_file/`。
- 破坏性历史操作经 `src-tauri/src/history/deletion_repository.rs` 进入；普通图操作经
  `history/repository/`（`branches.rs` 分支读写、`graph.rs` 提交与链、`storage.rs` 存储元数据与缩略图），
  节点校验状态经 `verification_repository.rs`，调度候选与分支状态经 `schedule_repository.rs`。
- 发布状态与 `final_artifacts` 绑定经 `src-tauri/src/authenticity/publication_repository.rs` 进入；
  认证配置与记录查询经 `authenticity/repository.rs`。

## 变更规则

复用共享基础设施与既有 DTO。不要在领域仓储中重复数据库连接设置、路径归一化、ID 生成或错误
格式化。跨模块流程在应用命令层编排。入口点或契约变化时更新架构/模块文档；未完成工作写入
`docs/planning/todo.md`，当前批次状态写入 `docs/planning/current-handoff.md`。这两份是表层文档，
只保留当前状况、未完成事项与规划：已完成批次与已通过的验收搬入 `docs/planning/archive/`（按
`handoff` / `plans` / `reviews` / `records` 归类，文件名 `YYYY-MM-DD-<主题>.md`，并同步其
`README.md` 索引）后从表层删除。
