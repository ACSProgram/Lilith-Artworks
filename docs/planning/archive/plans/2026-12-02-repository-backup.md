# 整仓备份修复与统一写状态计划（2026-12-02）

状态：已实施（2026-12-02）；自动验证通过，人工验收仍待维护者执行。本文只覆盖整仓备份的 P0 修复与 P1 取舍；不改变备份格式、
恢复语义与仓库 schema。P0 全部纳入执行；P1 只保留必要项，增量备份不做，按作品
并行暂不做。

## 1. 结论先行

1. **两个备份入口共用同一个核心**：`backup::create_repository_backup`。差异在
   包装层、锁语义和界面，不是两套实现。
2. **升级页备份慢的主因不是复制，是 v6 历史校验重复了 4 次**：v6 的
   `artwork_verification_inventory` 没有按作品过滤，4 个有节点的作品各自拿到
   全仓 58 个节点，共 232 次节点校验。日志里 58 个节点的进度重复了 4 轮。
3. **复制是磁盘受限，校验是 CPU 受限**。v7 设置页备份：复制 6.9 GB 约 12 秒
   （约 575 MB/s，同盘读写合计约 1.15 GB/s），校验约 36 秒（物理读 5.22 GB，
   约 145 MB/s；逻辑解压 45.42 GB，约 1.26 GB/s）。磁盘顺序读实测约 1.5 GB/s，
   所以校验的瓶颈不在磁盘。
4. **按作品并行有收益但不大**：最大的作品占逻辑字节的 69%，按作品并行理论上限
   约 1.4 倍（48 秒 → 约 38 秒），实现成本却包含线程池、进度合并与 SQLite 写并发。
   现在不做；如果以后要做，优先在最大作品内部按独立链/块并行，而不是只按作品分。
5. **增量备份不做**：复制只占 12 秒，做 manifest diff、硬链接/内容寻址、GC 与
   恢复兼容的复杂度远高于收益。
6. **锁的问题不是“锁太短”，而是“锁不可见”**：整仓备份持全局独占屏障，写操作
   会等 10 秒后返回 `仓库正在写入，请稍后重试`，读操作不受影响。正确做法是暴露
   一个统一的仓库写状态，让所有写入口派生置灰，而不是逐个按钮判断。

## 2. 现场证据

### 2.1 两次备份的时间线

| 阶段 | 升级页备份（v6） | 设置页备份（v7） |
| --- | --- | --- |
| 开始 | 10:11:23 | 10:20:11 |
| 复制 6.9 GB | 24 秒 | 12 秒 |
| 校验历史链 | 145 秒 | 36 秒 |
| 发布 | 失败：`os error 5` | 成功 |
| 总耗时 | 169.9 秒 | 48.4 秒 |

升级页日志在 `10:14:13` 还有一条 `repository read lease waited 152182 ms`：
备份用写租约把本进程的读命令挡了 152 秒。设置页备份用读租约，读命令不受影响。

### 2.2 v6 校验重复

仓库共 6 个作品、58 个历史节点；有节点的是 4 个作品（5、30、12、11 个节点）。

- v6 的 `ArtworkHandle::open_data()` 打开根库（`src-tauri/src/storage.rs:185-191`）。
- `artwork_verification_inventory` 的 SQL 没有 `artwork_id` 条件
  （`src-tauri/src/history/verification_repository.rs:20-34`）。
- `scrub_history` 按作品循环（`src-tauri/src/backup/restore.rs:503-549`），
  每个作品都拿到全部 58 个节点。

结果：4 个有节点的作品 × 58 = 232 次校验。日志里 `1/58`、`6/58`、`37/58`
重复 4 轮，正好对应 4 个作品。v7 每个作品一个库，清单只含自己的节点，日志是
`5/30/12/11`，合计 58。

### 2.3 备份内容

成功备份清单：558 个文件、6.9 GB、58 个历史节点、1 个成品、1 条认证记录。

