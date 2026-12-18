# Artwork 树模块

## 上下文入口

- 页面选择、菜单、弹窗和渲染：`src/modules/library/LibraryModule.tsx`
- 树读取、搜索、mutation、回收站和请求代次：`src/modules/library/useLibraryController.ts`
- 新建/重命名与回收站弹窗：`src/modules/library/LibraryDialogs.tsx`
- 命令菜单、空状态与节点概览：`src/modules/library/LibraryViews.tsx`
- 树渲染与拖放：`src/modules/library/LibraryTreeView.tsx`
- 多选与树计算：`src/modules/library/tree.ts`
- 前端命令和类型：`src/modules/library/api.ts`、`types.ts`；`api.ts` 只由 controller 消费
- Rust 单领域命令边界：`src-tauri/src/library/mod.rs`
- 创建 Artwork、永久删除和清空回收站的业务入口：`src-tauri/src/app/usecases/library.rs`；
  Tauri 适配器在 `src-tauri/src/app/workflows.rs`，与 headless 共享同一 use-case。
- 仓库格式与 schema：`src-tauri/src/library/schema/`（`mod.rs` 常量与建表、`v7.rs` 双库建表与表归属、`migrate.rs` 迁移、`validate.rs` 校验）
- 仓库升级执行器（暂存构建、提交、回退、自检与中断恢复）：`src-tauri/src/library/upgrade/`；维护租约在 `src-tauri/src/repository_lock.rs`
- 开始界面与启动路由（探测、新建/采用、升级决策、进度、自检、退出）：`src/app/startup/`、`src-tauri/src/app/startup.rs`、`src-tauri/src/app/usecases/startup.rs`
- 根库投影 outbox 的应用与重放：`src-tauri/src/projection.rs`
- 仓库定位、Library 查询与事务：`src-tauri/src/library/repository/`（`discovery.rs` 定位/初始化/备用库迁移、`tree.rs` 树 CRUD 与搜索、`trash.rs` 回收站与永久删除、`external.rs` 回收站里的外置作品清理勾选列表、`external_admin.rs` 外置作品管理/批量重新定位/转到库内、`import.rs` 导入作品文件夹）
- 作品根解析、受管条目与作品库版本守卫：`src-tauri/src/storage.rs`（`artwork_directory`、`ArtworkHandle::root` / `resolve` / `logical_path`、`resolve_managed_artwork_path`、`managed_usage`、`IGNORED_SYSTEM_FILES`）

## 交互

- 分组可以任意嵌套，Artwork 是叶节点。
- 单击选择节点；单击分组同时切换展开。`Ctrl`/`Command` 切换单项选择，`Shift` 选择当前可见范围。
- 拖动已选择节点会按树中的显示顺序批量移动。分组中央表示移入，节点上下边缘表示同级前后排序；拖到“全部作品”移动到根级。
- 新建 Artwork 必须填写标题和初始分支标题；工作文件可选。选择工作文件时 Rust 负责绝对路径、普通文件、仓库外路径和同 Artwork 分支路径唯一性检查；留空时分支 `source_path` 记为空字符串，之后可在历史页清除或重新选择路径，自动备份与主动提交对该分支不可用（见 history-and-backup 文档），但素材板等功能不受影响。
- 搜索匹配节点标题与 Artwork 主分支工作文件路径；选择结果会展开完整祖先路径并定位节点。
- 侧栏底部统计固定在树滚动区之外，同时显示分组数和 Artwork 数；回收站入口显示当前项目数量，树滚动和侧栏高度变化不会带走入口。
- 右键菜单与「新建」菜单都使用共享 `ContextMenu`：提供新建、导入作品文件夹、重命名和移到回收站，并统一 Escape、外部点击、滚动与窗口缩放关闭。服务端再次校验叶节点、循环移动和多选父子去重，不依赖前端保证数据完整性。
- 「导入作品文件夹…」只出现在根级与分组节点上，导入目标是右键的分组本身（在“全部作品”上则导入到根级）。文件夹由系统对话框选择，命令再按 fs scope 授权一次；成功后展开目标分组并刷新作品树，失败原因直接显示在统一错误通道。
- Library 不直接导入应用、History 或 Authenticity 模块。应用层注入 Artwork 工作区渲染器、文件清理重试和自动备份关闭通知的目标查询，并把认证记录或待处理分支转换为应用层导航目标；Library 只负责展开祖先、切换当前 Artwork 和保存定位目标。
- 界面文案从 `src/shared/i18n` 取 `t` / `useT`，key 位于 `locales/zh-CN/library.json`（共享控件与公共操作在 `common.json`，应用级提示在 `app.json`）；树、回收站与对话框里的时间统一用 `formatDateTime` / `formatDate(ms, locale)` 并由 `useLocale()` 提供 locale，不再写死 `"zh-CN"` 或调用不带 locale 的 `toLocale*`。
- `useLibraryController.ts` 是 `library/api.ts` 的唯一消费者。仓库切换会递增请求代次并清空旧树、选择、搜索和回收站状态；树、搜索与回收站读取各有一份读取代次，旧仓库或同仓库更早的读取回来时直接丢弃，不能覆盖新状态。成功的仓库写操作经统一 `AppEvent` 的 `repositoryChanged` 即时刷新作品树；30 秒刷新保留为后台调度写库（没有事件）与丢事件的兜底。`LibraryModule.tsx` 只编排选择、上下文菜单、编辑器、回收站窗口和 Artwork 工作区渲染。
- `src/app/App.settingsPage.test.tsx` 覆盖从设置页「更换仓库…」切到复用相同 Artwork/branch UUID 的克隆仓库 B：开始切换即卸载 A，B 不继承 Artwork/分支选择，A 的延迟搜索结果不能回流。

当前批次状态见 `docs/planning/current-handoff.md`，未完成事项见 `docs/planning/todo.md`。

## 仓库打开与初始化

