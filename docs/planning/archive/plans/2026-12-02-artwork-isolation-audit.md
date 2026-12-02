# 作品独立架构审查与整改计划草稿

更新时间：2026-12-02

## 目的

复核 v7「每作品一库」落地后，是否还有旧的单库、全仓单写者或粗颗粒度状态残留。
本计划逐条给出结论：真需改、合理全局语义、过度工程或待用户决策。结论来自当前代码与调用链，不把未验证设想写成已验收事实。

## 范围与口径

- 审查对象：`dev` 分支当前工作树，包含尚未提交的整仓写入横幅相关改动。
- 覆盖路径：`src-tauri/src/app/command_runtime/`、`backup/`、`history/`、`cleanup.rs`、
  `storage.rs`、`library/`、`authenticity/`、`pin_board/`、`app/settings/`、`app/usecases/`，
  以及 `src/app/`、`src/modules/`、`src/shared/` 的前端运行状态与事件消费。
- 证据：以具体函数、SQL、调用链和现有测试为准；文档只作为背景，不单独证明实现。
- 不在本计划内：批 9 素材板文字样式、批 10 外置作品功能实现、发布前压力测试与人工 GUI 验收。

## 判定标准

1. **真需改**：破坏作品隔离、会造成跨作品阻塞/串数据/误取消，或与已声明契约直接矛盾。
2. **合理全局语义**：操作本身跨作品或进程级，粗颗粒度是正确边界；不改代码，必要时只补文档或注释。
3. **过度工程**：当前规模下收益低于复杂度，或需要改冻结 schema/协议却只解决边缘性能问题。
4. **待用户决策**：代码无法判断是有意设计还是残留，且不同选择会实质影响行为或架构。

## 用户决策记录

- **全局独占后台长任务**：确认纳入 `repositoryMaintenance`，显示全局横幅并禁用所有作品写入。
  理由是把后端已经存在的独占等待变成可见提示，不新增真实阻塞。
- **认证发布/预览单槽**：确认保持全局单槽。TrustMark 引擎是全局单例，按作品并行需要拆掉引擎互斥，收益有限；
  只在 `authenticity/state.rs` 补注释说明这是有意设计。

## 复核纠正

上一轮口头报告有两条误判，深查后纠正，不进入整改清单：

- 历史页 `HistoryModule.tsx:78-79` 读的 `runtime` 是 `useHistoryController.ts:510` 返回的
  `scopedRuntime`，已经按当前作品过滤，不是全局原始状态。无需改。
- `HistoryModule.tsx` 的 `visibleRuntime` 另有用途：把本地 UI 操作合成进度展示。若拿它做写门控，
  会把本地状态误当后端锁。

另外两条上一轮标为“需改”的项目经复核属于有意语义，也排除：认证受控文件 scrub 的 fail-closed，
以及素材板结算的全局 shutdown 屏障。

## 结论总表

| 编号 | 事项 | 判类 | 优先级 | 本轮动作 |
| --- | --- | --- | --- | --- |
| A1 | 取消令牌串扰 | 真需改 | P0 | 命令取消绑定到自己的任务令牌 |
| A2 | 全局长任务维护标记漏项 | 真需改 | P0 | 按实际独占屏障置位，短交互写仍为 false |
| A3 | 历史页全局 busy | 合理全局 | — | 不改，已纠正误判 |
| A4 | 素材板结算全仓 shutdown | 合理全局 | — | 不改 |
| A5 | 认证任务单槽 | 合理全局 | — | 不改代码，补注释 |
| A6 | 升级取消与前端取消兜底 | 真需改 | P1 | 定向取消，去掉 tasks[0] 兜底 |
| B1 | 素材板纹理缓存键缺作品 ID | 真需改 | P0 | 缓存键加 artworkId |
| B2 | 认证 scrub 单库失败 | 合理全局 | — | 不改 |
| B3 | 只读识别路径写根库投影 | 真需改 | P1 | 删除 decode 路径的 DELETE 副作用 |
| B4 | 作品级临时文件用仓库根 temp | 合理全局 | — | 不改 |
| C1 | GUI v6 静默迁移路径 | 过度工程 | — | 不改代码，补注释 |
| C2 | v7 打开校验偏粗 | 过度工程 | — | 不改；后续 v8/外置时再补版本守卫 |
| C3 | 空闲校验与调度门控全仓 | 合理全局 + 已知性能粗 | P2 | 按 todo 既有排期，不塞进本轮 |
| C4 | 外置作品预留 | 合理全局 | — | 不碰 |
| D1 | 事件桥缺作品维度 | 过度工程 | — | 不改 |
| D2 | 切换时运行态短暂回流 | 合理全局 | — | 不改 |
| D3 | 素材板常驻传输状态 | 合理全局 + 可选 UI 清理 | P3 | 可选几行清理 |
| D4 | 识别页跨作品语义 | 合理全局 + 文案 | P3 | 可选文案修正 |