| 内容 | 是否包含 | 说明 |
| --- | --- | --- |
| 根库 `lilith-artworks.sqlite3` | 是 | |
| 各作品库 `artwork.sqlite3` | 是 | |
| `snapshots/*.lbc`、`deltas/*.lbd` | 是 | 最大快照 2.4 GB、1.35 GB |
| 画板 DDS | 是 | |
| 成品与认证副本 | 是 | |
| `certs/ed25519-chain.pem` | 是 | |
| `.upgrade/` | 否 | 明确排除 |
| SQLite `-wal/-shm/-journal` | 否 | |
| 锁库/owner 元数据 | 否 | |
| `temp/` | **是** | 本次带了 2 个 `authenticity-preview` 缓存文件；按设计 `temp/` 是暂存区，应排除 |

备份是文件级整仓复制，不是逻辑导出。分支工作文件在仓库外，备份不包含；恢复后
仍需保证外部工作文件可用，或重新选择。

### 2.4 发布失败与 C 盘占用

失败备份的目标目录是 `F:\temp`：该目录的创建时间是 `10:11:19`，失败备份在
`10:11:23` 开始；成功备份的最终目录也在 `F:\temp`。源仓库同样在 F 盘，C 与 F
是两块不同的 NVMe（Disk 1 / Disk 2）。暂存目录和最终目录都在 `destination_parent`
下，`fs::rename` 是同一卷内的目录改名，**跨卷不成立**。

`os error 5` 是 Windows 目录改名时目录内仍有打开句柄导致的 `ERROR_ACCESS_DENIED`；
跨卷会返回 `ERROR_NOT_SAME_DEVICE (17)`，权限问题也不会在 9 分钟后同一目录成功。
最可能是 Defender、索引器或资源管理器短暂持有 6.9 GB 新文件的句柄。代码没有重试，
所以一次瞬时占用就报废了 170 秒的工作；P0-A 加重试与路径日志。

C 盘的满占用不是备份数据本身：备份进程在 C 盘只写应用日志（
`C:\Users\…\AppData\Local\com.lilith.artworks\logs`）并可能触发系统缓存/页面文件。
下次备份时用资源监视器按“文件”列确认；如果确认是 Defender，给备份目录加排除项。

## 3. 现状架构

### 3.1 两个入口，一个核心

| | 升级页 | 设置页 |
| --- | --- | --- |
| 前端 | `StartupScreen.runBackup` | `BackupSettingsPage` → `useRepositoryBackupMaintenance` |
| 命令 | `create_startup_backup` | `create_repository_backup` |
| use-case | `usecases::startup::backup_repository` | `usecases::backup::create_repository_backup` |
| 协调器 | `run_repository_switch(None, true)` | `run_foreground_task(None, None, RepositoryBackup)` |
| 跨作品屏障 | **无**（`target_repository = None`） | 独占 |
| 跨进程 owner lock | **无**（`target_repository = None`） | 有 |
| AppState 租约 | 写租约（阻塞读） | 读租约（不阻塞读） |
| 任务种类 | `Generic` | `RepositoryBackup` |
| 进度/取消 | 有事件，前端不订阅；无取消 | 设置页订阅，可定向取消 |
| 核心 | `backup::create_repository_backup` | 同一个 |

升级页走 `run_repository_switch` 的原因：旧仓库还不是 v7“就绪”状态，不能走
`with_ready_repository_typed`。但这个选择把“整仓备份”降级成了“仓库切换式”的
写租约，导致阻塞读、没有屏障、没有 owner lock、没有长任务种类。

### 3.2 锁的层次

一次写命令的固定顺序：

1. 跨作品屏障（`repository_lock::acquire_barrier`）：作品写共享，整仓操作独占。
2. 写入闸门（`gate`）：按 Shutdown > Foreground > Interactive > Background 排队。
3. 跨进程 owner lock：同进程引用计数共享，跨进程互斥。
4. 作品操作锁或仓库操作锁。
5. AppState 仓库租约：读命令共享，设置保存/仓库切换独占。