- 仓库位置与新建/升级统一走开始界面。设置页只读展示当前路径，并提供「更换仓库…」入口：关闭设置后打开开始界面，由它探测候选目录、新建 v7 仓库或显示升级说明。GUI 不再经由设置保存静默初始化或迁移旧库。
- 开始界面用只读探测确定候选目录状态：`missing`、`not_directory`、`empty_directory`、`repository`（含可迁移的旧文件名数据库）与 `non_repository_directory`；已有数据库时再读 `repository_meta.schema_version` 区分旧版本、当前版本与过新版本。探测不创建目录、不改名备用库，也不执行迁移。
- 新建仓库由 `create_startup_repository` 调 `library::initialize_v7`：只接受空目录或不存在的目录，直接建 v7 根库与 `artworks/`、`temp/`，并把路径写入设置。`initialize`（v6 建库与迁移链）仍供无头入口与迁移夹具使用，不再是 GUI 的新建路径。
- `save_app_settings(settings, allow_create)` 仍是设置页保存的入口，但 GUI 不再通过它更换仓库；`allow_create` 的建库分支保留给无头入口与测试。保存路径在取跨进程 owner lock 之前先跑只读预检（`check_repository_target`），被拒绝的保存不会在用户选中的目录里留下锁库等运行时文件。
- 已配置路径的状态查询、Library/历史/认证命令、清理重试和后台调度都通过应用状态的统一仓库就绪入口，只打开现有数据库，不具备隐式创建能力。就绪入口接受 v7 根库（只校验根库完整性、版本与投影重放，作品库按需打开）；v6 及更早的迁移链只保留给无头入口与迁移夹具，GUI 在进入主界面前已由开始界面保证版本是 v7。
- 如果已配置目录不存在、被外部清空或缺少 `lilith-artworks.sqlite3`，仓库状态返回不可用并保留目录原状；用户需要重新选择新仓库，或先把数据库从备份恢复到原目录。
- 共享 `storage::open` 使用不带 `CREATE` 的 SQLite `READ_WRITE` 打开标志；缺少数据库时直接失败，不生成无 schema 的占位文件。显式初始化负责新 schema 和受控目录创建。
- `AppState` 按当前仓库路径缓存完整校验状态。首次访问、启动状态读取和设置保存执行 `integrity_check(1)`、`foreign_key_check`、format/version、实体 UUID、受控相对路径、分支工作文件路径和持久化 SHA-256 格式校验，并记录校验耗时；同一路径的后续命令只检查标准数据库仍存在且 format/schema version 仍为当前值。v7 仓库的完整校验只覆盖根库（`validate_v7_root`），作品库在选中作品时打开并校验，单个作品库损坏不会让整个仓库不可用。轻量检查失败会立即清除缓存，下一次访问必须重新完成完整校验。
- 仓库命令分三级进入：读命令（树、搜索、回收站列表、历史、设置快照）共享仓库租约并运行在后台线程，长备份、恢复或精简期间仍然可用；同进程的写命令先在**按作用域**的写入闸门里按优先级排队（Shutdown > Foreground > Interactive > Background，等待有上限且可取消；后台优先级只 try、拿不到即让位），再取得跨进程仓库 owner lock，之后额外持有作品或仓库操作锁。作品级写命令（历史、发布、素材板）使用「仓库根 + 作品 ID」闸门与作品操作锁，同一作品串行、不同作品可并行；整仓写（作品树、清理队列、设置切换）使用全仓闸门与仓库操作锁。**跨作品屏障**在闸门之前获取：普通作品操作取共享，整仓备份、垃圾扫描、永久删除、全库扫描与升级取独占。**跨进程 owner lock 在进程内按引用计数共享**：第一个写者取得内核锁，后续同进程写者共享，最后一个释放；因此同进程的第二个写者不再互相返回 `repository_busy`。跨进程边界不变——另一个进程持 owner lock 时仍立即以 `repository_busy` 拒绝（文案「仓库正在被另一个进程写入；不支持同一仓库的多进程写入」）。进程内排队超时或与本进程写者竞争失败同样返回 `repository_busy`（可重试），但文案为「仓库正在写入，请稍后重试」。只有切换仓库的流程独占仓库租约与屏障，等待全部在途命令结束后再替换路径（GUI 由开始界面的采用/新建命令承担，不再经由设置保存）。切换后 `AppShell` 以 ready 仓库路径作为 Library/Artwork 工作区身份，并在开始界面确认后等仓库状态刷新到同一次探测才挂载，因此仓库 A 与克隆仓库 B 即使包含相同 UUID，旧请求和选择也不会复用到 B。
- 发现旧名称的备用 `.sqlite3` 时，先执行 `wal_checkpoint(TRUNCATE)` 合并已提交 WAL、关闭连接并清理旧 sidecar，再改名为标准数据库名；如果仍有进程占用导致 checkpoint busy，则保留原文件并返回错误，不做不完整迁移。
- 数据库发现与「目录是否非空」判定忽略仓库根目录下的运行时文件：跨进程 owner lock 的锁库 `.lilith-write-lock.sqlite3*` 与 owner 元数据 `.lilith-write-owner.json` 不是作品数据库，也不能让首次初始化被误判为非空目录。
- `schema/` 目录是仓库格式常量、当前建库 SQL、完整校验、轻量校验和 schema 迁移的唯一所有者（`mod.rs` 常量与建表、`v7.rs` 双库建表与表归属、`validate.rs` 校验、`migrate.rs` 迁移）；Library 业务仓储不再内嵌 schema SQL。GUI 新建仓库与 headless `init-repository` 新建仓库都直接建 v7（`initialize_v7`）；`initialize` 仍以 v6 落库，供迁移夹具与已有数据库的升级入口使用，那条路径打开旧版本仓库时按 `v1 → v2 → v3 → v4 → v5 → v6` 迁移链向前升级，GUI 与主界面命令都不经过它。若仓库版本高于当前支持版本（例如旧程序打开新仓库），打开被直接拒绝且不写入任何结构，避免旧代码按旧表形状破坏数据；不提供降级。
- **v7 双库 DDL**：`schema/v7.rs` 分组保存根库 7 张表（`repository_meta`、`library_nodes`、`artworks`、`branch_index`、`certification_index`、根清理队列、`repository_backup_runs`）与作品库 15 张表（`artwork_meta`、`branches`、`history_nodes`、`history_edges`、`final_artifacts`、认证配置与记录、素材板全部表、作品内清理队列、`pending_projection`）的建表 SQL。`TABLE_OWNERSHIP` 登记每张表的数据库与领域归属，建表测试断言实际表集合与清单逐项一致；`pending_file_cleanup` 在两库各有一份，按「数据库 + 表名」判定归属。作品库删除了原先指向根库 `artworks(id)` 的外键，身份改由 `artwork_meta` 校验；`pin_board_texts` 的 `bold` / `italic` / `underline` 三列属于 v7 初始形状。根库 `artworks.migration_failed_reason` 为拆库升级的失败标记（空表示已迁移）。根库 `artworks.storage_root` 是外置作品的绝对根（`NULL` 表示库内 `artworks/<id>/`）：批 10 起由导入写入、由所有作品级路径读取，v7 表结构不变，不需要 v8 迁移。`branch_index` 还保存调度候选需要的 `source_path_key`、`created_ms`、快速检查计数、上次耗时与工作文件大小，以及 `final_artifact_locked`；这些列只服务跨作品热路径，不复制完整分支状态。作品库的 `branches`、`final_artifacts` 与 `certification_records` 触发器在业务写事务内把待投影行写入 `pending_projection`（同一键只留最新一条）。根库清理队列的 `path_kind` 除 `repository_file` / `repository_directory` / `external_file` 外还放开了 `external_directory`（外置作品的作品根，库外绝对路径）：前两个按仓库根解析、`external_file` 是「用户导出物」语义，都表达不了库外目录。批 11 起它有了写入方（勾选“清理数据”）与执行入口（只删受管条目、空则移除目录），自动重放仍只处理两种仓库内取值；作品库队列仍只接受两种仓库内取值。DDL 在基础版本落地时冻结，功能版本不补列。拆库迁移由升级执行器调用；GUI 由开始界面显式升级并在提交后按 v7 打开仓库，新建仓库也直接建 v7。
- **拆库迁移（由升级执行器调用）**：`schema/probe.rs` 是只读探测通道，用普通 `READ_WRITE`（不带 `CREATE`、不用 `immutable=1`）读取源版本与作品清单，允许 SQLite 生成 `-wal` / `-shm` 或做恢复整理，但不迁移、不改内容。`schema/source.rs` 把 v1–v5 旧库用 SQLite 在线备份 API 复制成工作副本，并在副本上跑冻结的 `v1 → v6` 链；v6 直接使用原根库。`schema/split.rs` 从 v6 源库在暂存目录构建 v7 根库与每作品库（`<staging>/lilith-artworks.sqlite3`、`<staging>/artworks/<id>.sqlite3`）：复制作品树、历史、认证、素材板、整仓备份记录与清理队列，直接由源数据初建 `branch_index` / `certification_index`，`pending_projection` 留空；单作品失败时删除半成品库、在根库作品行写入失败原因并继续，根库或投影失败才中止整次迁移。载荷不动，也不写提交授权——暂存收缩、原子替换与回退属于升级执行器。
- **升级执行器**：`library/upgrade/` 把探测、源库准备、拆库与校验编排成一次可恢复的升级，供 headless 的 `upgrade-repository` 与开始界面共用。
  - **维护租约**：`repository_lock` 在 owner 锁库中维护一条 `maintenance` 记录（pid、角色、批次 ID、心跳）。心跳每 5 秒刷新，超过 30 秒无心跳视为中断，必须显式接管。租约有效期间，`AppState` 的仓库就绪检查、headless 预检与 owner lock 都拒绝打开或写入；它拒绝的是「打开」，不只是「写」。仓库未变时的设置保存也在这条拒绝线上：它在碰仓库（投影重放、`temp/` 清扫）之前由切换入口（`run_repository_switch` 的 `LiveRepository` 模式）按当前仓库调用 `ensure_no_maintenance`，以可重试的 busy 错误退出；升级、自检与清除过期租约走 `MaintenanceAllowed`，调用点不再各写一遍。心跳间隔按单调时钟度量（系统时钟前跳或进程被挂起只记一条警告，不影响心跳节奏），刷新用 `batch_id` 做条件更新——记录已被别的进程替换或清除时刷新返回失败，本进程随即把这次升级标记为「被接管」；`MaintenanceLease::checkpoint()` 在每次移动作品库、替换根库、丢弃暂存与回退开始前复查，命中被接管即中止，不会出现两个进程同时改写仓库。
  - **暂存与状态**：`<仓库>/.upgrade/<uuid>/` 保存新根库、平铺作品库、v1–v5 工作副本、`state.json`、`done.json` 与提交后的 `old-root.sqlite3`。状态文件记录阶段、源根库指纹、载荷指纹、失败作品、提交授权与已移动作品库；**是否已激活只认新根库 `repository_meta.upgrade_batch_id`**，状态文件不单独授权一次可能过期的提交。
  - **指纹**：源根库指纹覆盖主文件与 `-wal` 的大小/修改时间，用来发现暂存后被旧版软件写过的仓库；载荷指纹只统计 `artworks/` 下非 `*.sqlite3*` 文件的数量、总字节与最新 mtime，按作品分组。构建前各记一次，提交前复检；载荷变化直接中止提交，源根库变化则废弃暂存并重建。丢弃暂存（复检失败、源根库指纹变化、构建阶段残留）前先按与回退同一口径（提交已开始时用「已迁移作品」，否则只认 `moved`）清掉已移进 `artworks/<id>/` 的作品库；清不掉时把残留路径写进返回错误——`moved` 只记在暂存里，暂存一删就再没有线索，之后 `rollback` 只会返回「没有可回退的暂存」。
  - **提交**：先对旧根库做 `wal_checkpoint(TRUNCATE)` 并清理 sidecar，再 checkpoint 新根库与作品库；按作品把暂存库移入 `artworks/<id>/artwork.sqlite3`，最后调用平台带备份的原子替换把新根库换入、旧根库落到暂存目录，写 `done.json` 后跑自检。提交点只有这一处；提交前旧仓库始终可用。每次移动作品库之前、替换根库之前与丢弃暂存之前都过一次租约检查点（回退开始同样过一次），因此租约在提交途中被别人接管时，执行器会带着「已被接管」的原因停在还来得及解释的位置。
  - **失败与决策**：全部作品成功时自动提交；有作品失败时停在待决策状态，不自动回退、不自动删除。`continue` 会提交带失败标记的新版本并放弃旧版数据，必须显式确认；连新版本都无法构建的致命失败只提供重试/回退。失败作品的目录与载荷仍是受管数据，不进入未引用扫描。
  - **中断恢复**：状态文件记录授权与已移动作品库。重启后根库仍是旧版本时，授权与源指纹成立则重试提交，否则视为提交从未开始并清理残留；根库已替换但缺少 `done.json` 时按 `upgrade_batch_id` 补写标记，状态停在 `CommitStarted` 与 `Committed` 两档都补写——`save_done` 失败只记日志，漏掉 `Committed` 会让暂存与旧根库备份永远等不到正常退出的清理。启动时只自动删除没有状态文件或停在构建阶段的暂存，等待决策与已完成暂存的旧根库保持原样。
  - **自检与清理**：首次打开 v7 后校验根库与全部作品库、校准待投影脏标记、按标记重放根库投影并列出作品树；开始界面在 `oldRootKept` 时自动跑自检，通过后由 `confirm_app_shutdown` 调用 `cleanup_committed` 删除完成暂存（旧根库）。headless 默认保留旧根库作为恢复窗口，传 `--cleanup-old-root` 才会在自检通过后立即删除。
  - **验证与守护**：`upgrade/fault.rs` 提供只在测试构建生效的故障注入点（按名称、线程内生效，发布构建里 `hit` 恒为 `Ok(())`），覆盖探测后、预检后、拆分中、构建完成、移库中、替换前、替换失败、替换后强杀窗口、自检、回退与清理共 11 处；`tests.rs` 逐处武装（提交路径与 `cleanup_committed` 各自的「清理中」都真的触发过），断言旧仓库在中断前后逐表行数与内容摘要一致、暂存可清理或可重试、「替换后缺少 `done.json`」按 `upgrade_batch_id` 恢复（`CommitStarted` 与 `Committed` 两档都补写），以及复检失败丢弃暂存时已移进 `artworks/` 的作品库不留残留；自检失败用真实损坏的作品库验证，旧根库与暂存都会保留。迁移夹具为作品种上成品、认证、素材板、历史边、清理队列与整仓备份记录，v1–v6 各版本升级后按表比对源库行数、关键字段与清理队列分流，漏搬一张表不再是 0 对 0。升级成功后对带真实容器的历史节点逐个 `restore`，恢复字节与容器摘要、块数、容器大小都按种子值等值比对。旧版本夹具冻结在 `src-tauri/tests/fixtures/upgrade/v1..v6.sql`，与当前代码的 `downgrade_to_version` 解耦，只有显式重导出才会变化。`src-tauri/tests/scope_guard.rs` 扫描生产代码，禁止绕过 `ArtworkHandle` 拼作品库路径（例外在 `ALLOWED` 里登记并写明理由）。
  - **运行期**：GUI 由开始界面路由，提交成功后主界面按 v7 打开；v6 及更早不会从主界面静默迁移。headless 仍按 `library::current_schema_version()`（v6）判断：接受 v6 与 v7 仓库，v1–v5 返回「需要升级」而不是静默迁移；`init-repository` 新建仓库时直接建 v7，目标已有数据库时仍走 v6 迁移入口，`upgrade-repository` 是显式升级入口。