本轮确认的真需改共 5 项：A1、A2、A6、B1、B3。其余要么是有意全局语义，要么是已知排期，要么是收益低于成本。

---

## A. 取消、运行状态与锁

### A1 取消令牌串扰

- **初始发现**：按 operationId 定向取消已经登记任务，但业务命令可能读全局取消状态。
- **深入检查**：
  - `backup/runtime.rs:814-820` 的 `cancelled()` 是
    `active.iter().any(|task| task.cancel.is_cancelled())`，没有 operation_id 过滤。
  - `cancel.rs:46-49` 的 `CancelToken::for_backup` 把 interactive 与 silent 两层都绑到这个函数；
    `coordinator.rs:147` 在 `execute` 里构造它，`coordinator.rs:978-980` 的 `context.cancel()` 返回它。
  - `coordinator.rs:323` 的前台命令先 `cancel_background()`；被取消的后台任务在闭包返回前仍在
    `active_tasks` 里（`runtime.rs:403-409` 才移除），所以同一时刻其它作品任务的 `context.cancel()` 都读到 true。
  - `coordinator.rs:338` 还把这个令牌作为 `wait_cancel` 传入；`runtime.rs:694-729` 的配额排队因此可能直接返回
    `LongWaitError::Cancelled`，让刚进站的前台命令自己报取消。
  - `cancel.rs:40-42` 的注释声称“让位取消不计入，不会误伤刚进站的前台命令”，与实现直接矛盾。
  - 现有测试 `scheduler.rs:1935-1951`、`runtime.rs:1135-1150` 只验证单任务信号或闸门绕行，没有覆盖跨任务可见性。
  - `docs/architecture/overview.md:179-180` 已声明“取消按 operationId 定向”，实现与文档不一致。
- **判类**：真需改，P0。
- **全局语义检查**：`BackupState::cancelled()` 本身对退出和调度器有意义，应保留；不能再作为每个命令的业务取消来源。
  `coordinator.rs:663-672` 的 `gate_cancel()` 是正确的局部绕行，保留。
- **建议动作**：
  1. 让 `CommandContext` 持有的取消令牌与登记任务的令牌成为同一份；`register_task`（`runtime.rs:362-401`）
     不再为每个任务另建互不相干的 standalone 令牌，或显式接收命令令牌并绑定。
  2. `request_cancel(Some(id))`（`runtime.rs:797-811`）仍只置位目标任务的令牌；业务闭包通过自己的
     `context.cancel()` 观察，热循环继续用 `observed()`。
  3. `cancel_background()` 只置位后台任务令牌，不污染前台命令。
  4. 更新 `cancel.rs` 的过期注释，补跨任务隔离测试。
- **验证**：新增测试：取消作品 A 的任务后作品 B 的 `context.cancel()` 仍为 false；前台命令让位后台任务后自身不被判取消；
  分块 I/O 的目标令牌仍能在检查点生效；现有闸门测试不回归。

### A2 全局长任务维护标记漏项