整仓备份（设置页）取 1 独占、3 owner lock、5 读租约；所以读命令可用，写命令在
第 1 层就被挡住。升级页备份没有 1 和 3，只拿 5 的写租约；所以本进程读被挡住，
另一个进程却仍可能写仓库。

### 3.3 当前按提交会发生什么

`commit` 走 `run_write_artwork` → `run_write_inner` → `acquire_barrier(Shared)`。
整仓备份持独占屏障时：

- 提交在屏障上最多等 `INTERACTIVE_WRITE_WAIT = 10 秒`
  （`src-tauri/src/app/command_runtime/coordinator.rs:31`）。
- 备份在 10 秒内结束，提交继续；否则返回 `repository_busy`，文案
  `仓库正在写入，请稍后重试`（`repository_lock.rs:53`）。
- 前端 `useHistoryController.commitBranch` 把它写进提交区的内联错误
  （`useHistoryController.ts:362-376`），没有弹窗。

所以现在是“按钮转 10 秒，然后可能成功、也可能内联报错”，行为取决于备份还剩多久。
这不是好的交互；应该在按下之前就知道不能写。

## 4. 瓶颈判定

### 4.1 复制：磁盘受限

- 6.9 GB / 12 秒 = 575 MB/s。
- 源和目标在同一块物理盘（F/G 同在 Disk 2），读 + 写合计约 1.15 GB/s。
- 每个文件 `sync_all()`，大量小文件会进一步压低吞吐。
- 并行复制不会提高同盘读写上限，反而增加寻道与 fsync 竞争。

### 4.2 校验：CPU 受限

- 历史块文件物理总量 5.22 GB；逻辑内容 45.42 GB（压缩比约 8.7 倍）。
- 校验 36 秒：物理读约 145 MB/s，逻辑解压 + 哈希约 1.26 GB/s。
- 磁盘顺序读实测约 1.5 GB/s（G 盘 1 GB 文件 0.73 秒）；SHA-256 实测约
  870 MB/s（2.27 GB 文件 2.61 秒）。
- 物理读远低于磁盘上限，说明时间花在解压、逐块哈希、SQLite 与逐节点调度上。

### 4.3 按作品并行的收益

| 作品 | 节点 | 逻辑字节 | 占比 |
| --- | --- | --- | --- |
| `74ae4bc3…` | 30 | 31.27 GB | 68.8% |
| `77bd3ddb…` | 12 | 12.88 GB | 28.3% |
| `d32fa554…` | 11 | 1.21 GB | 2.7% |
| `1e82c850…` | 5 | 0.07 GB | 0.15% |

按作品并行时，墙钟时间由最大的作品决定：31.27 GB / 1.26 GB/s ≈ 25 秒，对比
当前 36 秒，理论上限约 1.4 倍；总备份 48 秒 → 约 38 秒。收益有限，复杂度不低。
如果以后确实要继续优化校验，应优先在最大作品内部按独立链或块并行，而不是只按
作品分；这需要重新设计 `walk_chain` 的共享前缀与 SQLite 写入并发，属于独立批次。

**结论：P0 不做按作品并行。先把 v6 的 4 倍重复去掉，收益远大于并行。**

### 4.4 复核方法

如果要对上面的判定做一次现场复核，不需要改代码：

1. 在设置页开始一次整仓备份。
2. 用资源监视器的“磁盘”页看 `Lilith Artworks` 进程的读取字节/秒，用“CPU”页看
   该进程的 CPU 占用；或采样 `Win32_PerfFormattedData_PerfProc_Process` 与
   `Win32_PerfFormattedData_PerfDisk_PhysicalDisk`。
3. 判定：
   - 校验阶段进程 CPU 接近一个逻辑核（约 6%–10% 总占用）且磁盘读低于
     300 MB/s → CPU 受限；
   - 磁盘读接近 1.5 GB/s、磁盘队列长度持续大于 1、CPU 不高 → 磁盘受限；
   - 两者都高 → 混合受限，优先看逻辑字节/秒与物理字节/秒的比值。
