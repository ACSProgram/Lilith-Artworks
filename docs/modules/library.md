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
- 根库投影 outbox 的应用与重放：`src-tauri/src/projection.rs`
- 仓库定位、Library 查询与事务：`src-tauri/src/library/repository/`（`discovery.rs` 定位/初始化/备用库迁移、`tree.rs` 树 CRUD 与搜索、`trash.rs` 回收站与永久删除）

## 交互

- 分组可以任意嵌套，Artwork 是叶节点。
- 单击选择节点；单击分组同时切换展开。`Ctrl`/`Command` 切换单项选择，`Shift` 选择当前可见范围。
- 拖动已选择节点会按树中的显示顺序批量移动。分组中央表示移入，节点上下边缘表示同级前后排序；拖到“全部作品”移动到根级。
- 新建 Artwork 必须填写标题和初始分支标题；工作文件可选。选择工作文件时 Rust 负责绝对路径、普通文件、仓库外路径和同 Artwork 分支路径唯一性检查；留空时分支 `source_path` 记为空字符串，之后可在历史页清除或重新选择路径，自动备份与主动提交对该分支不可用（见 history-and-backup 文档），但素材板等功能不受影响。
- 搜索匹配节点标题与 Artwork 主分支工作文件路径；选择结果会展开完整祖先路径并定位节点。
- 侧栏底部统计固定在树滚动区之外，同时显示分组数和 Artwork 数；回收站入口显示当前项目数量，树滚动和侧栏高度变化不会带走入口。
- 右键菜单与「新建」菜单都使用共享 `ContextMenu`：提供新建、重命名和移到回收站，并统一 Escape、外部点击、滚动与窗口缩放关闭。服务端再次校验叶节点、循环移动和多选父子去重，不依赖前端保证数据完整性。
- Library 不直接导入应用、History 或 Authenticity 模块。应用层注入 Artwork 工作区渲染器、文件清理重试和自动备份关闭通知的目标查询，并把认证记录或待处理分支转换为应用层导航目标；Library 只负责展开祖先、切换当前 Artwork 和保存定位目标。
- `useLibraryController.ts` 是 `library/api.ts` 的唯一消费者。仓库切换会递增请求代次并清空旧树、选择、搜索和回收站状态；旧仓库的读取、搜索和 mutation 结果不能覆盖新仓库。成功的仓库写操作经统一 `AppEvent` 的 `repositoryChanged` 即时刷新作品树；30 秒刷新保留为后台调度写库（没有事件）与丢事件的兜底。`LibraryModule.tsx` 只编排选择、上下文菜单、编辑器、回收站窗口和 Artwork 工作区渲染。
- `src/app/App.settingsPage.test.tsx` 覆盖仓库 A 切换到复用相同 Artwork/branch UUID 的克隆仓库 B：保存开始即卸载 A，B 不继承 Artwork/分支选择，A 的延迟搜索结果不能回流。

当前批次状态见 `docs/planning/current-handoff.md`，未完成事项见 `docs/planning/todo.md`。

## 仓库打开与初始化