- **初始发现**：新 `repositoryMaintenance` 标记没有覆盖所有全局独占任务。
- **深入检查**：
  - `runtime.rs:440-444` 只在 `scope=="global"` 且任务种类为 `RepositoryBackup` / `RepositoryScan` / `Upgrade` 时置 true。
  - `coordinator.rs:560-585` 的 `acquire_barrier` 用 `artwork_id=None → BarrierMode::Exclusive` 判断真实屏障。
  - 真实漏项：
    - `usecases/authenticity.rs:41-56` 的索引重建：`run_foreground_task(None, None, IndexRebuild)`，独占但 flag=false。
    - `scheduler/idle.rs:139-164` 的空闲校验：`acquire_owner(None)` + `IdleVerify`，独占但 flag=false。
    - `backup/scheduler.rs:272-279` 的无作品归属自动备份：`AutomaticBackup`，独占但 flag=false。
    - 退出结算（`usecases/pin_board.rs:198`）取全局 Exclusive 但不登记任务，状态里连 task 都没有；这属于 A4 的合理全局语义，
      不作为本项修复目标。
  - 反例必须保留：`runtime.rs:1080-1105` 与 `repositoryWriteState.test.tsx:44-57` 明确断言普通全仓交互写
    （library 重命名、清理重试等 `TaskKind::Generic`）必须为 false，否则所有作品会被短写禁用，形成自锁。
- **判类**：真需改，P0；用户已确认“纳入并提示”。
- **全局语义检查**：只修**长时间持独占屏障**的种类；短交互写保持 false。空闲校验会显示全局横幅并禁用所有作品写入，
  这是用户确认后的取舍，不新增真实锁竞争。
- **建议动作**：
  1. 在 `runtime.rs:440-444` 抽出 helper（如 `is_repository_maintenance(scope, task_kind)`），纳入
     `IndexRebuild`、`IdleVerify` 和全局 `AutomaticBackup`，继续排除 `Generic`。
  2. `RepositoryWriteBanner.tsx:31` 与 `shared/repositoryWriteState.ts:14` 的文案明确为
     “仓库级维护期间所有作品写入暂不可用”。
  3. `shared/repositoryWriteState.ts:6` 保留 `scope === "global" && task.repositoryMaintenance` 双保险。
- **验证**：Rust 单测覆盖三类新 true 与普通 global Generic 的 false；Vitest 覆盖横幅显示与
  `useWriteGuard` 对所有作品返回 disabled。

### A3 历史页全局 busy

- **深入检查**：`useHistoryController.ts:469-493` 生成 `scopedRuntime`，`:510` 把它作为 `runtime` 返回；
  `HistoryModule.tsx:78-79` 读的就是它。`visibleRuntime`（`:495-502`）只合成 `localOperation` 用于进度展示。
  `repositoryWriteGuard`（`shared/repositoryWriteState.ts`）已覆盖全局维护与同作品任务。
- **判类**：合理全局，已排除。上一轮报告中“全局 runtime 架空按作品过滤”的说法不成立。
- **建议动作**：不改代码；在本计划中保留纠正记录，避免重复提出。

### A4 素材板结算全仓 shutdown 写

- **深入检查**：`usecases/pin_board.rs:189-211` 的 `finalize_board` 调用
  `coordinator.rs:467-489` 的 `run_repository_write_shutdown`，取 `None → Exclusive` 屏障。调用点有三类：
  退出结算（`AppRuntimeProvider.tsx:71-88` → `pin-board/lifecycle.ts`）、
  切仓库（`useStartupController.ts:144-155`）、后台回收（`pendingSettle.ts:288,327`）。
  `runtime.rs:914-935` 的 `wait_for_active_tasks()` 只等登记任务，等不到 repositoryWrite 类写；全局屏障是退出/切库收口的唯一手段。
- **判类**：合理全局。
- **改成作品级会破坏什么**：屏障变 Shared 后不再等待其他作品在途写，退出或切库时可能写错库或丢数据；
  Shutdown 优先级也只作用于当前作品闸门。