4. 记录复制、校验、清单三个阶段的起止时间与逻辑字节数，和本文的 12 秒 / 36 秒
   对照；如果差异很大，先检查磁盘缓存、Defender 扫描与目标盘状态。

## 5. P0 计划

P0 分四批，按顺序执行；每批独立可验证，不混入备份格式变更。

### P0-A 备份核心修正（小）

**改动**

1. v6 清单按作品过滤：
   - `artwork_verification_inventory` 增加 `artwork_id` 条件；v7 仍按作品库自然隔离。
   - 最小改法：在现有 SQL 的 `ORDER BY` 前加 `WHERE node.artwork_id = ?1`，参数传
     `handle.artwork_id()`；v7 的作品库里只有本作品节点，条件冗余但无害。
   - 或在 `scrub_history` 的 v6 分支使用专用查询，避免影响 v7 热路径。
2. 备份排除 `temp/`：
   - `collect_files` 跳过仓库根 `temp/` 与 `artworks/<id>/temp/`。
   - 至少排除 `.tmp*` 与 `authenticity-preview-*`；`temp/` 是暂存区，不属于灾备数据。
3. 发布重试：
   - `fs::rename` 在 Windows `PermissionDenied` / raw OS error 5、32 时重试 3–5 次，
     200–500 ms 退避；最终失败保留 staging 并报出 staging/final 路径。
   - 日志记录 `staging=…, final=…, attempt=…, error=…`，便于下次定位。
4. 备份入口记录目标路径：
   - `create_repository_backup` 开始处记录 `root` 与 `destination_parent`（诊断日志，
     不写用户可见文案）。

**验收**

- v6 夹具：2 个作品共享同一批节点，`scrub_history` 每个节点只校验一次；
  `historyNodes` 等于实际节点数，不是“作品数 × 节点数”。
- 清单中不出现 `temp/`、`*.tmp`、`authenticity-preview-*`。
- 重试单测：注入前 N 次 `PermissionDenied`，第 N+1 次成功；超过上限时 staging 保留。
- 升级页备份在 v6 仓库上的校验时间从约 145 秒降到约 36 秒。

### P0-B 升级页备份入口（中）

**目标**：升级页备份与设置页备份使用同一套锁、任务、进度与取消语义，不再用
`run_repository_switch` 的写租约。

**后端**

1. 新增显式仓库的前台长任务入口，例如
   `run_foreground_task_on(root, branch_id, artwork_id, TaskKind, operation)`：
   - 对显式 `root` 取独占屏障；
   - 对显式 `root` 取跨进程 owner lock；
   - 注册 `RepositoryBackup` 长任务，进度与取消进 `BackupRuntimeStatus`；
   - 直接用 `RepositorySession::new(root)` 执行，不经过 `with_ready_repository_typed`
     的 v7 就绪检查，也不拿 AppState 写租约。
2. `usecases::startup::backup_repository` 改走这个入口。
3. 保持 `record_repository_backup_run` 行为不变；v6 仓库也能写备份记录。

**前端**

1. `StartupPhase` 增加 `backingUp`。
2. `backupRepository`：
   - 设置 `phase = "backingUp"`，初始化进度；
   - 订阅 `maintenance` 域的 `operationProgress` / `operationFinished`；
   - 同时轮询 `getBackupRuntimeStatus` 作为兜底；
   - 记录本次 `operationId`，取消时定向取消。
3. `StartupScreen`：
   - `backingUp` 时显示进度面板（阶段、百分比、不确定进度）；
   - 只显示“取消备份”；升级、更换位置、退出全部置灰；
   - 取消后等待任务收尾，清理 staging，再回到 `state`；
   - 备份完成后显示报告，回到 `state`。
4. 退出：
   - 备份中禁用“退出”；如果必须提供退出，先取消并等待清理，超时才强退。

**验收**

- 旧版本仓库（v6）点击备份：进度可见，可取消；升级/更换/退出不可点。
- 取消后 5 秒内回到可操作状态，`F:\temp` 无残留 staging。
- 备份期间本进程读命令不再等 152 秒；日志无 `repository read lease waited` 长等待。
- 第二个进程探测仓库时返回 `repository_busy`（owner lock 生效）。

