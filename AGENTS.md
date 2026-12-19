# Lilith Artworks 工作约定

## 先选择上下文入口

代码任务先读 `docs/architecture/ai-reading-guide.md` 选择路由；不要默认通读整个仓库。先按任务范围选择一条路径，只有契约跨界时才补读相邻模块。

- 历史图、分支、精简、检查点、恢复或自动备份：先读 `docs/modules/history-and-backup.md` 的“上下文入口”，再进入 `src/modules/history/` 或 `src-tauri/src/history/`、`src-tauri/src/backup/`。
- 整仓备份选择、外置作品纳入清单与 v3 清单：随备份调度读 `docs/modules/history-and-backup.md`，再进入 `src-tauri/src/backup/`（`repository_backup.rs`）。
- 文件清理账本与两库清理队列（待清理条目、垃圾扫描、确认清理）：读 `docs/modules/history-and-backup.md` 的“模块边界”，再进入 `src-tauri/src/cleanup.rs`。
- 命令执行底座：协调器锁序、长任务配额、定向取消与 typed 错误分类：读 `docs/architecture/overview.md` 的“命令执行底座”，再进入 `src-tauri/src/app/command_runtime/`。
- 错误契约、i18n 文案表与生成 key 索引：读 `docs/architecture/overview.md` 的「命令执行底座」，再进入 `src-tauri/src/error.rs`、`src-tauri/src/i18n/`、`src-tauri/src/app/command_runtime/error.rs`、`locales/`、`tools/ci/gen-i18n-keys.mjs` 与 `tools/ci/check-i18n.mjs`（规则模块在 `tools/ci/i18n/`）。
- 跨模块中立契约（引用清单、灾备完整性校验 provider）：读 `docs/architecture/overview.md`，再进入 `src-tauri/src/contracts/`。
- Artwork 树、搜索、拖放或回收站：先读 `docs/modules/library.md`，再进入 `src/modules/library/` 或 `src-tauri/src/library/`。
- 仓库格式、v7 双库布局、表归属、作品库句柄或根库投影 outbox：先读 `docs/modules/library.md` 的「仓库打开与初始化」与「v7 跨作品功能」，再进入 `src-tauri/src/library/schema/`、`src-tauri/src/projection.rs` 或 `src-tauri/src/storage.rs`。
- 旧仓库升级、拆库迁移、升级执行器或迁移夹具：先读 `docs/modules/library.md` 的「仓库打开与初始化」，再进入 `src-tauri/src/library/upgrade/`（暂存、状态、提交与回退）、`src-tauri/src/library/schema/` 的 `probe.rs`、`source.rs`、`split.rs`，以及 `src-tauri/src/repository_lock.rs` 的维护租约。
- 开始界面、启动路由、新建/更换仓库或升级失败决策：先读 `docs/modules/library.md` 的「开始界面与启动路由」，再进入 `src/app/startup/`、`src-tauri/src/app/startup.rs`、`src-tauri/src/app/usecases/startup.rs` 与 `src-tauri/src/library/repository/discovery.rs`。
- 外置作品、作品根、导入作品文件夹、作品状态、可达性判据或作品库版本守卫、重新定位、转到库内：先读 `docs/modules/library.md` 的「外置作品与作品根」，再进入 `src-tauri/src/storage.rs`、`src-tauri/src/library/repository/import.rs` 或 `src-tauri/src/library/repository/external_admin.rs`。
- 素材板、画板画布、图片导入导出或画板回收站：先读 `docs/modules/pin-board.md`，再进入 `src/modules/pin-board/` 或 `src-tauri/src/pin_board/`。
- 发布、成品、C2PA、TrustMark 或识别：先读 `docs/modules/authenticity.md`，再进入 `src/modules/authenticity/` 或 `src-tauri/src/authenticity/`。
- 设置、窗口、托盘和应用生命周期：读 `docs/architecture/overview.md` 的“应用生命周期”，再进入 `src/app/` 或 `src-tauri/src/app/`、`src-tauri/src/lib.rs`。
- 仓储空间状态（数据库记录口径或磁盘扫描）：先读 `docs/modules/history-and-backup.md` 的“仓储空间状态”，再进入 `src-tauri/src/storage_overview/` 或 `src/app/RepositoryStoragePanel.tsx`。
- 样式问题：业务模块样式优先读对应 `src/styles/<module>.css`；`src/styles/index.css` 只保留基础控件和仍未拆出的共享规则。
- 日志与诊断（分档、新增日志的取舍、格式约定）：读 `docs/guides/logging.md`，再进入 `src/shared/diagnostics.ts` 或 `src-tauri/src/app/diagnostics.rs`。
- 界面文案、语言设置、托盘多语言、新增文案 key、加一门语言或改目标语言（英文、日文）译文：读 `docs/guides/i18n.md`（含「加一门语言」清单与语言登记表口径），中文措辞与三语术语主表读 `docs/guides/i18n-zh.md`，日文用词与措辞另读 `docs/guides/i18n-ja.md`，再进入 `locales/`、`src-tauri/src/i18n/`、`src/shared/i18n/` 与 `tools/ci/`（`gen-i18n-keys.mjs`、`check-i18n.mjs` 与 `i18n/` 规则模块）。
- 平台分支（路径表示、文件管理器、剪贴板、进程信息）：读 `docs/guides/platform.md`，再进入 `src-tauri/src/platform/`；业务代码里不写 `cfg` 分支，能力缺失按规范显式返回。
- 构建与验证：只读 `docs/guides/validation.md`，按用户要求选择轻量检查或完整验证；压力测试与本地 CI 预检（`npm run ci:local`）只随发布运行，不在日常开发或收尾阶段执行。
- 版本、CHANGELOG 与发布口径：只读 `docs/guides/release-policy.md`。
- 本轮尚未验收的工作：读 `docs/planning/current-handoff.md`；未完成事项查 `docs/planning/todo.md`，不要从旧聊天记录重建范围。