- **建议动作**：不改代码；在 `pin_board.rs:195-197` 注释补一句“全局屏障用于退出/切库收口，是有意设计”。

### A5 认证任务单槽

- **深入检查**：`authenticity/state.rs:34-40` 有全局 `operation` 单槽；`begin_operation`（`:62-85`）在已有任务时直接报错；
  `request_cancel`（`:87-97`）无作品维度。`with_engine`（`:107-128`）持有全局 Mutex 执行整段闭包，模型只加载一次。
  `usecases/authenticity.rs:169`（发布）与 `:191-196`（预览）都占槽。
- **判类**：合理全局，用户已确认保持。
- **建议动作**：不改代码；在 `state.rs` 的 `operation` 字段旁补注释说明全局单槽是有意设计，
  原因是 TrustMark 引擎与模型全局单例，按作品并行需要拆引擎互斥且收益有限。

### A6 升级取消与前端取消兜底

- **深入检查**：
  - `backup/commands.rs:127-132` → `runtime.rs:797-811`：`operationId=None` 会取消所有 active task。
  - `useStartupController.ts:264-270` 的 `cancelUpgrade()` 调 `appApi.cancelBackupOperation()` 无参，
    `app/api.ts:91-92` 发 `{operationId: null}`，因此点“取消升级”会连带取消后台任务。
    这与 `docs/architecture/overview.md:179-180`“只有退出流程仍取消全部”矛盾。
  - `useStartupController.ts:104-124` 对备份已在 `operationStarted` 记录 operationId；升级分支只处理 progress/finished，
    没有记录 started。
  - `RuntimeProgressProvider.tsx:90-100` 用 `operationId ?? runtime.tasks?.[0]?.operationId ?? null`；
    `useSettingsOperationRunner.ts:101-108` 在未找到设置任务时显式传 `null`，会落到 `tasks[0]`（最早任务，
    `runtime.rs:453`），可能取消错误任务并误报成功。
- **判类**：真需改，P1。
- **建议动作**：
  1. 开始界面在 `operationStarted`（domain=repository）时记录升级 operationId；若事件缺失，从
     `getBackupRuntimeStatus().tasks` 中按升级任务种类选出。`cancelUpgrade()` 必须传该 id。
  2. `RuntimeProgressProvider.tsx:90-100` 区分“未指定 id”与“明确 null”；没有明确目标时不调用取消，
     不再回退到 `tasks[0]`。
  3. 保留退出流程的 `request_cancel(None)` 全量取消语义。
- **验证**：Vitest 覆盖升级取消传参；设置页无可取消任务时不触发 `cancelBackupOperation`；
  Rust 保留 `request_cancel(None)` 的退出测试。

---

## B. 数据、缓存与隔离

### B1 素材板纹理缓存键缺作品 ID

- **深入检查**：
  - `library/schema/v7.rs:445-467` 中 `pin_boards.id` 与 `pin_board_items.id` 都是
    `INTEGER PRIMARY KEY AUTOINCREMENT`，DDL 在每个作品库各建一份，因此不同作品的 ID 必然重复。
  - `pin_board/dds/cache.rs:38-55` 的 `TextureCacheKey` 只有 `root / board_id / item_id / max_dimension`，
    注释只防“切换仓库”，没防“同仓库切换作品”。
  - 调用链：`pin_board/mod.rs:508-534`（命令已带 artwork_id）→ `usecases/pin_board.rs:437-459` →
    `repository/bitmap_io.rs:176-207`。`bitmap_io.rs:192` 传的是 `session.root()`（仓库根），
    `:193-195` 一旦命中就直接返回缓存 payload，不再读当前作品 DDS。
- **判类**：真需改，P0。这是跨作品串数据，不是路径风格问题。
- **建议动作**：
  1. `cache.rs:39-55` 的 `TextureCacheKey` 增加 `artwork_id: String` 并更新 `new()`。
  2. `bitmap_io.rs:176-207` 的 `read_texture` 增加 `artwork_id` 参数并传给缓存键。
  3. `usecases/pin_board.rs:437-459` 透传已有的 `artwork_id`；命令层无需改。
  4. 更新 `cache.rs:119-208` 的测试辅助，新增“同仓库、同 (board,item,dim)、不同作品不命中”。