### P0-C 统一写状态与 UI 置灰（中大）

**目标**：整仓写操作持独占屏障时，UI 自动进入只读状态；所有写入口从同一个状态
派生 `disabled`，不再逐个按钮判断。

**后端**

1. `repository_lock` 暴露屏障快照：
   `BarrierStatus { mode: Idle | Shared | Exclusive, readers, writer, waiting_writers }`。
2. 给独占屏障加用途元数据：
   ```rust
   struct BarrierPurpose {
       kind: BarrierKind, // RepositoryBackup / RepositoryScan / PermanentDelete /
                          // RepositorySwitch / Upgrade / Other
       operation_id: Option<String>,
       label: String,
       artwork_id: Option<String>,
       cancellable: bool,
       started_ms: i64,
   }
   ```
   - 新增 `acquire_barrier_labeled(root, mode, wait, cancel, purpose)`；
   - `BarrierGuard::drop` 清空用途；
   - 旧的 `acquire_barrier` 保留，内部调用传 `BarrierPurpose::other()`，逐步标注
     用户可见入口。
3. 新增命令 `get_repository_write_state`，返回：
   ```json
   {
     "mode": "idle | shared | exclusive",
     "exclusive": {
       "kind": "repositoryBackup",
       "operationId": "…",
       "label": "正在校验备份历史链",
       "artworkId": null,
       "cancellable": true,
       "startedMs": 0
     },
     "waitingWriters": 0
   }
   ```
4. 新增 `AppEventKind::RepositoryWriteStateChanged`：
   - 在独占屏障取得/释放时发送完整快照；
   - 事件沿用现有仓库 key 过滤；
   - 前端断线时用命令轮询兜底（3 秒，仅在需要时开启）。

**前端**

1. 新增 `RepositoryWriteStateProvider`（App 根节点）：
   - 订阅事件，维护 `state`；
   - 暴露 `refresh()`。
2. 新增 `useRepositoryWriteState()`：
   - `mode`、`purpose`、`blockedReason`；
   - `canWrite({ artworkId? })`：
     - `exclusive` → 所有写为 false；
     - `shared` → 默认 true；若某个作品级长任务正持该作品，则该作品为 false；
     - 读操作始终 true。
3. 新增 `useWriteGuard({ artworkId, action })`，返回 `{ disabled, title }`；
   按钮、菜单项、快捷键统一用它。
4. 新增 `RepositoryWriteBanner`：
   - 仅在 `exclusive` 显示；
   - 文案：`整仓备份进行中 · 正在校验历史 42% · 写入已暂停`；
   - 可取消时显示“取消”；
   - 放在 AppShell 顶栏，设置弹窗关闭、切页都不消失。
5. 接入范围（按顺序）：
   - 历史：提交、创建/删除分支、恢复、精简、检查点、重新检查；
   - 认证：发布、取消发布、重建索引；
   - 素材板：保存、导入、导出；
   - 作品树：新建、重命名、移动、删除、清空回收站；
   - 设置：完整性扫描、垃圾扫描、整仓备份、磁盘扫描。
6. 只读操作不置灰：浏览、搜索、打开历史、查看节点信息、读取进度。

**可分三个子批**

- C1（后端）：屏障快照、`BarrierPurpose`、事件与命令；先用单测覆盖，不接 UI。
- C2（前端基础设施）：`RepositoryWriteStateProvider`、`useRepositoryWriteState`、
  `useWriteGuard`、`RepositoryWriteBanner`；用假状态做组件测试。
- C3（接入）：历史 → 认证 → 素材板 → 作品树 → 设置，逐页替换现有 `disabled`
  条件；每接一页补一条“备份中该页写入口置灰、读入口可用”的用例。

**行为矩阵**