## 边界

- `src/modules/<module>/api.ts` 是前端调用该领域 Tauri 命令的唯一入口。
- `src/modules/<module>/types.ts` 只保存边界 DTO；纯前端图计算放模块自己的 model/helper 文件。
- `src-tauri/src/history/` 管图结构和 SQLite 事务，不读取 ChunkFile。
- `src-tauri/src/backup/` 管 snapshot/delta、恢复、精简、检查点和运行进度，通过 history API 改图。
- `src-tauri/src/app/` 管设置；托盘构建和应用生命周期仍由 `src-tauri/src/lib.rs` 管理。
- 不把认证模块、素材库模块和历史模块互相直接导入；跨模块流程由应用层或原生命令编排。
- `locales/<locale>/*.json` 是界面文案的唯一来源：Rust 与前端都从这里取，不在代码里拼界面句子；错误构造点不出现中文字面量，文件角色这类可变标注用 `common.label.*` 的 key。语言解析只在 `i18n::resolve_locale` 一处，前端不读 `navigator.language`。

## 提问与决策

- 面对显著不确定、且不同选择会实质影响程序行为、性能或架构的决策时，先向用户提问，不要替用户拍板。
- 但不要把思考责任推给用户：有明显最优解的决策直接选择并在答复中说明理由，不为走流程而专门提问；拿不准是否值得问时，倾向于先做可逆的小选择并如实标注。
- 提问时交代足够背景，并用直白的话说明各选项的后果，例如“会明显增加某功能的 CPU/内存占用”“会让架构更复杂、模块之间耦合变强”“以后改动 A 时总要连着改 B”这类具体表述，不堆砌术语；一次聚焦一个问题，有推荐项时先给推荐项。

## 文档与验证

- 当前有效事实写入 `docs/architecture/`、`docs/modules/` 和 `docs/guides/`。
- **表层文档零历史堆积**：`docs/planning/current-handoff.md` 与 `docs/planning/todo.md` 只写「现在」
  与「还没做完」。已完成批次、已通过的人工验收、被替代的计划、已落地并被模块文档吸收的维护者决策
  一律移入 `docs/planning/archive/`，按性质归入 `handoff/`、`plans/`、`reviews/`、`records/` 之一，
  按 `YYYY-MM-DD-<主题>.md` 命名（日期在前，类型由目录表达，文件名不再重复写 `plan` 或
  `handoff-log`；跨若干天的日志用 `YYYY-MM-DD-to-YYYY-MM-DD-<主题>.md`，只有一份主日志时可省主题），
  并同步更新 `docs/planning/archive/README.md` 的索引；然后从表层删除——包括
  「已通过」「已收尾」「已于某日完成」这类痕迹。
  **每个批次结束时、每次切版本时、提交前各查一次**，不要攒到下一次整理。