- **验证**：回归测试断言两个作品各自读到自己的纹理；现有仓库切换测试不回归。

### B2 认证受控文件扫描单库损坏

- **深入检查**：`authenticity/scrub.rs:18-79` 在 split 仓库下逐作品打开库，遇到不可读作品库直接整次失败，文案含作品 ID。
  调用方经 `usecases/backup.rs:272,310`、`app/contracts.rs:42`，最终由 `useSettingsOperationRunner.ts:92-98` 通知用户。
  `docs/modules/library.md:97-98` 与计划正文明确写“历史/发布 scrub 指名作品失败，画板扫描跳过该作品”。
- **判类**：合理全局。发布文件完整性是真实性证明，无法校验即不能宣称完整，fail-closed 正确；
  派生投影和画板 DDS 可重建，才适用跳过降级。
- **建议动作**：不改代码；在 `scrub_controlled_files` 注释补一句区分两种语义并指向 `library.md`。

### B3 只读识别路径写根库投影

- **深入检查**：
  - `usecases/authenticity.rs:265-273` 的 `decode` 走 `context.run_read`；`coordinator.rs:1000-1012` 是共享读租约，不取 owner lock。
  - `authenticity/repository.rs:303-310` 在投影行存在但作品库记录不存在时调用 `remove_index_row`；
    `:430-443` 执行 `storage::open_repository(root)` + `DELETE FROM certification_index`。
  - `storage.rs:242` 设了 5 秒 `busy_timeout`；根库写事务期间这条 DELETE 会让只读命令等待，正是只读租约要避免的。
  - 搜索路径 `repository.rs:329-355` 不写根库，说明这是 decode 独有副作用；投影由 outbox 最终收敛，删行不是正确性必需。
- **判类**：真需改，P1。
- **建议动作**：
  1. `authenticity/repository.rs:303-310` 去掉 `remove_index_row(...)`，只记录 warn，并返回
     `details_available=false` 的投影级候选，与“作品库不可读”的降级一致。
  2. 不再被调用的 `remove_index_row`（`:430-443`）可删除；调整 `repository.rs:882-886` 附近相关测试。
  3. 加一条守护：只读识别期间不产生根库写锁等待。
- **验证**：Rust 单测断言失效投影行不被 decode 删除；只读命令在根库写事务期间仍能返回。

### B4 作品级临时文件用仓库根 temp

- **深入检查**：`backup/restore.rs:191,762,1112` 确为 v6 时期遗留的 `root.join("temp")`；
  `:284,1031` 已改为作品目录 temp。`chunk_file/delta.rs:82-91` 的 `tempfile_in` 使用随机文件名，
  `cleanup.rs:846-889` 的 `sweep_repository_temp` 专门清扫这些 scratch，30 分钟宽限期覆盖进行中的链解析。
- **判类**：合理全局。确有历史痕迹，但随机名 + 专门清扫使其不会串作品；统一路径还要同步改清扫范围，收益低于成本。
- **建议动作**：不改代码；在本计划写明理由，避免下一轮重复提出。

---

## C. 仓库入口、调度与预留

### C1 GUI v6 静默迁移路径

- **深入检查**：`library/repository/discovery.rs:107-110` 对非 v7 仓库仍 `schema::migrate`；
  `app/settings/state.rs:156-207` 的就绪入口与 `app/settings/commands.rs:123-146` 会调用它。
  但正常 GUI 路径被 `startup.rs:137-227`、`useStartupController.ts:364-366`、`App.tsx:124-126` 挡住；
  升级中断路径先被维护租约拦住（`repository_lock.rs:1268-1285`），主界面不挂载。
  `headless.rs:852-871,1502-1506` 与夹具明确依赖 v6 支持，共用同一个就绪入口。