| 场景 | 读 | 写 | UI |
| --- | --- | --- | --- |
| 整仓备份 | 允许 | 阻塞 | 全局横幅 + 所有写入口置灰 |
| 全库扫描 | 允许 | 阻塞 | 同上 |
| 永久删除 | 允许 | 阻塞 | 同上 |
| 仓库切换/升级 | 阻塞 | 阻塞 | 全屏/全局状态，启动页专用 |
| 单作品自动备份 | 允许 | 仅该作品阻塞 | 该作品写入口置灰，其它作品可用 |

**验收**

- 设置页备份进行中，历史页“提交”按钮立即置灰，悬停提示
  `整仓备份进行中，完成后可继续`；不再出现转 10 秒后内联报错。
- 关闭设置弹窗，全局横幅仍在，进度与取消仍可用。
- 备份结束后 1 秒内按钮恢复；读操作全程可用。
- 单作品自动备份时，只有该作品的写入口置灰；其它作品可正常提交。
- 后端单测：独占屏障取得/释放发送事件；`canWrite` 在 shared/exclusive 下的矩阵。

### P0-D 进度语义（小中）

**问题**：`walk_verification_inventory` 的 `total` 是当前作品的节点数，进度
`outcomes.len() / total` 每个作品重置，所以进度条会从 100% 跳回 0%。大量阶段
`total = 0` 又显示“准备中”，整体看起来像假进度。

**改动**

1. `scrub_history` 先汇总所有作品的节点数得到 `grand_total`，再逐作品传入
   `base`：
   - 回调改为 `progress(base + outcomes.len(), grand_total)`；
   - 汇总只做 `COUNT(*)`，不要把 inventory 全读两遍；也可以在第一遍读 inventory
     时缓存长度，第二遍直接复用。
   - 单作品校验仍保持自己的局部进度用于日志。
2. 备份进度改为全局单调：
   - 复制阶段：已复制字节 / 总字节；
   - 校验阶段：已校验节点 / 总节点；
   - 清单阶段：已生成 / 总文件；
   - 阶段切换只换标签，不重置百分比；不确定阶段显示独立的不确定条。
3. UI 增加阶段名与总量说明，例如
   `正在校验备份历史链 · 23 / 58 个节点`。

**验收**

- 设置页备份进度从 0 到 100 单调递增，不出现回退。
- v7 仓库的四个作品进度合计 58，不再出现 5/30/12 各自从 0 开始。
- 复制、校验、清单三个阶段的百分比连续；`total = 0` 的阶段显示“准备中”而非 0%。

## 6. P1 说明与取舍

P1 原清单把“缺陷修复”和“性能优化”混在了一起：统一入口、共享进度、单调进度
其实是 P0 缺陷的一部分；按作品并行、增量、分级、一致性模型才是优化。把两类东西
放在同一层，会让批次看起来很大，也会诱导先做收益低的优化。先把 P0 做完，再决定
是否值得继续优化。

| P1 项 | 解决什么 | 不做的后果 | 成本 | 结论 |
| --- | --- | --- | --- | --- |
| 统一备份包装层 | 升级页与设置页的锁、任务、进度语义一致 | 每次修备份要改两处；升级页继续阻塞读、无 owner lock | 中（一个显式 root 的前台入口 + 调用点） | **并入 P0-B**，不单独作为 P1 |
| 共享进度/取消组件 | 进度只在设置页，关闭即消失 | 用户无法判断备份状态 | 低（复用 `SettingsOperationProgress` + 一个 hook） | **并入 P0-C**，不单独作为 P1 |
| 全局单调进度 | 分母重置，进度跳变 | 看起来像假进度 | 低（base offset） | **并入 P0-D** |
| 按作品并行校验 | 利用多核缩短 36 秒校验 | 备份仍 36 秒 | 中高（线程池、进度合并、SQLite 写并发、共享前缀） | **暂不做**：CPU 受限，但最大作品占 69%，理论上限约 1.4 倍；总备份 48 → 约 38 秒，收益不抵复杂度 |
| 增量备份 | 减少重复复制 | 每次复制 6.9 GB / 12 秒 | 高（manifest diff、硬链接/CAS、GC、恢复兼容、跨版本校验） | **不做**：复制只占 12 秒，收益低；用户明确不需要 |
| 校验分级（Quick/Standard/Deep） | 缩短校验 | 仍 36 秒 | 中（语义与保证变化，需要重新定义“备份成功”） | **不做**：会削弱灾备可信度；保留 Deep 作为未来独立议题 |
| 允许备份期间写入的一致性模型 | 缩短全局锁 | 全局锁约 48 秒 | 高（按作品快照、root 冻结、恢复语义） | **不做**：先让锁可见、把时间压到约 40 秒；整仓同一时间点更简单可靠 |