- **开库按作用域显式区分**：根级仓储只经 `storage::open_repository(root)` 打开根库；作品级入口由 `storage::ArtworkHandle`（仓库根 + 作品 ID）解析出 `artworks/<id>/artwork.sqlite3`，句柄统一连接参数并在打开时校验 `artwork_meta`，身份不一致或缺少记录按损坏处理。作品库不在当前仓库里的访问（备份副本校验、重新定位候选、升级暂存、导入认领）统一经 `storage::open_artwork_database` / `storage::verify_artwork_database`：打开、身份、可选版本三项在同一处核对，新增校验只改这一处；调用方按 `AppError` 的错误码区分身份冲突（`conflict`）、版本失效（`repository_invalid`）与库打开失败（占用为可重试的 `repository_busy`，其余 `io_failed` / `operation_failed`）。全部开库调用点都已是显式根作用域；历史、认证与素材板的作品级仓储统一收 `&ArtworkHandle`（`backup` 以 root + 作品 ID 自行解析句柄），作品级命令显式携带作品 ID。`ArtworkHandle::open_data` 先读根库 schema 版本：v7 打开作品库并校验身份，v6 及更早仍打开根库。版本号是唯一判据——不根据 `artwork.sqlite3` 是否存在猜测，升级残留不会让旧仓库误走多库路径。作品标题与回收站状态这类根库事实由 `library::artwork_facts(root, artwork_id)` 统一提供，作品域模块（素材板、认证、重置历史）不再在作品库连接上 JOIN `artworks` / `library_nodes`；根库时间戳写入由 `library::touch_artwork_updated_ms` 统一承担。
- 打开既有仓库时，`validate_repository_semantics` 除受控相对路径外还校验 `branches.source_path` / `source_path_key`：该字段按设计保存仓库之外的绝对路径，因此走独立的**结构校验**（绝对路径、无设备命名空间、不在仓库目录内），**不检查文件是否存在**（工作文件会被移动或删除，打开仓库必须仍然成功），也不拒绝网络位置（NAS 是合法用法）。挡住的是「打开他人构造或分享的仓库后，路径被写成 `\\.\`、`\\?\` 之类的设备对象或仓库内部文件」——这类值只可能来自手工写入，写入侧早已拒绝。空字符串表示分支尚未选择工作文件，属于合法状态。判定逻辑集中在 `storage::validate_branch_source_path` / `platform::path::path_namespace`，都是纯词法判断，不做 canonicalize。
- 受控相对路径校验跳过空字符串：`history_edges.delta_path` 在检查点父节点名下按设计登记 `''`（表示该边没有反向增量，取消检查点时重建），兼容列 `history_nodes.delta_path` 同样把 `''` 当作未设置。这类值不是路径，不参与相对路径校验，也不要求文件存在；否则清理过一次检查点增量的仓库会因为自己的合法记账而拒绝打开。`snapshot_path` 没有这种记账语义（读取侧把非 NULL 一律当作可用快照），仍要求非空且合法。
- **作品根语义校验**：打开 v7 仓库时 `storage::validate_storage_roots` 检查每个非空 `storage_root`：必须是绝对路径、无设备命名空间、不是盘根、不在仓库目录内；两个作品不得等价或互相嵌套；同一作品不得同时有 `storage_root` 与 `migration_failed_reason`。不加唯一索引——v7 DDL 已冻结，导入与后续“转库内”都在全仓写闸门内串行，应用层查重足够。
- **0.4 现状**：仓库已改为每作品一库（`artworks/<id>/artwork.sqlite3`），打开旧仓库改为开始界面上的显式升级与回退。v7 双库、作品级命令与句柄、拆库迁移、升级执行器、跨作品多库化、开始界面/启动路由、批 7–9 的锁/调度、识别投影与素材板文字样式，以及批 10 的作品根与右键导入、批 11 的移出库/清理数据、回收站勾选、`external_directory` 清理与空间两栏、批 12 的备份选择与清单 v3、作品级锁、批量重新定位、外置作品管理页与转到库内都已落地；GUI 主界面按 v7 打开，新建仓库直接建 v7。验收用例缺口见 `docs/planning/todo.md`。协议、暂存与失败决策见
  `docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`。

## v7 跨作品功能

作品树、搜索、删除与清理、空间统计、整仓备份与调度候选按多库口径执行：根库只保存作品目录、
跨作品投影与队列，权威数据在各作品库。运行期由
`AppSettings` 的仓库就绪检查在 v7 根库上打开作品库，v6 及更早由开始界面显式升级后才进入主界面。

- **作品树**：v7 的 `list_tree` 只读根库——`library_nodes` / `artworks` 提供节点与描述，
  `branch_index` 聚合主分支、分支数与待确认告警数，不逐个打开作品库。投影允许一次重放窗口
  的短暂过期；选中作品后以作品库为准。`artworks.migration_failed_reason` 随作品摘要返回，
  作品卡显示「历史记录未迁移，图片与成品文件仍在」。
- **作品 ID 枚举**：`artwork_ids` / `active_artwork_ids` / `repository_artwork_ids` 按
  `is_split_repository` 分流；`storage_root` 与 `migration_failed_reason` 只在 v7 参与过滤，
  v6 单库用恒真条件。这两列在 v6 DDL 里都不存在，照抄 v7 条件会让旧库的作品列表与备份范围
  查询直接报 `no such column`。
- **搜索**：v7 只查根库 `library_nodes` 与 `branch_index` 的主分支工作文件路径，不打开作品库。
- **新建**：v7 先在 `artworks/<id>/` 创建并初始化作品库，写入首条分支，再提交根库的作品树
  事务（同一事务里把作品加入待投影脏集合）；根库事务失败时删除刚建的作品库。分支写入触发的
  outbox 在提交后立即重放并清掉脏标记，投影滞后只记日志，不影响新建成功。
- **投影 outbox**：`src-tauri/src/projection.rs` 按序号顺序把 `pending_projection` 应用为根库
  `branch_index` / `certification_index` 的幂等 upsert 或 delete，成功后删除已处理行。根库
  `repository_meta` 的 `projection_dirty` 行保存「可能有待投影变更」的作品 ID 列表（换行分隔、
  按 ID 排序）：作品写事务之前先置脏，投影应用成功后在同一个根库连接上清掉，置脏失败即中止
  本次写；每次写入因此多出置脏与清标记两次根库小事务，提交路径把清零与基线并进提交事务后
  省掉两轮补写，往返次数不变。启动重放（`replay_all`，升级自检与
  `open_existing` 的 v7 分支都会调用）只打开脏集合里的作品，缺行（旧仓库或本版本之前的仓库）
  与读失败按全部作品处理，首轮全量后收敛为显式集合，已删除作品的 ID 在重放前修剪；单个作品
  失败只记日志、保持脏，并尽力把它的调度摘要标成「未知」；根库忙或进程中断留下的待处理行
  由下一次打开、启动或后台修复继续收敛。
  正常打开不扫作品库，所以「标记干净但 outbox 非空」只能由全量校验校准：
  `validate_v7_repository` 逐库检查时按实际 outbox 状态重写标记（升级自检与恢复副本校验
  会走到），再交给重放收敛。重放清标记与并发写同一作品之间还有一个极窄的窗口（写事务
  先置脏、重放读到空 outbox 并清标，outbox 行随后才提交），这一路漏标与写入路径漏接
  同一后果，只能等下一次全量校验修复。分支状态、工作文件基线与快速命中计数由同一个提交事务写入同一
  分支行，只触发一条待投影行；提交后只重放这一轮，不再为「清零计数」或「记录基线」各补一次
  应用。内容未变化的完整检查不产生新节点，由 `record_source_metadata` 写一次分支状态与基线，
  随该次写入重放。分支删除同时清掉该分支的认证投影，避免记录侧删除因父行已消失而漏行。
- **清理队列标记**：作品清理队列在各自的作品库里，根库没有「哪个作品还有待清理条目」的索引，
  因此根库 `repository_meta` 另存一行 `cleanup_dirty`（作品 ID 列表，换行分隔、按 ID 排序），
  回答「可能有」：清理重放、队列列表与队列计数只打开集合内的作品；缺行按全部作品处理并在重放
  时落成显式集合。置脏发生在作品写事务之前——投影置脏、新建、导入与认领共用同一个根库事务登记，
  画板结算/删除、垃圾扫描确认与发布暂存显式调用 `cleanup::mark_cleanup_dirty`，失败即中止本次写。
  投影重放在清待投影标记的同一根库事务里按该作品队列的实际状态复核这一行：普通提交没有产生清理
  条目就当场移出，队列非空则保留，因此不会每次提交后都白开一次作品库。清理重放移出作品前同样看
  完整队列：显式重试可能只请求了别的作品 id，过滤后的列表为空不等于队列为空，只有完整队列为 0
  才移出标记，否则那些条目会从列表与后续重放里消失。漏标只让文件
  静默留在盘上（不误删），由 `validate_v7_repository` 的全量扫描按实际队列状态校准；正常打开不扫
  作品库，发现不了漏标。垃圾扫描本身仍逐作品打开作品库读引用清单，这是固有成本。
- **永久删除**：v7 的根库事务只删除 `library_nodes` / `artworks`、两个投影表中该作品的行，
  文件侧按位置分流——库内作品把 `artworks/<id>` 整个目录登记到根清理队列（作品库与作品内
  队列随目录一起删除），外置作品默认**什么都不登记**，文件夹与作品库原样保留（重新导入就是
  一次认领），只有用户勾选“清理数据”才登记 `external_directory`。错误作品库、迁移失败作品
  的目录都是受管数据，不进入未引用扫描。
- **清理与垃圾扫描**：根队列与各作品库队列分别在自己的连接与事务里处理；作品内条目用该
  作品库的引用清单复查，根队列的目录条目是删除授权，不再被该作品库的记录引用阻止。
  垃圾扫描逐作品打开作品库收集引用，只扫描该作品目录（外置作品扫它的物理根，候选统一报
  逻辑路径）；作品库损坏、迁移失败或离线时整块跳过并计数，不让一块盘没插就让整次扫描失败。
- **空间统计**：记录口径从根库读作品树与位置，再逐作品合并历史、认证、素材板数据；作品库
  不可用时跳过该作品并列入 `unavailableArtworks`，设置页在合计数字下方提示被跳过的作品数。
  作品句柄建不出来（身份记录不是合法 ID）同样列入：只跳过作品库读取会让它从记录口径消失、
  磁盘口径却把它的载荷记进「其它/无法归属」，两栏数字从此对不上，也看不出是哪件作品。
  磁盘口径只遍历仓库目录：库内作品照旧比对，外置作品整块不参与（`externalArtworks` 列出
  被排除的作品），它们的真实占用由按需入口 `scan_external_artwork_storage` 统计——只遍历
  受管条目，离线作品只回报不可达。记录口径按位置拆成两栏（`internalRecordedBytes` /
  `externalRecordedBytes`，各自合计与分类自洽、页面不相加），库外一栏不参与磁盘口径，因此
  “记录与磁盘差额即异常”的告警只对库内栏成立，页面上写清这一点。根库与作品库的
  `*.sqlite3*` 统一计入 SQLite，`.upgrade/` 单独列为「升级残留」。
- **整仓备份与恢复**：备份前 checkpoint 根库与全部作品库，复制整个仓库但排除 `.upgrade/`，
  清单标记仍有待投影行的作品；恢复副本按 `validate_v7_repository` 校验根库与每个作品库。
  历史链 scrub、受控发布文件 scrub 与画板 DDS scrub 都按作品库逐个执行；单个作品库不可用时
  历史/发布 scrub 指名作品失败，画板扫描跳过该作品。画板扫描的跳过集合还包括根库里
  `migration_failed_reason` 非空的作品：它们的载荷仍在盘上，不登记为跳过会把仍在使用的 DDS
  统计成孤儿，引导用户删掉一件只是等着重新升级的作品的数据。
- **调度候选与空闲校验**：`list_scheduled` / `load_scheduled` / 「已启用工作文件数」只读根库
  `branch_index`；最近历史写入时间与待校验节点逐个作品库统计并在内存合并。自动备份执行时
  按作品取闸门与作品操作锁，不同作品可并行到并发档位；空闲校验也按作品推进——每个作品单独
  取共享屏障、作品闸门与作品锁，并按「最旧待查节点」轮转，因此其它作品的写照常进行。

## 外置作品与作品根

拆库之后每个作品是独立数据库，因此单个作品的库与载荷可以放在仓库之外：根库仍保存作品树、
投影与队列，作品自己的数据放在另一块盘上。批 10 改的是“文件从哪算”和“能不能打开”，批 11
接上删除与扫描语义（移出库/清理数据、回收站勾选、空间两栏），批 12 补上外置作品的管理页、
批量重新定位、转到库内与作品级锁。

- **作品根**：库内作品是 `<仓库>/artworks/<id>/`；外置作品是根库 `artworks.storage_root`
  记录的绝对路径。`NULL` 表示库内，是唯一判据，不根据目录是否存在去猜。
- **受管条目**（唯一一处定义，`storage::ARTWORK_MANAGED_DIRECTORIES` 与
  `storage::managed_artwork_entries()`）：`artwork.sqlite3`
  （含 `-wal` / `-shm` / `-journal`）、`snapshots/`、`deltas/`、`temp/`、`artifacts/`、`boards/`。
  作品根下的其它一切不是作品数据：不读、不报、不删、不进备份。五个目录与作品库共用
  “列目录 + 引用反查”的同一套判定，不按目录加例外。导入页与作品概览写明这六项由应用管理，
  这是唯一的提醒，不再用对话框反复确认。作品库 sidecar 的名字在
  `storage::ARTWORK_DATABASE_SIDECARS` 定义，占用统计与受管判定认它；`database_files` 对任意
  数据库（根库与作品库）按同一组 `-wal` / `-shm` / `-journal` 后缀拼出要删的文件，备份侧按
  `.sqlite3-<后缀>` 匹配——三处由单测对齐，加新后缀时一起改。
  `-journal` 在 WAL 模式正常关闭时不存在，只在强杀或断电后残留——它属于主文件的残留
  而不是“孤儿文件”，不认它就会删完受管条目后目录仍判非空、条目却已出队。
- **不跟随链接**：占用统计、备份收集与磁盘扫描都跳过符号链接（含 Windows junction），
  载荷收集遇到它们直接失败并给出路径。判定统一走 `symlink_metadata` + `is_symlink()`：
  Rust 把 junction 也报成符号链接、也不跟随它，`Path::is_dir()` 与 `fs::metadata` 才是
  跟随语义——遍历改用后者就会把链接目标里的文件算进作品占用、收进备份。
- **作品级锁的运行时文件**：外置作品根顶层另有 `.lilith-artwork-lock.sqlite3`（跨进程锁）
  与 `.lilith-artwork-owner.json`（诊断侧车），由作品写入方在写操作期间持有。它们不是受管
  条目：不计入受管占用、不进垃圾扫描与备份、不算“非作品条目”；判空与清理收尾时按运行时
  文件忽略并删除，避免文件夹因为一把锁永远判不空。识别只认锁库本体与 SQLite 固定侧车后缀
  （`-wal` / `-shm` / `-journal`）以及 owner 侧车，不按名字前缀匹配——作品根是用户自己的
  文件夹，宽前缀会把 `.lilith-artwork-lock-notes` 这类用户文件当成运行时产物忽略甚至删掉。
- **路径基准**：存进数据库的路径字符串一个字节都不改，作品内文件仍记 `artworks/<id>/...`，
  只把解析基准从仓库根换成作品根。`storage::ArtworkHandle` 携带物理作品根，提供
  `root()`、`resolve(logical)` 与 `logical_path(physical)`；读文件、写文件与清理边界三处都
  经它解析。作品根按仓库会话缓存 `id → storage_root`，导入、移出或重新定位后失效；缓存只
  保存位置，不保存可用性。
- **v6 单库**：路径基准仍是仓库根（`artworks/...` 没有作品 ID 前缀），句柄按 `legacy_paths`
  分支处理，旧仓库行为不变。
- **清理边界**：作品库队列里的条目必须是 `artworks/<id>/` 前缀，且首段落在受管条目内，
  否则拒绝删除（`storage::resolve_managed_artwork_path`）。作品库队列允许目录条目，但唯一
  写入方是画板目录：永久删除画板或清空画板回收站时经 `cleanup::enqueue_artwork_directory`
  登记 `artworks/<id>/boards/<board-id>`（入队即核对属于该作品且首段是受管目录——不含
  `artwork.sqlite3` 与 sidecar 这类文件，目录条目不能登记成文件），执行端按
  该作品的物理根解析、复核同一受管边界后整目录删除；记录被改坏时拒绝并留队。根队列有两种
  目录条目：库内作品的 `artworks/<id>`（`repository_directory`）按仓库根递归删除整个目录；
  外置作品的 `external_directory` 存作品根的绝对路径，只删六项受管条目，目录“空”才用非递归
  删除移除。
  `external_directory` 入队时把作品 ID 折成身份摘要写进 `expected_sha256`，执行前在作品根锁内
  重开 `artwork.sqlite3` 核对 `artwork_meta` 身份，文件夹里已是另一件作品时拒绝、条目留队——
  同一个路径在不同仓库里被认领成别的作品时不会按路径删掉那件作品的数据（认领与导入取同一把
  锁，核对之后没有换内容的窗口）。作品库缺失或读不出
  时按「无法核对」留队（目录里已没有任何受管条目时按已清理收尾，不把空目录卡在队列里）；
  作品根目录本身读不到（盘未插、文件夹被移走）也按不可达留队并写 `last_error`，不按成功
  出队——按成功出队会丢掉删除意图，盘挂回来时受管文件仍在却再没有清理动作。
  作品库排在最后删，失败留队后仍能核对身份。只有库外文件与目录
  （`external_file` / `external_directory`）不参与自动重放，必须凭显式 id 执行；库内文件与目录清理失败后
  会在下次启动时自动重试，失败条目留在队列里可手动重试。
- **判空口径**：`storage::directory_is_empty_ignoring_system_files` 忽略
  `desktop.ini` / `Thumbs.db` / `.DS_Store`（`storage::IGNORED_SYSTEM_FILES`，导入侧的
  “空目录”判定读同一份清单）与作品级锁的运行时文件，除此之外任何条目（含空子目录）都算
  非空，目录保留。清理收尾会先删运行时文件再做非递归删除。

### 导入作品文件夹

入口是作品列表的右键菜单，属于 Library 模块内的操作。选中目录按内容分四种：

| 输入 | 判定 | 行为 |
| --- | --- | --- |
| 空目录 | 没有任何条目（忽略 `desktop.ini` / `Thumbs.db` / `.DS_Store` 与作品锁的运行时文件） | 在该目录新建作品库与首条分支，根库作品行记 `storage_root` = 该目录 |
| 作品目录 | 顶层有可读的 `artwork.sqlite3`，`artwork_meta` 可解析 | 认领：校验格式、`artwork_id`、版本、分支归属与外键，通过后在同一个根库事务里写作品行与 `branch_index` |
| 旧版本作品目录 | 没有 `artwork.sqlite3`，但有 `snapshots/` / `deltas/` / `artifacts/` / `boards/` / `temp/` | **拒绝**，说明它来自旧版本仓库、应先用旧版本打开那个仓库完成升级 |
| 其它 | 非空但读不到作品库 | **导入失败**，报出具体原因，不写入任何东西 |

认领或就地新建之前，先按目标目录取一次作品根锁：导入同样是在打开一个外置作品，仓库 owner
lock 管不到“另一个仓库正在同一目录里认领或新建”，并发写会让 `artwork.sqlite3` 损坏。认领按
作品库在判定（`ArtworkLock::acquire`），空目录新建只有文件夹可判（`acquire_loose`）。然后
丢弃指向同一文件夹的 `external_directory` 清理条目（按路径等价键
比较，丢弃时记日志）：清理失败留下的条目还指着这个文件夹，用户把同一份数据重新导入后，
下一次「重试清理」就会删掉刚认领回来的作品库与历史载荷。这与“改 `storage_root` 之前先处理
该作品的待清理条目”是同一条规则——这里没有可重放的对象，直接丢弃。

- 选中目录是整仓（顶层有 `lilith-artworks.sqlite3`）时拒绝，提示改用仓库位置切换。
- 作品 UUID 已存在于当前仓库、目录已被另一个作品记录指向（等价键比较）、与已有外置作品
  互相嵌套、版本高于或低于根库、分支属于其它作品、外键不成立时都拒绝；拒绝不在目标目录
  留下作品数据（进入认领/新建阶段后可能留下作品锁库，它是运行时文件、不算作品数据）。
  空目录新建在作品库写完之后失败（写根库被拒、父节点不合法）时删除本次写出的作品库；
  删不掉（被杀软或索引器占用、权限在写库后变化）就把残留路径并进返回错误并提示手动删除
  ——半建的作品库留着会让下一次导入走认领分支，而不是空目录新建。
  认领打开的 `-wal` / `-shm` 由收尾守卫在所有退出路径上收掉（只删本次新建的），拒绝时
  不会在用户的文件夹里留下 sidecar。空目录新建同样查等价与嵌套：否则仓库下次打开会被
  作品根语义校验判为非法。
- 网络位置（UNC）在导入侧拒绝：同一卷的原子替换与文件锁语义在共享目录上不成立。打开既有
  仓库时不因此拒绝，避免仓库被整体搬到 NAS 后打不开。
- 作品标题取文件夹名（去掉首尾空白，遵守 160 字符限制）；文件夹名不能作为标题时要求先改名。
- 空目录导入与「新建 Artwork」结果上是同一件事，差别只有位置；两个入口的文案按结果分流。

### 外置作品管理页

设置页的「外置作品」页是唯一逐个真开作品库的入口（树与空间页只做 `stat`）：列表给出标题、
记录路径、回收站标记、状态、作品库版本与受管占用；状态分就绪 / 离线 / 插错盘（文件夹里的
作品库属于另一个 ID）/ 损坏 / 无法检查 / 版本不符 / 未迁移。离线指作品根或作品库不在——只看到
文件夹不算可达；离线作品只回报不可达，`managedBytes` 等占用字段为空，原因写明是文件夹不在还是
作品库不在。读不到（没有访问权限）不是离线：作品根锁把探针的 `PermissionDenied` 如实报成读取
失败（命令层是可重试的 `io_failed`），不报 `artwork_offline`，免得用户跑去检查硬盘。
**无法检查**是“打不开但没拿到结论”的中性档：另一个进程正占着作品库、
`busy_timeout` 到期、文件暂时被占用都落在这里；只有 SQLite 在打开或读作品元信息时自己
报出结构性错误（`not a database`、`malformed`）才报“损坏”——没有结论时不说坏。

管理页列表、备份的外置作品候选与空间页的按需占用读同一份根库行集和同一个作品根探针
（`storage::external_artwork_records` / `storage::probe_external_artwork_root`）：行集只提供
身份、标题、作品根与回收站/迁移失败标记，三处各自的过滤、排序与报告字段仍分开。离线原因
由探针统一给出（文件夹不在 / 作品库不在 / 读不到），前端据此展示，不再各自判一遍可达性。

列表**不做全库 `integrity_check`**：逐个作品库跑完整校验在大库上要几秒，刷新一页就会卡住，
而元信息读得出来、损坏落在别的表里的作品库目前看起来是“就绪”。这是已知的取舍；要更严格的
判定得另外加一个按需的逐作品校验入口，而不是把列表变慢。

- **重新定位**（单件或批量）只改根库 `artworks.storage_root`，不移动也不删除任何文件。
  单件入口选中的文件夹必须包含 `artwork.sqlite3`，身份与版本都必须匹配；批量入口扫描所选
  目录的**直接子目录**（不递归，对应备份包里的 `external-artworks/<id>`），只把离线作品
  按作品库里的 `artwork_id` 配对，不按文件夹名猜。找不到原位置的离线作品按**共同父目录**分组，
  渲染成列表上方的重新定位卡片：每组一张「N 个作品找不到原位置」＋「原位置 `E:\Art`」加自己的
  「选择新位置…」，分组只收状态为 `offline` 的作品——批量入口在后端只处理作品库缺失的离线作品，
  就绪、插错盘、
  损坏、无法检查、版本不符与未迁移的作品列进分组也不会被重定位，只会让用户以为点了没
  反应（它们仍可用单件「重新定位」兜底）。列表头部另有「批量重新定位…」
  入口，用来一次配对备份包这类装了许多作品文件夹的目录。离线判定与备份共用
  `storage::artwork_root_has_database`（作品根与作品库都在），文件夹仍在但 `artwork.sqlite3`
  缺失的作品也能进批量配对。两个入口都先把用户选的目录 `canonicalize` 再走
  `validate_storage_root_candidate`：junction 或符号链接把目录指到仓库内部时，词法校验看到
  的是仓库外路径，写进记录的却会是仓库内路径，下次开库会被拒绝。开库时的
  `validate_storage_roots` 按同一口径复查：路径能解析出真实位置时先 `canonicalize`
  （尚未创建时把缺的尾段拼回已存在的祖先），指向库内的 junction 与短名/长名写法都会被拒绝。配不上的离线作品、同一 ID
  出现多个候选文件夹以及多出来的候选目录分别回报，前两者算失败、多出的候选不算失败；
  有 `artwork.sqlite3` 却打不开或读不出身份的作品文件夹单列一组
  `unreadableCandidates`（路径 + 原因），不算候选也不算「配不上」——跳过它们不能再是静默的，
  否则用户只看到候选数变小，分不清是文件夹配错了还是库坏了。目标
  目录与已有外置作品等价或互相嵌套时拒绝；指到当前同一位置是空操作，不改记录也不丢待清理
  条目。候选作品库的完整性与版本在取到作品根锁之后才核对（扫描阶段只读身份与版本用于
  配对）；文件夹里没有作品库时按离线处理，不取锁（否则会在用户选错的文件夹里留下锁库）。
- **转到库内**：把除 `temp/` 外的受管条目跨卷复制到 `<仓库>/artworks/<id>/`（`temp/` 是
  写入过程的暂存目录，不需要带走），逐文件核对 SHA-256 与
  作品库身份，通过后在根库事务里把 `storage_root` 置空并登记源文件夹的 `external_directory`
  清理。先做目标目录（必须为空）与磁盘空间预检，预检失败不会动任何东西；预检通过后才重放
  源作品库的待清理条目：**条目必须全部删掉才算这一步成功**，有一条删不掉就中止（条目留在
  队列里可重试），全部删掉后才丢弃队列并 checkpoint，再复制。动源文件前先按作品库里的身份
  与版本确认这个文件夹仍是这个作品（盘插错时同一路径下可能是别人的数据），校验不通过就
  直接拒绝、一个源文件都不碰。拒绝按类型回报：版本过新过旧、格式不符是 `repository_invalid`
  （重试也不会变），数据库一时被别的进程锁住是 `repository_busy`（可重试），保留原分类后再
  补上「转到库内前必须能按这个作品打开作品库」的上下文。复制、校验或改记录失败时作品
  记录不变，已复制的目标目录会回滚；回滚删不掉（文件被占用、权限在建库后变化）时错误里
  写明残留路径并提示手动删除——目标目录非空会挡住下一次重试，此时不能说「已移除」。但源
  作品库这时已经改过（文件删了、队列清了），失败文案
  因此说「作品记录未改动，源文件夹里已登记的待清理文件已在复制前处理」，不再说“未做任何
  改动”。复制与逐文件摘要都可取消，取消按失败处理（不改记录、回滚目标目录）。用户文件不
  复制；源文件夹只清受管条目，空了才移除。删源的成败按**清理队列的实际结果**判定：条目
  留在 `pending_file_cleanup` 说明还有受管条目没删掉，此时如实报「仍在队列」并保留条目，
  不因为作品库已经删掉就结算——作品库是最后删的条目，它删掉不等于前面的受管目录都删掉了。
- **改 `storage_root` 之前的待清理条目**：旧位置仍在就把该旧作品库里的待清理条目重放一遍，
  之后旧作品库不再是打开目标，剩余条目随旧文件夹一起废弃；指向**旧位置**的
  `external_directory` 条目也一并丢弃并记日志——它已无法按新位置解释，旧目录以后若被重新
  导入，留着它就会删掉新认领的作品数据。**候选作品库自己的队列保留**：条目是按作品根解析
  的逻辑路径，作品改登记到这个文件夹后仍指向同一批文件，丢弃或提前重放只会丢掉删除意图
  （典型是恢复备份后批量重新定位）。
- 网络位置（UNC）在重新定位时拒绝，与导入侧一致；转到库内复制的是已登记的
  `storage_root`，不额外接受一个新的网络位置。

### 作品级锁

外置作品的载荷在仓库之外，仓库 owner lock 覆盖不到“另一个仓库同时打开同一作品”：所有作品
作用域写命令在取得仓库 owner lock 之后，再按物理作品根取 `.lilith-artwork-lock.sqlite3`
的跨进程锁，库内作品不取。两者由同一守卫持有，释放时先作品锁、后仓库锁：仓库锁已经释放后
不能再留着作品锁把下一位写者误判为「正在被另一个仓库使用」。锁只在一次写操作期间持有，`BEGIN IMMEDIATE` 就是
存活证明，进程退出自动释放，诊断侧车只用于说明持有者。同一进程内，同一仓库对同一作品根
按引用计数共享一把锁，不同仓库仍争同一个锁文件；不同作品可并行。冲突文案固定为“作品文件夹
正在被另一个仓库使用；同一个作品不能同时被两个仓库打开”。**离线判据与备份、空间页、管理页
同一处**（`storage::artwork_root_has_database`）：只看到文件夹、`artwork.sqlite3` 不在也算
离线，不创建锁文件、直接按“离线”返回，命令层给出独立的 `artwork_offline` 错误码（不可重试），
不混用 `repository_busy`——挂错盘时同一个路径下可能已是另一个文件夹，在那里写锁库等于把运行时
文件放进别人的目录。只有两个入口按“文件夹在”取锁（`ArtworkLock::acquire_loose`）：导入到空
文件夹新建作品（作品库由本次写入产生），以及清理一个已删掉作品库、只剩残留受管条目的作品根。
导入（认领与就地新建）、整仓备份、清理队列与重新定位/转到库内也各自在动文件前取这把锁；备份
中的外置作品锁从 checkpoint 一直持有到复制完成并读出待投影标记之后。清理收尾释放锁后还会
零等待再取一次，确认没有新持有者才删运行时文件与空目录；运行时文件删不掉（另一个进程刚好
接手）按“仍在被使用”返回、保留目录，不报成清理失败。

### 作品状态与版本守卫

状态是两个维度，不合成一个持久化枚举：

| 维度 | 来源 | 取值 |
| --- | --- | --- |
| 位置 | 持久：`artworks.storage_root` | 在库（`NULL`）/ 外置（绝对路径） |
| 可用性 | 运行期派生 | 就绪 / 离线 / 未迁移；身份不符与损坏在打开作品时判定 |

- 作品树摘要返回 `location`、`storageRoot` 与 `availability`。树加载**不打开作品库**：位置
  来自根库；可用性只做存在性检查（作品根目录与 `artwork.sqlite3` 最多两次 `stat`），不缓存
  ——盘插拔是运行期事实，把上一次的结论留在缓存里会立刻变成谎言。作品上百时，只有打开
  作品库才会让 30 秒轮询变成持续磁盘活动。
- 徽标为「外置」「外置 · 离线」「未迁移」；“插错盘”与“损坏”要打开作品库才知道，因此不在树
  上猜——没有结论时不说坏。打开作品时身份不符的文案会提示检查磁盘或文件夹是否插错。
- **作品库版本守卫**：`ArtworkHandle::open` 在身份校验之后比较 `artwork_meta.schema_version`
  与根库版本；高于根库报“由更新版本创建”，低于报“尚未升级”，不再按旧列读新库。
- `list_tree` 的存在性检查只服务展示；完整可用性在打开作品时判定，外置作品管理页是唯一
  “逐个真开”的入口。

## 开始界面与启动路由

开始界面是主窗口内的启动路由：设置、仓库状态与应用生命周期仍由 `AppRuntimeProvider`
装配，`AppShell` 在 `startup.ready` 之前只渲染 `StartupScreen`，不挂载作品库。启动阶段顶栏
只保留窗口按钮，品牌、状态与路径只在启动页卡片出现一次，卡片主标题按字符交错入场
（`prefers-reduced-motion` 下直接显示），设置入口在 `startup.ready` 后才出现。

- **探测**：`get_startup_state` 读设置里的仓库地址并只读探测；`probe_startup_path` 探测
  任意候选目录。状态是 `StartupStatus` 的 13 个取值：无地址（`noAddress`）、路径不存在
  （`missing`）、不是文件夹（`notDirectory`）、空目录（`emptyDirectory`）、非仓库目录
  （`nonRepositoryDirectory`）、读取失败（`unreadable`）、旧版本（`oldVersion`）、当前版本
  （`ready`）、过新版本（`tooNew`）、另一个进程持写锁（`repositoryBusy`）、维护租约有效/过期
  （`maintenanceBusy` / `maintenanceStale`）与待处理的升级暂存（`pendingUpgrade`）。探测不写仓库、不迁移；
  候选目录若正是本进程在用的仓库，则跳过跨进程写锁探测，不把本进程后台写误报成
  「另一个程序」。
- **新建与采用**：`create_startup_repository` 在空目录建 v7 并写设置；
  `adopt_startup_repository` 校验当前版本后写设置。已配置的当前版本仓库在启动时直接进入
  主界面；从设置页「更换仓库…」选择一个当前版本仓库也会立即采用。主界面在开始界面确认后
  还要等仓库状态刷新到同一次探测（按探测代次对齐）才挂载，避免拿旧仓库的路径与选择去请求
  新仓库。
- **升级与决策**：`run_startup_upgrade(path, action, deleteOldVersion, takeOverExpiredLease)`
  复用 `library::upgrade`；`action` 为 `build` / `continue` / `rollback`。全部成功自动提交；
  有失败作品返回 `decisionRequired` 报告，由界面提供回退与「继续并删除旧版」（滑动确认）。
- **进度与取消**：升级命令经 `CommandContext` 报告进度，前端订阅 `app_event` 的
  `repository` 域；提交阶段开始后界面不再提供取消。升级跑在仓库前台任务上，取消位与整仓
  备份共用同一个任务令牌，因此界面复用 `cancel_backup_operation`。进度标签只保留阶段名，
  字节数、节点数与文件计数不拼进标签；前端统一用 `formatProgressPercent` 显示一位小数
  百分比，原始的 `current / total` 只用于进度条比例和取消匹配。事件信封的仓库 key 按**命令
  传入的候选路径**盖章（`spawn_for_repository`），不读设置里的仓库：主界面里换到旧版本仓库
  或首启直接选旧仓库时，设置里仍是旧地址或为空，前端按候选路径过滤会把整段进度丢掉。界面
  在 `upgrading` 阶段另按任务列表（全仓 `userOperation`）取一次 `operationId` 兜底，
  避免单一事件丢失时取消静默无效。
- **自检与清理**：`run_startup_self_check` 在 `oldRootKept` 时运行；通过后正常退出由
  `confirm_app_shutdown` 调 `cleanup_committed` 删除旧根库。失败时保留旧根库并允许重试。
- **退出**：`quit_application` 直接结束进程，不经过「关闭窗口即隐藏到托盘」。
- **备份入口**：`create_startup_backup(path, destinationParent)` 在旧仓库仍是 v6/旧版本时
  也能整仓备份，不经过主界面的就绪检查。该入口不提供外置作品选择列表，按全部可用的外置作品
  备份；离线或缺作品库的作品只进清单的“未包含”条目。选择列表只在设置页的整仓备份。

## 回收站

作品树节点删除采用 SQLite 软删除。选择分组时，其完整子树作为一个回收站项目保存；同时选择父节点和后代只生成一个回收站根。

- 恢复优先返回原父分组和原排序位置。
- 原父分组已不存在或仍在回收站时，项目恢复到树根。
- 永久删除和清空只能从回收站执行，且都通过共享 `ConfirmDialog` 确认（Tauri WebView 中的原生 `window.confirm` 不可靠，禁止再用于不可逆操作）。应用工作流在共享运行锁和仓库 lease 内调用 Library 仓储，只把作品受管范围写入待清理队列，再提交元数据删除并运行清理；首次外部认证导出始终属于用户文件，不会由 Artwork 永久删除或清空回收站删除。仓库文件失败会返回清单并保留为可重试项。
- **删除分成两个动作**（外置作品）：**移出库**只删根库的目录行、作品行与两个投影行，文件夹与作品库全部保留，之后可以原样重新导入且作品 ID 不变；**清理数据**才登记 `external_directory` 并删受管条目。库内作品的文件夹在仓库里，删元数据就该连目录一起删，因此不提供“只移出库”。这两件事在界面上表现为「默认移出库 + 勾选清理作品数据」，没有独立的「删文件夹」选项。
- **滑动确认与勾选列表**：永久删除与清空回收站最后一道确认都走共享滑动确认（`slideToConfirm`）。没有外置作品时，确认框直接显示滑动控件；含外置作品时第一道确认列出勾选列表（标题、路径、可清理的作品数据），**默认不勾选**，没有可清理数据的行显示「没有可清理的数据」且禁止勾选。勾选数为 0 时进入只删除条目的滑动确认，勾了任何一项时进入清理数据的滑动确认，文案写明“清空/删除 + 清理 N 个外置作品文件夹里的作品数据（约 X）”，并注明“你自己的文件不会被删除；文件夹变空时才会被移除”。单一回收站项目走同一结构，只列它自己包含的外置作品（`trashRootId`）。
- **后端复核勾选**：入队前按勾选列表同一口径（`storage::managed_usage`，只读元数据、不打开作品库）复核作品根有没有受管数据；没有受管数据的作品即使被直接塞进 `clean_data_artwork_ids`，整次删除也在任何副作用之前被拒绝，不会先删元数据再让文件侧失败。这里的判据只回答“有没有可清理的数据”，不表示作品库可打开——作品库可读性由空间页的「可达 / 不可达」与备份页的「可用 / 不可用原因」各自口径判断。
- 清理数据只删受管条目，判定“空”忽略系统文件，目录用非递归删除移除；删不掉的条目留在待清理队列里，可在设置页再次确认重试。队列里的库外目录条目在设置页同样按「外置作品数据」展示，确认框写明范围与用户文件不受影响。执行时作品根读不到（盘在入队后被拔掉）的条目不算成功——留队、写 `last_error`，盘挂回来后仍可重试。
- 永久删除元数据时先显式删除 `final_artifacts`（级联认证记录），再删除历史节点和 Library 根，避免发布节点上的 `ON DELETE RESTRICT` 阻断已发布 Artwork 的清理；分支引用在删除历史前置空。
- **跨领域事务登记（v6 单库）**：永久删除一个 Artwork 在一个事务内改写 `library_nodes`（回收站根）、`branches`（清空 head/分叉起点）、`final_artifacts`（级联 `certification_records`）、`history_nodes`（级联 `history_edges`）与 `pending_file_cleanup`（登记 `artworks/<id>` 目录）。这些表必须同事务：`history_nodes.created_on_branch_id` 是 `ON DELETE RESTRICT`，且「树节点已删但历史/成品还在」会让作品既无法恢复也无法清理。固定顺序（清理入队 → 清空分支引用 → 删成品/认证 → 删历史 → 删树节点）由 `library/repository/trash.rs` 的 `permanently_delete_trash_root` 维护；`permanent_deletion_rolls_back_when_a_cross_domain_delete_fails` 在删除成品时注入失败，断言回收站根、分支 head、成品、认证记录与清理队列全部保持原状。
- **v7 永久删除**：跨库没有原子事务，改成「根库目录为准 + 文件侧按位置分流」。根库事务删除目录行、删除该作品的两个投影行，库内作品登记 `artworks/<id>`（执行时整个目录消失），外置作品只有被勾选时才登记 `external_directory`（执行时只删受管条目）。历史、认证与素材板数据都在作品库里，随文件侧动作一起消失或保留。清理完成前作品库文件仍在原位，但任何入口都以根库目录判断作品是否存在。
- Artwork 内部的历史节点裁剪不使用项目回收站，仍按历史图规则直接永久删除。

分支表保存连续自动备份失败次数、下一次重试时间和待确认的自动备份关闭通知；认证记录的仓库副本路径为非空约束；`pending_file_cleanup` 队列规定：仓库文件/目录只保存相对路径并在执行前校验仓库边界；仅发布创建失败等应用仍拥有外部临时结果的流程登记外部文件，取消发布不删除用户的首次导出文件。成功项出队，失败项记录错误；应用启动时的自动重放与页面「全部重试」都只处理仓库内条目，库外条目（外部文件与外置作品数据）必须在设置页逐条确认后凭显式 id 执行（空 id 不等于「处理全部」），细节见 `docs/modules/history-and-backup.md`。

清理命令仍由应用层拥有；Library 通过注入回调重试失败项。作品树的 Artwork 摘要包含自动备份关闭通知计数；应用层提供确认命令和 `get_backup_disable_notice_target` 导航查询，后者通过 History 公开仓储能力稳定选择一个仍在作品树中的待处理分支。告警中的“查看分支设置”只打开对应 Artwork 的历史页并选择该分支，不确认通知；“知道了”继续独立确认当前全部 Artwork 通知。前端在成功写操作的 `repositoryChanged` 事件上即时刷新摘要，并以 30 秒轮询兜底后台自动备份等不经过 coordinator 事件的写库，从而显示调度产生的新通知。跨 Library、Authenticity 和应用层复用的清理结果 DTO 位于 `src/shared/fileCleanup.ts`，不再反向导入 `src/app/types.ts`。

## 当前命令

```text
get_repository_status
list_library_tree
search_library
create_library_group
create_library_artwork
import_library_artwork
rename_library_node
move_library_nodes
trash_library_nodes
list_library_trash
list_library_trash_external_artworks
restore_library_trash
permanently_delete_library_trash
empty_library_trash
```

外置作品管理（设置页「外置作品」）：

```text
list_external_artworks
relocate_external_artwork
relocate_external_artworks_in_directory
move_external_artwork_to_internal
```

开始界面与仓库入口：

```text
get_startup_state
probe_startup_path
create_startup_repository
adopt_startup_repository
run_startup_upgrade
run_startup_self_check
clear_stale_startup_maintenance
create_startup_backup
quit_application
```

仓储空间：

```text
get_repository_storage_overview
scan_repository_storage_disk
scan_external_artwork_storage
```

升级的取消复用 `cancel_backup_operation`（两者共用同一个任务令牌）；headless 的显式升级入口是
`upgrade-repository`，见 `docs/architecture/overview.md`。

所有写操作在 SQLite 事务内完成。树展开状态按稳定节点 ID 保存到浏览器 `localStorage`；当前选择和搜索文本只属于当前窗口状态。