- **判类**：过度工程。要走到迁移必须绕过启动门控或手改设置/数据库；在共享入口加 v7 守卫会破坏 headless 已声明的行为，
  必须按 `process_role` 分流才能安全。
- **建议动作**：不改代码；修正 `discovery.rs:96` 的过期注释（实际只校验根库，不是“根库与全部作品库逐库校验”）。

### C2 v7 打开校验偏粗

- **深入检查**：`schema/split.rs:121-128` 的 `validate_v7_root` 只查根库完整性与版本；
  `:134-153` 的 `validate_v7_repository` 才逐作品检查，只用于升级后自检。
  `storage.rs:195-199` 的 `ArtworkHandle::open` 只经 `verify_artwork_meta` 校验作品 ID（`:215-234`）。
  v7 是首个拆库格式，v6 根库没有 `artwork_meta`，旧库混入会被身份校验拒绝；当前不存在 schema<7 的作品库产物。
- **判类**：过度工程。只查根库是“单库损坏不拖垮整仓”的有意设计；作品库版本守卫要到 v8 或外置导入才有真实场景。
- **建议动作**：不改代码；后续引入 v8 或外置作品时，在 `ArtworkHandle::open` 补
  `artwork_meta.schema_version` 校验（复用 `split.rs:155-163` 的口径）。

### C3 空闲校验与调度门控全仓

- **深入检查**：`scheduler/idle.rs:139` 取 `acquire_owner(None)`，`:148` 登记 `IdleVerify`，是跨作品独占屏障；
  `verification_repository.rs:94-153` 每轮遍历所有作品库取候选，`schedule_repository.rs:363-385` 的
  `latest_history_write_ms` 同样逐库；`scheduler.rs:166-167` 的门控每轮调用，`idle.rs:184,205` 在每个节点边界复查，
  单批最多约 9 次全作品库开库。根库 `branch_index` 没有 `verified_ms` 或最近写入时间的聚合列，遍历是数据位置决定的。
- **判类**：合理全局语义 + 已知性能粗。正确性不破隔离；`todo.md` 已把“按作品轮转”列为 P2，排期在批 7 收尾 / 批 8。
- **建议动作**：本轮不改。按既有 P2 排期做时，需在根库投影补待校验计数与最近历史写入时间，再把
  owner lock 与长任务作用域改成具体作品 ID，屏障降为 Shared。不要为了本轮把它塞进代码。

### C4 外置作品预留

- **深入检查**：`library/schema/v7.rs:194-204` 的 `artworks.storage_root` 只有 DDL 与测试，零读写；
  `:256-262` 的 `external_directory` 是队列取值的预留。`cleanup.rs:26,1333` 对该取值明确返回
  “库外目录的清理要到外置作品支持后才可用”，`:2525-2547` 锁定自动重放跳过。
- **判类**：合理全局，设计预留；`todo.md` 已排在批 10（0.5.0）。
- **建议动作**：不碰。当前“队列接受 + 执行拒绝 + 自动重放跳过”是安全占位语义。

---

## D. 前端事件与工作区

### D1 事件桥缺作品维度

- **深入检查**：`appEvents.ts:20-31` 的基础信封没有 artworkId，但 `operationFinished` 已有可选字段（`:36-44`）；
  `useRuntimeSubscription.ts:57-69` 按版本、仓库 key、时间戳过滤。真正需要作品维度的历史订阅
  （`useHistoryController.ts:289-309`）已在 `:295-298` 记录并由 `:42` 过滤，其余订阅是仓库级或全局级。
- **判类**：过度工程。后果只是同仓库内多做几次刷新，不是错误数据回流；v1 契约虽允许追加可选字段，
  但要同时改前后端类型、事件构造与订阅者，收益只有边缘性能。
- **建议动作**：不改代码，本计划记录理由后关闭。

### D2 切换时运行态短暂回流