**P1 的结论**：只保留“统一入口、共享进度、全局单调进度”三项，并且都并入 P0；
**P1 不再作为独立批次存在**。其余不做。按作品并行如果以后有明确需求，先做一次带
性能计数器的实测，再决定是否在最大作品内部并行，而不是直接上“按作品线程池”。

## 7. 统一写状态的设计细节

### 7.1 为什么需要独立状态

`BackupRuntimeStatus` 描述的是“有哪些任务在跑”，不是“现在能不能写”。自动备份
是作品级任务，不应该把整个 UI 置灰；整仓备份是全局独占，应该全部置灰。两者混在
一个 `busy` 布尔里会导致要么过度禁用，要么漏禁用。

屏障是写能力的唯一真相：只要有人持独占屏障，所有写都进不来。因此状态应该从
屏障派生，而不是从任务列表猜。

### 7.2 状态来源

- 独占屏障取得时登记 `BarrierPurpose`；
- `BarrierGuard::drop` 清空；
- 事件 `RepositoryWriteStateChanged` 推送快照；
- 前端 provider 维护 `mode` / `exclusive` / `waitingWriters`；
- 作品级任务用 `BackupRuntimeStatus.tasks` 的 `scope` 补充“哪个作品被锁”。

### 7.3 UI 组织

不要在 `HistoryControls`、`LibraryModule`、`PinBoard` 里各写一套 `disabled` 条件。
统一用：

```ts
const { disabled, title } = useWriteGuard({ artworkId, action: "commit" });
```

或者用共享的 `WriteActionButton` / `WriteActionMenuItem` 包一层。页面只负责把
`artworkId` 和动作名传进去，不关心当前是备份、扫描还是永久删除。

### 7.4 文案

- 全局横幅：`整仓备份进行中 · 正在校验历史 42% · 写入已暂停`
- 置灰按钮悬停：`整仓备份进行中，完成后可继续`
- 扫描：`仓库完整性检查进行中，写入已暂停`
- 永久删除：`正在永久删除作品，写入已暂停`
- 单作品自动备份：`该作品正在自动备份，稍后可继续`

不弹确认框，不要求用户先读一段说明；按钮直接不可用，横幅给出原因和进度。

## 8. 验收与验证

### 8.1 自动验证

- `cargo test`：v6 清单过滤、temp 排除、rename 重试、屏障状态事件、进度单调。
- `npx tsc --noEmit`、`npm test`：`useWriteGuard` 的 shared/exclusive 矩阵、
  `RepositoryWriteBanner` 的显示/隐藏、启动页 `backingUp` 状态。
- `cargo fmt --check`、`git diff --check`。

### 8.2 手工验证

1. 用 v6 夹具仓库（至少 2 个作品、共享节点）在升级页备份：
   - 进度可见、可取消；
   - 升级/更换/退出置灰；
   - 完成后报告的历史节点数等于实际节点数。
2. 设置页整仓备份：
   - 复制/校验/清单进度单调；
   - 历史页提交按钮立即置灰，悬停有提示；
   - 关闭设置后全局横幅仍在；
   - 备份结束后按钮恢复。
3. 单作品自动备份：
   - 该作品写入口置灰，其它作品可提交。
4. 取消与退出：
   - 取消后 staging 清理；
   - 备份中退出被阻止，或先取消再退出，无残留。

### 8.3 性能目标