- 保存新仓库路径前，设置页先调用只读命令 `inspect_repository_path(path)` 探测五种状态：`missing`、`not_directory`、`empty_directory`、`repository`（含可迁移的旧文件名数据库）与 `non_repository_directory`。探测不创建目录、不改名备用库，也不初始化 schema。
- `missing` 与 `empty_directory` 需要用户在共享 `ConfirmDialog` 中确认新建，确认后以 `allow_create: true` 保存；`not_directory` 与 `non_repository_directory` 直接报错且不写设置；`repository` 照常保存并沿用现有旧库发现与改名流程。
- `save_app_settings(settings, allow_create)` 的 `allow_create` 是新建许可：为假时只打开既有仓库，缺失目录与空目录都返回可读错误，不会静默建库；为真时才允许初始化不存在的目录或空目录。`initialize` 本身仍拒绝非空且不含可识别数据库的目录，因此确认新建不能把普通目录变成仓库。保存路径在取跨进程 owner lock 之前先跑同一遍只读探测（`check_repository_target`），切换闭包内复检一次以覆盖探测与取锁之间的外部改动；被拒绝的保存不会在用户选中的目录里留下锁库等运行时文件。
- 已配置路径的状态查询、Library/历史/认证命令、清理重试和后台调度都通过应用状态的统一仓库就绪入口，只打开现有数据库，不具备隐式创建能力。
- 如果已配置目录不存在、被外部清空或缺少 `lilith-artworks.sqlite3`，仓库状态返回不可用并保留目录原状；用户需要重新选择新仓库，或先把数据库从备份恢复到原目录。
- 共享 `storage::open` 使用不带 `CREATE` 的 SQLite `READ_WRITE` 打开标志；缺少数据库时直接失败，不生成无 schema 的占位文件。显式初始化负责新 schema 和受控目录创建。
- `AppState` 按当前仓库路径缓存完整校验状态。首次访问、启动状态读取和设置保存执行 `integrity_check(1)`、`foreign_key_check`、format/version、实体 UUID、受控相对路径、分支工作文件路径和持久化 SHA-256 格式校验，并记录校验耗时；同一路径的后续命令只检查标准数据库仍存在且 format/schema version 仍为当前值。轻量检查失败会立即清除缓存，下一次访问必须重新完成完整校验。
- 仓库命令分三级进入：读命令（树、搜索、回收站列表、历史、设置快照）共享仓库租约并运行在后台线程，长备份、恢复或精简期间仍然可用；同进程的写命令先在写入闸门里按优先级排队（Shutdown > Foreground > Interactive > Background，等待有上限且可取消；后台优先级只 try、拿不到即让位），再取得跨进程仓库 owner lock，之后额外持有仓库操作锁互相串行。同进程的第二个写者因此在闸门里等待，不再互相返回 `repository_busy`；跨进程边界不变——另一个进程持 owner lock 时仍立即以 `repository_busy` 拒绝（文案「仓库正在被另一个进程写入；不支持同一仓库的多进程写入」）。进程内排队超时或与本进程写者竞争失败同样返回 `repository_busy`（可重试），但文案为「仓库正在写入，请稍后重试」。只有切换仓库路径的设置保存独占仓库租约，等待全部在途命令结束后再替换路径。前端保存新路径前立即清空旧仓库状态，并以 ready 仓库路径重建 Library/Artwork 工作区，因此仓库 A 与克隆仓库 B 即使包含相同 UUID，旧请求和选择也不会复用到 B。
- 发现旧名称的备用 `.sqlite3` 时，先执行 `wal_checkpoint(TRUNCATE)` 合并已提交 WAL、关闭连接并清理旧 sidecar，再改名为标准数据库名；如果仍有进程占用导致 checkpoint busy，则保留原文件并返回错误，不做不完整迁移。
- 数据库发现与「目录是否非空」判定忽略仓库根目录下的运行时文件：跨进程 owner lock 的锁库 `.lilith-write-lock.sqlite3*` 与 owner 元数据 `.lilith-write-owner.json` 不是作品数据库，也不能让首次初始化被误判为非空目录。
- `schema/` 目录是仓库格式常量、当前建库 SQL、完整校验、轻量校验和 schema 迁移的唯一所有者（`mod.rs` 常量与建表、`v7.rs` 双库建表与表归属、`validate.rs` 校验、`migrate.rs` 迁移）；Library 业务仓储不再内嵌 schema SQL。新建仓库直接以当前 `SCHEMA_VERSION`（v6）落库；打开旧版本仓库时按 `v1 → v2 → v3 → v4 → v5 → v6` 迁移链向前升级。若仓库版本高于当前 `SCHEMA_VERSION`（例如旧程序打开新仓库），打开被直接拒绝且不写入任何结构，避免旧代码按旧表形状破坏数据；不提供降级。
- **v7 双库 DDL（批 1 定稿，批 3 起由拆库迁移使用）**：`schema/v7.rs` 分组保存根库（`repository_meta`、`library_nodes`、`artworks`、`branch_index`、`certification_index`、根清理队列、`repository_backup_runs`）与作品库（`artwork_meta`、`branches`、`history_nodes`、`history_edges`、`final_artifacts`、认证配置与记录、素材板全部表、作品内清理队列、`pending_projection`）的建表 SQL。`TABLE_OWNERSHIP` 登记每张表的数据库与领域归属，建表测试断言实际表集合与清单逐项一致；`pending_file_cleanup` 在两库各有一份，按「数据库 + 表名」判定归属。作品库删除了原先指向根库 `artworks(id)` 的外键，身份改由 `artwork_meta` 校验；`pin_board_texts` 的 `bold` / `italic` / `underline` 三列属于 v7 初始形状。根库 `artworks.migration_failed_reason` 为拆库升级的失败标记（空表示已迁移）。根库 `artworks.storage_root` 是外置作品的绝对根（`NULL` 表示库内 `artworks/<id>/`），**v7 先行预留、当前无读写**：alpha.1 发布即冻结 v7 表结构，外置作品若在 0.4 之后才做，届时补列只能走 v7 → v8 迁移。`branch_index` 还保存调度候选需要的 `source_path_key`、`created_ms`、快速检查计数、上次耗时与工作文件大小，以及 `final_artifact_locked`；这些列只服务跨作品热路径，不复制完整分支状态。作品库的 `branches`、`final_artifacts` 与 `certification_records` 触发器在业务写事务内把待投影行写入 `pending_projection`（同一键只留最新一条）。根库清理队列的 `path_kind` 除 `repository_file` / `repository_directory` / `external_file` 外还放开了 `external_directory`（外置作品的整个作品目录）：前两个按仓库根解析、`external_file` 是「用户导出物」语义，都表达不了库外目录，**取值已预留、清理执行尚未接线**，作品库队列仍只接受两种仓库内取值。DDL 在 alpha.1 冻结，alpha.2 不补列。运行期仍按 v6 建库与自动迁移，拆库迁移由批 3 的执行逻辑完成、批 4 接线到升级流程。
- **拆库迁移（批 3，尚未接线到运行期）**：`schema/probe.rs` 是只读探测通道，用普通 `READ_WRITE`（不带 `CREATE`、不用 `immutable=1`）读取源版本与作品清单，允许 SQLite 生成 `-wal` / `-shm` 或做恢复整理，但不迁移、不改内容。`schema/source.rs` 把 v1–v5 旧库用 SQLite 在线备份 API 复制成工作副本，并在副本上跑冻结的 `v1 → v6` 链；v6 直接使用原根库。`schema/split.rs` 从 v6 源库在暂存目录构建 v7 根库与每作品库（`<staging>/lilith-artworks.sqlite3`、`<staging>/artworks/<id>.sqlite3`）：复制作品树、历史、认证、素材板、整仓备份记录与清理队列，直接由源数据初建 `branch_index` / `certification_index`，`pending_projection` 留空；单作品失败时删除半成品库、在根库作品行写入失败原因并继续，根库或投影失败才中止整次迁移。载荷不动，也不写提交授权——暂存收缩、原子替换与回退属于批 4。
- **开库按作用域显式区分**：根级仓储只经 `storage::open_repository(root)` 打开根库；作品级入口由 `storage::ArtworkHandle`（仓库根 + 作品 ID）解析出 `artworks/<id>/artwork.sqlite3`，句柄统一连接参数并在打开时校验 `artwork_meta`，身份不一致或缺少记录按损坏处理。批 1 已把全部开库调用点改为显式根作用域；批 2 已让历史、认证与素材板的作品级仓储统一收 `&ArtworkHandle`（`backup` 以 root + 作品 ID 自行解析句柄），作品级命令显式携带作品 ID。批 6 起 `ArtworkHandle::open_data` 先读根库 schema 版本：v7 打开作品库并校验身份，v6 及更早仍打开根库。版本号是唯一判据——不根据 `artwork.sqlite3` 是否存在猜测，升级残留不会让旧仓库误走多库路径。
- 打开既有仓库时，`validate_repository_semantics` 除受控相对路径外还校验 `branches.source_path` / `source_path_key`：该字段按设计保存仓库之外的绝对路径，因此走独立的**结构校验**（绝对路径、无设备命名空间、不在仓库目录内），**不检查文件是否存在**（工作文件会被移动或删除，打开仓库必须仍然成功），也不拒绝网络位置（NAS 是合法用法）。挡住的是「打开他人构造或分享的仓库后，路径被写成 `\\.\`、`\\?\` 之类的设备对象或仓库内部文件」——这类值只可能来自手工写入，写入侧早已拒绝。空字符串表示分支尚未选择工作文件，属于合法状态。判定逻辑集中在 `storage::validate_branch_source_path` / `platform::path::path_namespace`，都是纯词法判断，不做 canonicalize。
- 受控相对路径校验跳过空字符串：`history_edges.delta_path` 在检查点父节点名下按设计登记 `''`（表示该边没有反向增量，取消检查点时重建），兼容列 `history_nodes.delta_path` 同样把 `''` 当作未设置。这类值不是路径，不参与相对路径校验，也不要求文件存在；否则清理过一次检查点增量的仓库会因为自己的合法记账而拒绝打开。`snapshot_path` 没有这种记账语义（读取侧把非 NULL 一律当作可用快照），仍要求非空且合法。
- **0.4 计划（进行中）**：仓库改为每作品一库（`artworks/<id>/artwork.sqlite3`），打开旧仓库改为开始界面上的显式升级与回退；当前仍按单库自动迁移。批次、暂存协议与失败决策见
  `docs/planning/0.4-artwork-database-upgrade-scheduling-and-identification-plan-draft-2026-10-22.md`。

## v7 跨作品功能（批 6）

批 6 把作品树、搜索、删除与清理、空间统计、整仓备份与调度候选改为多库口径。运行期仍由
`AppSettings` 的仓库就绪检查按 v6 打开旧仓库；这些 v7 分支在升级执行器（批 4）与开始界面
（批 5）接线后才进入日常路径，单测直接用 v7 夹具覆盖。

- **作品树**：v7 的 `list_tree` 只读根库——`library_nodes` / `artworks` 提供节点与描述，
  `branch_index` 聚合主分支、分支数与待确认告警数，不逐个打开作品库。投影允许一次重放窗口
  的短暂过期；选中作品后以作品库为准。`artworks.migration_failed_reason` 随作品摘要返回，
  作品卡显示「历史记录未迁移，图片与成品文件仍在」。
- **搜索**：v7 只查根库 `library_nodes` 与 `branch_index` 的主分支工作文件路径，不打开作品库。
- **新建**：v7 先在 `artworks/<id>/` 创建并初始化作品库，写入首条分支，再提交根库的作品树
  事务；根库事务失败时删除刚建的作品库。分支写入触发的 outbox 在提交后立即重放，投影滞后
  只记日志，不影响新建成功。
- **投影 outbox**：`src-tauri/src/projection.rs` 按序号顺序把 `pending_projection` 应用为根库
  `branch_index` / `certification_index` 的幂等 upsert 或 delete，成功后删除已处理行；根库忙
  或进程中断只留下待处理行，下次打开作品、启动全量重放（`replay_all`，批 4/5 接线）或后台
  修复继续收敛。分支删除同时清掉该分支的认证投影，避免记录侧删除因父行已消失而漏行。
- **永久删除**：v7 的根库事务只删除 `library_nodes` / `artworks`、两个投影表中该作品的行，
  并把 `artworks/<id>` 整个目录登记到根清理队列；作品库与作品内队列随目录一起删除。错误
  作品库、迁移失败作品的目录都是受管数据，不进入未引用扫描。
- **清理与垃圾扫描**：根队列与各作品库队列分别在自己的连接与事务里处理；作品内条目用该
  作品库的引用清单复查，根队列的作品目录条目是删除授权，不再被该作品库的记录引用阻止。
  垃圾扫描逐作品打开作品库收集引用，只扫描该作品目录；作品库损坏或迁移失败时整块跳过。
- **空间统计**：记录口径从根库读作品树，再逐作品合并历史、认证、素材板数据；作品库不可用
  时跳过该作品并列入 `unavailableArtworks`，设置页在合计数字下方提示被跳过的作品数，磁盘口径
  同样跳过它的受管理文件判定。根库与作品库的 `*.sqlite3*` 统一计入 SQLite，`.upgrade/`
  单独列为「升级残留」。
- **整仓备份与恢复**：备份前 checkpoint 根库与全部作品库，复制整个仓库但排除 `.upgrade/`，
  清单标记仍有待投影行的作品；恢复副本按 `validate_v7_repository` 校验根库与每个作品库。
  历史链 scrub、受控发布文件 scrub 与画板 DDS scrub 都按作品库逐个执行；单个作品库不可用时
  历史/发布 scrub 指名作品失败，画板扫描跳过该作品。
- **调度候选与空闲校验**：`list_scheduled` / `load_scheduled` / 「已启用工作文件数」只读根库
  `branch_index`；最近历史写入时间与待校验节点逐个作品库统计并在内存合并。alpha.1 仍是全仓
  单写者，空闲校验的静默门控仍是仓库级；作品级让位与轮转随批 7 的锁作用域一起做。

## 回收站

作品树节点删除采用 SQLite 软删除。选择分组时，其完整子树作为一个回收站项目保存；同时选择父节点和后代只生成一个回收站根。

- 恢复优先返回原父分组和原排序位置。
- 原父分组已不存在或仍在回收站时，项目恢复到树根。
- 永久删除和清空只能从回收站执行，且都通过共享 `ConfirmDialog` 二次确认（Tauri WebView 中的原生 `window.confirm` 不可靠，禁止再用于不可逆操作）；其中一次性影响整个回收站的「清空回收站」的最终动作由滑动确认控件承担，单条永久删除沿用点击确认。应用工作流在共享运行锁和仓库 lease 内调用 Library 仓储，只把 Artwork 受控目录写入待清理队列，再提交元数据删除并运行清理；首次外部认证导出始终属于用户文件，不会由 Artwork 永久删除或清空回收站删除。仓库文件失败会返回清单并保留为可重试项。
- 永久删除元数据时先显式删除 `final_artifacts`（级联认证记录），再删除历史节点和 Library 根，避免发布节点上的 `ON DELETE RESTRICT` 阻断已发布 Artwork 的清理；分支引用在删除历史前置空。
- **跨领域事务登记（v6 单库）**：永久删除一个 Artwork 在一个事务内改写 `library_nodes`（回收站根）、`branches`（清空 head/分叉起点）、`final_artifacts`（级联 `certification_records`）、`history_nodes`（级联 `history_edges`）与 `pending_file_cleanup`（登记 `artworks/<id>` 目录）。这些表必须同事务：`history_nodes.created_on_branch_id` 是 `ON DELETE RESTRICT`，且「树节点已删但历史/成品还在」会让作品既无法恢复也无法清理。固定顺序（清理入队 → 清空分支引用 → 删成品/认证 → 删历史 → 删树节点）由 `library/repository/trash.rs` 的 `permanently_delete_trash_root` 维护；`permanent_deletion_rolls_back_when_a_cross_domain_delete_fails` 在删除成品时注入失败，断言回收站根、分支 head、成品、认证记录与清理队列全部保持原状。
- **v7 永久删除**：跨库没有原子事务，改成「根库目录为准 + 作品目录整体进清理队列」。根库事务删除目录行、删除该作品的两个投影行并登记 `artworks/<id>`；历史、认证与素材板数据随作品库目录一起在清理执行时消失。清理完成前作品库文件仍在原位，但任何入口都以根库目录判断作品是否存在。
- Artwork 内部的历史节点裁剪不使用项目回收站，仍按历史图规则直接永久删除。

分支表保存连续自动备份失败次数、下一次重试时间和待确认的自动备份关闭通知；认证记录的仓库副本路径为非空约束；`pending_file_cleanup` 队列规定：仓库文件/目录只保存相对路径并在执行前校验仓库边界；仅发布创建失败等应用仍拥有外部临时结果的流程登记外部文件，取消发布不删除用户的首次导出文件。成功项出队，失败项记录错误；应用启动时的自动重放与页面「全部重试」都只处理仓库内条目，外部文件条目必须在设置页逐条确认后凭显式 id 执行（空 id 不等于「处理全部」），细节见 `docs/modules/history-and-backup.md`。

清理命令仍由应用层拥有；Library 通过注入回调重试失败项。作品树的 Artwork 摘要包含自动备份关闭通知计数；应用层提供确认命令和 `get_backup_disable_notice_target` 导航查询，后者通过 History 公开仓储能力稳定选择一个仍在作品树中的待处理分支。告警中的“查看分支设置”只打开对应 Artwork 的历史页并选择该分支，不确认通知；“知道了”继续独立确认当前全部 Artwork 通知。前端在成功写操作的 `repositoryChanged` 事件上即时刷新摘要，并以 30 秒轮询兜底后台自动备份等不经过 coordinator 事件的写库，从而显示调度产生的新通知。跨 Library、Authenticity 和应用层复用的清理结果 DTO 位于 `src/shared/fileCleanup.ts`，不再反向导入 `src/app/types.ts`。

## 当前命令

```text
get_repository_status
list_library_tree
search_library
create_library_group
create_library_artwork
rename_library_node
move_library_nodes
trash_library_nodes
list_library_trash
restore_library_trash
permanently_delete_library_trash
empty_library_trash
```

所有写操作在 SQLite 事务内完成。树展开状态按稳定节点 ID 保存到浏览器 `localStorage`；当前选择和搜索文本只属于当前窗口状态。