- **用户文档面向观众**：`docs/user/` 与根 `README.md` 写给人看，按根 `README.md` 的陈述式写法
  组织——以软件、仓库、作品为主语，不用第二人称，也不用内部标识、阶段编号、实现机制与逐条断言
  编号；说清会发生什么、数字是多少。技术明细写进 `docs/guides/` 的对应文档（压力测试的逐组明细
  在 `docs/guides/stress-test-evidence.md`），用户文档只留结论、关键数字与限制。新增或更新用户
  文档时按这条复查，不要让技术明细与对话语气回流。
- **正式版前逐字复查**：切 `X.Y.0` 正式版前，逐字逐句通读除 `docs/planning/archive/` 外的全部
  长期维护文档（根 `README.md`、`SECURITY.md`、`docs/` 全部），确认每条描述与当前代码一致，删掉
  已失效的历史堆积——旧轮次数据、已完成批次记录、被替代的口径、不再成立的数字与版本引用——并把
  复查结论与删除项写进当次归档日志。候选版本（alpha / beta / rc）不做这项全量复查，只做与改动
  相关的同步。
- 代码入口或契约改变时同步更新模块文档。不要把“计划实现”写成“已经验收”。
- 版本号**滞后**：日常改动不改动五处版本字段，也不新建版本小节；改动一律写入 `CHANGELOG.md` 顶部的 `## Unreleased` 暂存段，绝不写回带日期的版本小节。切版本与打标签由用户单独决定。条目按改动分量写（大改多写、小改一两句，小到不值得读者知道就不写），不套固定模板；同一未发布功能的后续修复并入原条目，不另起 `Changed` / `Fixed`，实施过程、修复清单与验证结论不算改动记录；切版本把 `Unreleased` 落成带日期小节时，按发行政策对该小节做小结与压缩（仅针对冗余内容，不为压缩而压缩），完整口径见 `docs/guides/release-policy.md` 的「CHANGELOG 写法」。
- 默认做与改动匹配的类型、格式和静态检查；完整编译、GUI 流程与大文件测试由用户明确安排。`src-tauri/tests/` 下的压力测试（取消、崩溃、大文件端到端）只在发布前由用户显式发起，日常开发与任何收尾阶段都不运行，详见 `docs/guides/validation.md` 的「压力测试：只在发布前运行」。

## Git 管理

- 代理直接暂存并创建 Git 提交。每个边界清晰、已完成对应验证的阶段结束时，用 `git add` 精确加入该阶段文件后提交：提交信息包含清晰具体的英文祈使句主题和说明行为变化与验证结果的提交正文；不能只给提交范围或主题。
- 代理不自动执行 `git push`，是否推送、推送到哪个远端由用户决定。
- 建议提交范围与当前阶段一致；保留并谨慎处理已有用户改动，不夹带无关文件，也不为制造整洁提交而回退用户内容。
- 只做一次必要的差异与验证结果核对，不反复运行 `git status`、`git log` 等命令确认同一事实。
- 建议提交主题使用清晰、具体的英文祈使句；文档与其对应代码归入同一阶段提交。

### 提交信息格式

- 主题行：英文祈使句、首字母大写、句末不加句点、长度不超过 72 字符；只用一句话概括该阶段最主要的改动，其余内容放进正文，不用 `and` 串联多组改动。
- 主题与正文之间空一行；正文硬换行宽度统一为 72 字符；多条目用 `- ` 列表，每条以句点结尾。
- 不使用 `type(scope):` 这类 Conventional Commits 前缀；改动分类统一体现在 `CHANGELOG.md` 的 Added / Fixed / Changed 小节。
- 正文先写行为变化与原因，再写验证结果；只描述事实，不写“计划实现”的内容。
- 重建仓库、初始导入类提交允许沿用过去式或名词短语（如 `Initial commit`），不为了格式统一而改写它们。

### 改写历史

- 仅存在于本地、尚未推送的提交可以自由改写；改写前先建保险分支（如 `backup/before-rewrite`），并用 `--committer-date-is-author-date` 保留原始提交日期。
- 已推送到远端或带有 tag 的提交默认不改写：改写会改变 commit id，需要 `git push --force-with-lease` 并重新指向 tag。确需改写时先向用户说明影响范围并取得确认。