- **深入检查**：`RuntimeProgressProvider.tsx:28,71-88` 持有全局 runtime 与 3 秒轮询；
  `AppRuntimeProvider.tsx:41-45` 在仓库变化时重置事件 key，`App.tsx:136` 整树重挂；
  作品切换由 `ArtworkWorkspace.tsx:106-110` 的 `key={artworkId}` 重挂历史页，消费端已按作品收敛。
- **判类**：合理全局。可能看到一次旧快照，但那是 ≤3 秒的全局状态陈旧，不是旧作品数据被当成新作品数据。
- **建议动作**：不改代码。

### D3 素材板常驻传输状态

- **深入检查**：前端单并发（`usePinBoardTransfers.ts:119-124`），后端单个全局 AtomicBool 每次开始复位
  （`pin_board/transfer.rs:6-8,18-37`）；每条命令闭包捕获发起时的 artworkId，不会串作品写入。
  残留点：作品切换但仍留在素材板视图时 `active` 不变，`:132-134` 的 effect 不触发，
  `transferProgress` / `transferBusyRef` / `transferOperationId` 不清，可能短暂显示上一作品进度并阻塞新作品发起传输。
- **判类**：合理全局 + 可选 UI 清理。全局取消标记不要改成按作品 key，那会破坏单并发语义且无收益。
- **建议动作**（可选 P3）：在 `usePinBoardTransfers.ts:132-134` 的 effect 增加 `artworkId` 依赖，
  切换时清 refs 与 `setTransferProgress(null)`，并置取消标记。

### D4 识别页跨作品语义

- **深入检查**：`IdentificationView.tsx` 挂在作品工作区内，但搜索/重建是根库全局操作
  （`useIdentificationController.ts:97-133`、`authenticity/commands.rs:69-103`）。这是跨作品溯源的正确语义。
  文案已部分体现“覆盖 N 个作品”（`:95`），但重建按钮标题（`:93`）只写“重建索引”。
- **判类**：合理全局 + 文案建议。`:23` 的 `useWriteGuard` 不带 artworkId 是保守策略，不是串数据。
- **建议动作**（可选 P3）：把按钮标题改为“全局导出记录（跨作品）”，给重建按钮加 title 说明扫描全仓。

---

## 实施批次

### 批次 1：正确性修复

- A1 取消令牌串扰
- A6 升级取消与前端兜底
- B1 纹理缓存作品键
- B3 只读识别不写根库

### 批次 2：锁状态诚实化

- A2 全局长任务维护标记与横幅文案
- 同步更新 `runtime.rs`、`repositoryWriteState.ts` 与相关测试

### 批次 3：低风险收尾

- A4 / A5 / B2 / C1 / C2 的注释补充
- D3 传输状态清理、D4 文案修正

### 后续排期，不进本轮

- C3 空闲校验按作品轮转：按 `todo.md` 的 P2 排期
- C4 外置作品：按批 10（0.5.0）
- 批 7 / 批 8 的 GUI 验收与中断矩阵：按 `todo.md` 人工验收段

## 验收口径

- A1：跨任务取消隔离测试；前台让位不自取消；分块 I/O 的目标令牌仍生效。
- A2：三类长任务 flag=true；普通 global Generic 仍 false；横幅显示且所有作品写守卫禁用。
- A6：升级取消传 operationId；无可取消任务时不触发 `cancelBackupOperation`；退出全量取消仍保留。
- B1：同仓库不同作品、同 (board,item,dim) 不命中缓存；仓库切换测试不回归。
- B3：decode 不删除失效投影行；只读命令不被根库写事务阻塞。
- 验证命令按改动匹配：Rust 相关模块单测、前端对应 Vitest 文件、`npm test`；不运行
  `src-tauri/tests/` 压力测试，也不执行 `npm run ci:local`。

## 文档维护

- 本文件是当前计划草稿；落地时按项目约定在 `todo.md` 保留指针，已完成批次不在此累积历史。
- 真需改项完成并通过验证后，从 `todo.md` 删除对应条目并把实施记录归档，不在表层留下“已通过”痕迹。
- 不改项已经在本文件写明理由，下一轮审查不再重复提出，除非代码或产品语义发生变化。