- v6 升级页备份：校验从约 145 秒降到约 36 秒；复制约 24 秒，总耗时从约 170 秒
  降到约 60 秒（复制时间取决于当时的磁盘缓存与文件分布，不承诺固定值）。
- v7 设置页备份：总耗时不超过约 50 秒；进度不回退。
- 备份期间读命令不出现超过 1 秒的租约等待。

## 9. 风险与开放问题

| 风险 | 处理 |
| --- | --- |
| 启动页事件按当前仓库 key 过滤，候选路径的事件可能被丢弃 | 启动页显式轮询 `getBackupRuntimeStatus`，或把事件桥 key 切到候选路径；这与 `todo.md` 的“更换仓库后升级进度事件被丢弃”同源 |
| 给屏障加用途元数据会碰到所有 `acquire_barrier` 调用点 | 保留旧函数并默认 `Other`，只标注用户可见的整仓入口；逐步迁移，不一次改完 |
| 显式 root 的前台入口与维护租约/升级提交的锁序冲突 | 固定顺序：屏障 → 写入闸门 → owner lock → 任务；升级提交仍走维护租约，不复用备份入口 |
| rename 重试掩盖真实权限问题 | 只对 5/32 重试，最多 5 次；最终错误保留原始 os error 与路径；不重试 `AlreadyExists` |
| 置灰过度，连只读也禁用 | `canWrite` 只作用于写入口；读、搜索、切换视图、查看进度始终可用 |
| 取消备份后 staging 清理失败 | 保留 staging 并报路径；下次备份按 30 分钟宽限清扫；不静默删除 |
| 进度总量在备份过程中变化 | 复制总量在扫描后固定；校验总量在开始校验前汇总；清单总量在复制后固定；阶段内不改变分母 |

## 10. 不做什么

- 不新增备份格式版本，不改变 manifest 字段语义。
- 不做增量备份、硬链接、内容寻址存储。
- 不做按作品并行（本批次）。
- 不做校验分级，不降低“备份成功”的完整性保证。
- 不改变恢复流程与外部工作文件契约。
- 不把整仓备份拆成按作品备份包。
- 不为备份新增数据库表或 schema 迁移。

## 11. 实施顺序

1. P0-A：核心修正与测试（最小改动，先拿回 v6 的 4 倍时间）。
2. P0-D：进度语义（后端 base/total + 前端单调显示）。
3. P0-B：升级页入口与 UI（显式 root 长任务、进度、取消、禁用其它动作）。
4. P0-C：统一写状态与置灰（后端屏障状态 + 事件；前端 provider + guard + 横幅；
   按历史 → 认证 → 素材板 → 作品树 → 设置逐步接入）。

P0-C 是最大的一批，但它是“一次状态、全局派生”，不是逐按钮改造；如果时间有限，
先接历史提交/分支/恢复与设置页备份，其余页面按同一 hook 逐步补齐，不另写第二套
禁用逻辑。


## 12. 实施记录

已落地 P0-A 至 P0-D。后端按作品过滤历史清单、排除临时内容、对 Windows 发布占用重试并保留失败 staging；升级页备份改走显式仓库的统一前台长任务入口。统一写入拦截由共享运行任务状态派生，覆盖历史、认证、素材板、作品树和维护页。整仓进度使用统一的 0–1000 刻度。

自动验证通过 `cargo test --lib`、`cargo fmt --check`、`npx tsc --noEmit`、`npm test` 与 `git diff --check`。按仓库验证约定，升级页旧仓库备份、关闭设置后的全局横幅与退出时序等 GUI 人工验收由维护者执行。

审查后补充修正：历史链与发布文件使用各自的非重叠进度段，清单复核也逐文件报告进度；全仓任务通过运行态中的仓库维护屏障标记区分普通全局写入，并用 `repositoryMaintenanceChanged` v2 事件通知屏障进入与释放。前台长任务复用 `OperationStarted` 的 operationId，开始界面在收到该 ID 前禁用取消。多作品 v6 备份单测确认历史节点不重复计数且完整进度单调。GUI 验收仍未执行。
