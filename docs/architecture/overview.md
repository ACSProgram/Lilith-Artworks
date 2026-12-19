# 系统架构

Lilith Artworks 是本地优先的**平面美术个人项目**工作台，统一管理三件事：作品资源（Artwork 树与
素材板）、版本（可派生分支的增量历史）与发布（最终成品与 C2PA/TrustMark 认证）。四个领域模块
（Library、History/Backup、Authenticity、Pin-board）共享同一作品仓库，互不导入，由应用层编排。

## 层级

代码任务先读 `docs/architecture/ai-reading-guide.md`，按问题选择入口；不要默认通读整个仓库。各领域入口、仓储分文件与跨模块边界见该指南。

```text
src/app/                 应用启动、窗口、全局设置与跨模块工作区编排
src/modules/library/     Artwork 树、搜索和选择交互
src/modules/history/     分支历史图、提交、创建分支、恢复和裁剪
src/modules/authenticity 成品、C2PA/TrustMark 发布与识别
src/modules/pin-board    按 Artwork 的素材板画布、图片导入导出与画板回收站
src/shared/              无领域语义的 UI、Tauri 调用和格式化工具

src-tauri/src/app/                     配置、窗口和应用生命周期
src-tauri/src/app/command_runtime/     CommandContext、typed error、AppEvent v1 与 OperationCoordinator
src-tauri/src/cancel.rs               跨模块 CancelToken（命令运行时与 ChunkFile I/O 共用）
src-tauri/src/digest.rs               跨模块整文件 SHA-256 与首尾 64 KiB 采样（认证、备份、清理与模型校验共用）
src-tauri/src/error.rs                领域/用例 typed error：ErrorCode 唯一映射与 AppError
src-tauri/src/i18n/                   共享 i18n：Locale、UiKey、UiText、内嵌文案表、语言解析与生成的 keys.rs
src-tauri/src/app/usecases/            GUI 与 headless 共享的业务入口
src-tauri/src/app/workflows.rs         跨领域 Tauri 命令适配器
src-tauri/src/app/command_registry.rs  全部 Tauri 命令的注册表（按领域分组）
src-tauri/src/storage.rs               SQLite 连接配置、仓库/作品库路径、作品库句柄、ID、时间与基础校验，不含领域流程
src-tauri/src/platform/                跨平台差异唯一入口：路径表示、文件管理器、剪贴板与进程信息（规范见 docs/guides/platform.md）
src-tauri/src/library/mod.rs           作品树 Tauri 命令边界
src-tauri/src/library/schema/         仓库格式与建表（`mod.rs`）、v7 双库建表与表归属（`v7.rs`）、迁移（`migrate.rs`）、校验（`validate.rs`）、拆库迁移（`probe.rs` 只读探测、`source.rs` 旧库工作副本、`split.rs` v6 → v7 搬运与投影初建）
src-tauri/src/library/upgrade/        升级执行器：维护租约协作、暂存状态、源/载荷指纹、提交、回退、自检与启动残留清理
src-tauri/src/platform/file.rs        原子替换（带备份）与卷可用空间；升级提交点的平台能力
src-tauri/src/projection.rs           根库投影 outbox 的幂等应用与重放（`branch_index` / `certification_index`）
src-tauri/src/library/repository/     仓库定位（`discovery.rs`）、作品树（`tree.rs`）、回收站（`trash.rs`）
src-tauri/src/history/repository/     分支读写（`branches.rs`）、提交/链/检查点/精简（`graph.rs`）、存储元数据与缩略图（`storage.rs`）
src-tauri/src/history/                 分支、历史节点、创建分支、裁剪和历史图契约
src-tauri/src/backup/                  ChunkFile、增量提交、恢复、整仓灾备与调度
src-tauri/src/format/                  `.clip`/`.psd` 容器探测与结构单元定位（分块与缩略图共用）
src-tauri/src/preview/                 历史节点派生缩略图：按来源文件格式抽取，失败只跳过预览
src-tauri/src/authenticity/             C2PA、TrustMark、成品锁和认证记录
src-tauri/src/pin_board/               素材板持久化、笔迹几何契约、DDS/BC7 处理与纹理缓存
src-tauri/src/contracts/               中立契约：引用清单与灾备完整性 provider
src-tauri/src/cleanup.rs                 文件清理账本：批量 anti-join、垃圾文件扫描与确认清理、根库清理标记
src-tauri/resources/                    应用图标与随包分发的 TrustMark 模型
```

前端业务模块不能直接互相导入。`App` 向 Library 注入 Artwork 工作区渲染与文件清理重试，负责把认证记录转换为作品树导航目标；`ArtworkWorkspace` 在应用层组合历史、素材板和认证视图，并直接挂载 `PublicationView` 或 `IdentificationView`。History 的 `api.ts` 由 `useHistoryController.ts` 与 `useArtworkSummary.ts`（工作区摘要，历史页挂载前就要读标题与分支）消费，Library 由 `useLibraryController.ts` 独占，Pin-board 主要由 `usePinBoardController.ts` / `usePinBoardTransfers.ts` 消费，另有窗口全屏、导出目录选择与渲染器纹理读写几条不经 controller 的无状态路径直接经 `api.ts` 调用；Authenticity 的 `api.ts` 只由 `usePublicationController.ts` 与 `useIdentificationController.ts` 消费，质量预览与签名发布的活动任务与取消状态机在 `useAuthenticityOperation.ts`。素材板控制器负责画板列表、选择、生命周期结算与保存状态，导入/导出/文字/笔迹队列的 busy、进度与取消样板在 `usePinBoardTransfers.ts`；`PinBoardRenderer` 只处理画板装载、GPU 绘制与指针/文字编辑交互，快照、撤销栈、笔迹缓冲与
纹理淘汰顺序分别是 `pin-board/boardSnapshot.ts`、`historyStack.ts`、`strokeLayer.ts`、
`textureEviction.ts` 里的纯模块；切换画板/作品时渲染器同步交出「待结算快照」，由模块级后台队列（`pin-board/pendingSettle.ts`）串行写回，切换因此不等待仓库写入。各模块 controller 的请求代次统一来自 `src/shared/useRequestEpoch.ts`，History、Library 与 Authenticity 的 busy/finally 与错误上报来自 `useAsyncOperation.ts`；素材板的传输忙碌由传输流程自己持有（同一时刻只允许一次导入或导出），不复用按计数合并的 busy。页面组件只保留视图选择、弹窗和局部交互状态。工作区只接收领域 DTO、保存共享分支并发出刷新版本信号。跨领域清理结果使用 `src/shared/fileCleanup.ts` DTO，共享运行状态（应用层与历史模块读同一条命令）使用 `src/shared/backupRuntime.ts` DTO。所有文件系统、数据库和模型操作都在 Rust 中完成。

Rust 的 Tauri 命令是薄适配器：解析 DTO、检查文件选择器授权、装配 `CommandContext`，然后调用 `app/usecases/` 中 GUI 与 headless 共享的业务入口。所有仓库入口都经 `OperationCoordinator` 统一取锁、取消、进度、耗时日志与事件；需要组合 checkpoint、调度唤醒、清理队列或发布流程的跨领域用例写在 `app/usecases/` 里，`app/workflows.rs` 只保留这些命令的 Tauri 适配函数。`pin_board` 命令直接在 `app/command_registry.rs` 注册，写命令走 `run_repository_write`（仓库 lease + 仓库操作锁，不取共享 `BackupState` 运行锁），浏览走共享读租约。前端命令名和 DTO 不因内部所有权变化而改变。

跨模块旁路统一走中立契约层 `src-tauri/src/contracts/`：各领域用 `ReferenceInventory` 报告受管理文件、用 `RepositoryIntegrityProvider` 提供灾备副本的领域校验，应用层在 `app/contracts.rs` 注册实现。cleanup 因此不再导入画板路径常量，灾备核心也不再直接导入 Library/Authenticity；画板的 kind 分派在契约上扩展，不需要把领域模块互相接上。

开发/验证期另有一个**无界面命令行入口**（`--headless`，由 `headless` feature 门控、**不进发布产物**）：它与 Tauri 命令层并列，是同一批领域函数的另一个适配器，只做参数解析、锁与状态装配、领域调用，不含业务判断。它只供发布前的压力测试以**独立进程**调用真实可执行文件，不创建窗口、不建托盘、不加载 webview、不经过 IPC，因此发布版的产品行为零变化。定位、运行方式与覆盖矩阵见 `docs/guides/validation.md` 的「压力测试」小节，面向使用者的结论见 `docs/user/stress-test-report.md`。

## 前端共享控件

`src/shared/` 是无领域语义的 UI 与工具层，跨模块复用的确认交互也归它所有：模块里不要再写第二套。

- `ConfirmDialog.tsx`：应用内唯一的确认弹窗（原生 `window.confirm` 在 Tauri webview 中不可靠）。
  `ConfirmView.danger` 决定红色危险样式；`emphasis` 是最危险的一档，在 danger 基础上进一步加强
  警示；`slideToConfirm` 把页脚主操作换成下面的滑动控件。任何模块都不要再手写 `.dialog-backdrop`
  加 `role="alertdialog"` 的弹窗标记。
  操作运行期间（`busy`）的取消语义由调用方决定：只有底层真的有可中断点时才传
  `onCancelOperation`，此时页脚取消按钮变成「取消操作」，并且**禁止关窗**（背景点击与头部关闭
  按钮一并失效，运行期间只剩这一个出口）；不传时保持原语义，取消按钮就是「关闭弹窗」。
  因此**不可中断的操作不要把弹窗留在运行态**：确认后立即关窗，而不是给出一个点了不生效的取消
  入口。发布页的「取消发布并删除本地数据」与「删除发布记录」按此处理（一步到位的短操作，底层
  没有取消检查点）；历史页的确认弹窗都传 `onCancelOperation`，见
  `docs/modules/history-and-backup.md` 的「历史操作」。
- `SlideToConfirm.tsx`：滑动确认控件，只给最危险、不可逆的操作用。必须在轨迹上把滑块拖到底
  （键盘按 `→` 逐步推进）才触发；单击或半途松手都会回弹，因此不存在「在同一个位置连点两次」
  的误确认路径，也不需要用户多读一段文案。接入方式是在 `ConfirmView` 上置 `slideToConfirm: true`，
  轨迹文案仍取 `action`。
- `ui/ContextMenu.tsx`、`ui/Modal.tsx`、`ui/PromptDialog.tsx`：跨模块复用的右键菜单、模态框与
  单行文本输入。`ContextMenu` 独占关闭监听（外部点击、Escape、滚动、窗口缩放）并按测量尺寸收敛
  在视口内，模块不要另写一套；三者样式统一在 `src/styles/index.css`。
- `slideToConfirmTesting.ts`：驱动滑动控件的测试助手。jsdom 不实现 `PointerEvent`，它用带坐标的
  `MouseEvent` 触发 `pointer*`，行程取控件导出量不到布局时的回退值。`*_test` 里的弹窗测试统一从
  这里取，不要再各写一份拖拽序列。
- `format.ts` / `fileCleanup.ts` / `menuPlacement.ts`、`useMenuPlacement.ts`：格式化、跨领域清理
  DTO 与浮层定位。

**规则**：不可逆删除的最后一道确认用滑动控件（`danger` + `emphasis` + `slideToConfirm`），可恢复
或可撤销的操作沿用点击确认。当前采用滑动的有：库回收站的「永久删除」与「清空回收站」、素材板
「永久删除画板」与「清空回收站」、历史「删除分支」/「删除节点与后续历史」/「重置作品历史」、
「删除节点」中选中含主动提交或已改名节点的第二道确认、发布「取消发布并删除本地数据」与「删除
发布记录」、空间页库外条目的「确认删除…」与「确认清理…」。同一次流程需要两道确认时，第一道
仍是点击确认。

共享控件样式写在 `src/styles/index.css`（基础控件），模块样式留在各自的 `src/styles/<module>.css`。
`ConfirmDialog` 的 danger / emphasis 两档警示样式都在 `index.css` 里，各模块共用同一套，不要再按
模块作用域重写一遍。

**错误边界**：`src/app/ErrorBoundary.tsx` 是全项目唯一的 class 组件，React 没有函数式等价物。
兜底 UI 在 `ErrorFallback.tsx`，分根兜底（铺满窗口）与区块兜底（只占出错区域）两种。挂载四处：
`App` 最外层（**所有 provider 之外**，因为三个 context hook 都在 provider 缺失时抛错，边界放在
里面就兜不住）、`App` 注入的 Artwork 工作区、`ArtworkWorkspace` 里三个标签页共用的视图层，以及
素材板窗格内部。素材板单独一层是因为它是唯一跨视图常驻、持有 GPU 设备与编辑会话的模块，历史页
崩掉不能把它一起卸载；视图层则让某个标签页崩掉时标签栏与素材板仍然可用。区块兜底必须留在它替换
的那块区域里（素材板那层因此放在定位窗格**内部**），否则会落进常规流、被占满高度的当前页挤出
可视区。根兜底的窗口按钮与标题栏共用 `WindowControls.tsx`，两处标记不会各自跑偏。边界只接
渲染、构造与生命周期里的同步异常；事件回调、Promise 拒绝和 effect 的异步失败仍由 `notify` 与
`shared/diagnostics.ts` 的全局捕获负责，不要在边界里重复处理。三条硬约定：捕获后必须写
`[boundary]` 日志（含消息、出错组件与堆栈）并给出可见出口，缺一不可；根兜底要自带可拖拽顶条与
窗口按钮——窗口是无边框的，真正的标题栏在 `AppShell` 里会随组件树一起卸载；「重试」只重挂失败的
子树，整页重载会丢掉只在内存里的素材板待结算队列，所以重载只能作为次选。`resetKeys` 变化时边界
自动复挂，切换作品或标签页不需要用户点重试。

**上下文模块**：`appRuntimeContext.ts`、`noticeContext.ts`、`runtimeProgressContext.ts` 各自只放
context 与消费 hook，Provider 组件留在单独文件。context 与 Provider 同文件时，开发模式保存文件会
热更新该模块、生成一个新的 context 对象，仍持有旧 `useContext` 的消费者读到 `null` 后抛错，整棵
React 树随之卸载（素材板渲染器曾因此被卸载）。新增 context 时按同样方式拆分。

## 应用生命周期

主窗口使用无原生装饰的 48px 应用顶栏，窗口拖动、最小化、最大化/还原与关闭通过受限的 Tauri window capability 调用。应用启用 Tauri single-instance 插件；再次启动时只聚焦并恢复现有主窗口，不创建第二个窗口。关闭按钮仍触发 Rust `CloseRequested`，默认只隐藏到系统托盘；托盘左键或托盘菜单「显示窗口」恢复窗口；菜单里的「自动备份」用勾选表达自动备份是否正在运行（语义见 `docs/modules/history-and-backup.md`），与「退出」之间隔一条分隔线，只有托盘「退出」或关闭到托盘设置被禁用时才结束进程。窗口隐藏期间备份调度器继续运行。真正退出分两段：原生端保存窗口状态后向 webview 发送 `app_shutdown_requested` 并启动 15 秒兜底强退计时器；webview 收到事件后结算素材板（保存并截断步骤历史，`preparePinBoardRuntimeChange`），无论成败都调用 `confirm_app_shutdown` 确认。原生端确认后设置不可逆的 `shutting_down` 状态、请求取消活动操作、停止并等待调度线程，最后等待共享操作锁释放再调用 `app.exit`；排队任务在拿到锁后只返回取消错误，活动任务完成临时文件和事务清理前不会退出。webview 未能在时限内确认（挂起或崩溃）时由兜底计时器强制退出，保证窗口始终可以关闭。两条退出路径最终都会走到 `RunEvent::Exit`，本次运行的拖放暂存目录在那里删除（见 `docs/modules/authenticity.md`）。关闭链路的异常接入结构化诊断：前端记录结算结果、耗时与超过 5 秒仍未完成的 `[watchdog]` 告警；原生端记录 15 秒确认超时，以及确认后等待活动操作或仓库操作锁超过阈值时的 `[watchdog]` 记录。这些记录只补充证据，不改变既有的等待与兜底语义。

启动路由在 `AppShell` 的 `startup.ready` 之前：先读设置并只读探测仓库，未就绪时只渲染
`StartupScreen`（主窗口内视图，不挂载作品库，顶栏也不提供设置入口）。开始界面承担首次配置、
选择/新建/更换仓库、旧版本升级确认、进度、失败决策与首次打开自检；只有「有地址 + 可读 +
v7 + 无待处理升级」才挂主界面，且仓库状态要刷新到同一次探测后才挂载，避免切换仓库时沿用
上一个仓库的路径与选择。新建仓库直接建 v7，旧版本必须显式升级，GUI 不再经由设置保存静默
迁移旧库。开始界面的「退出/不升级」经 `quit_application` 真正结束进程，不进入「关闭窗口即
隐藏到托盘」的路径。headless 仍按 v6 判断仓库版本（接受 v6 与 v7，v1–v5 返回「需要升级」），
显式升级入口是 `upgrade-repository`。

WebView 级别的整页刷新快捷键（F5 / `Ctrl+R`）由 `src/app/webviewShortcuts.ts` 在应用层拦截，且只取消默认行为、不停止事件传播，使素材板“锁定画板”等模块快捷键仍能复用同一组合键（与 Lilith Client 的实现一致）。

前端运行时在根错误边界内由 `NoticeCenter` 包住 `AppRuntimeProvider`：`AppRuntimeProvider` 装配
`useSettingsController`、`useRepositoryMaintenance` 与 `RuntimeProgressProvider`，并注册
退出结算监听；`AppShell` 渲染 `SettingsDialog` 与工作区。`App` 只负责提供者装配、工作区路由与
两条 webview 快捷键拦截，不再持有设置、维护进度、提示或关闭结算状态。统一提示通道按语义分档：
成功为绿色、警告为黄色、错误为红色、取消与中性信息为灰色，调用方通过 `notify(message, tone)`
标明语气，省略语气时按错误处理。

设置由应用层聚合仓库与历史公开能力，弹窗按左侧导航分页：通用（外观、应用行为、关于与法律）、仓储（只读展示当前仓库位置与「更换仓库…」入口、仓库完整性扫描、并发档位与存储格式）、空间（只读仓储空间仪表盘与文件清理队列/垃圾文件扫描）、备份（自动备份调度与默认检查方式、空闲完整性检查开关与待校验计数、创建备份与最近一次备份结果）、素材板（缓存等级、阵列间距、自动保存与退出保存开关、锁定与全屏快捷键）、调试（详细日志、日志文件夹）。仓储页的「并发档位」是仓库级长任务资源开关（低 1 / 中 2 / 高 4 个并发），与素材板「纹理缓存等级」是两个独立维度；它只调整 `TaskBudget` 的资源用量，不改数据格式与校验口径。每页为单列纵向布局（不再沿用 Client 的两列紧凑排版），片段间距统一。弹窗使用固定头部与底部操作区，中间内容独立滚动，保存与取消不会随内容滚出视口。`SettingsDialog.tsx` 只保留外壳、导航与跨页确认弹窗，六页分别位于 `src/app/settings/`，只接收当前草稿、快照与维护接口，不各自读取 controller。后端对应拆分为 `src-tauri/src/app/settings/`：`model` 管设置文件与校验、`service` 管原子写入与 revision/CAS、`state` 管运行态与仓库租约、`window` 管窗口几何、`commands` 管命令与仓库准备。

仓储空间仪表盘由三个只读命令提供：`get_repository_storage_overview` 从 SQLite 聚合数据库记录口径（snapshot 文件、`history_edges` 增量、最终成品与认证输出），走共享读租约、不取运行锁；`scan_repository_storage_disk` 按需遍历仓库目录，给出磁盘实际口径，取前台运行锁与仓库操作锁并支持统一取消；`scan_external_artwork_storage` 按需统计外置作品的受管占用（逐作品遍历六个受管条目，离线盘只回报不可达），同样取前台运行锁。记录口径按位置分库内/库外两栏（各自合计与分类自洽，页面不相加），磁盘口径只统计仓库目录，外置作品与外部认证导出路径都不计入——外置作品在页面上单独一栏，显示记录口径、可达性与按需统计的受管占用。详细口径见 `docs/modules/history-and-backup.md` 的「仓储空间状态」与 `docs/modules/library.md` 的「外置作品与作品根」。

设置文件带 `version` 字段，读取时低于当前版本会走追加式迁移并写回；当前 v2 把仍是旧默认值的素材板锁定键位 `CommandOrControl+Shift+K` 升级为 `CommandOrControl+R`，用户自定义过的其他键位保持不变。设置快照附带当前参与自动调度的不同工作文件数，仓库未配置或不可读取时为空，且不阻断设置读取。

设置文件另有独立的单调 `revision` 计数（与 schema、ChunkFile 格式和发布版本号无关）：每次成功写入 +1。设置页保存、托盘「自动备份」勾选项和窗口几何捕获统一走 `SettingsService`；设置页携带读取时的 revision 做 CAS，陈旧 revision 返回 `settings_conflict` 而不是静默覆盖，托盘/窗口补丁在同一写锁内基于当前快照原子写入。前端在冲突后重新读取设置与仓库状态并保持弹窗打开，由用户确认后再保存。

窗口几何在退出时由原生端捕获写回 `settings.json`，捕获只在窗口处于正常状态时进行：最小化时 `GetWindowRect` 返回的是任务栏图标矩形（实测约 237×39、坐标 -32000），最大化时是铺满屏幕的矩形，二者都不是用户摆放的几何，写进去会让下次启动的尺寸校验失败。尺寸必须落在主窗口允许范围（与 `tauri.conf.json` 的 `minWidth`/`minHeight` 一致的 760×560 起、16384 以内）才被采信，坐标还必须与当前某块显示器重叠出足以看见窗口的范围。加载时对越界字段就地修正（窗口尺寸夹紧到允许范围）而不整份回落默认，避免单字段异常连带清空仓库路径与其它偏好；恢复位置时若保存的坐标已不落在任何当前显示器上则改为居中，避免窗口开到已断开的显示器上而看起来像没有启动。

设置保存使用共享运行锁：路径未改变时只验证现有数据库，缺失时拒绝静默重建；随后才原子替换 `settings.json`、唤醒调度器并刷新托盘菜单。路径变化的建库分支仍保留在 `save_app_settings` 里，供无头入口与测试使用；GUI 的仓库位置不再由设置页修改，更换仓库走开始界面：在探测新目录前先结算素材板（`preparePinBoardRuntimeChange`，失败即中止切换并保留旧仓库），工作区随后以新的仓库路径重建，因此克隆仓库即使包含相同实体 UUID 也不会复用旧选择或请求状态。所有仓库命令还持有 `AppState` 的仓库 lease，设置切换必须等待活动 lease 结束。

## 命令执行底座

`app/command_runtime/` 是 GUI、headless 与未来维护入口共用的执行底座：

- `OperationCoordinator` 提供 `run_read`、`run_write` / `run_write_artwork`、
  `run_foreground` / `run_foreground_task`，以及素材板专用的
  `run_repository_write` / `run_repository_write_artwork` /
  `run_repository_write_shutdown` 与设置保存专用的 `run_repository_switch`。固定锁序为
  「**跨作品屏障**（作品操作共享、跨作品操作独占）→ **进程内写入闸门**（按作品作用域，
  排队）→ 跨进程仓库 owner lock（零等待，进程内引用计数共享）→ **长任务池配额**
  （按并发档位）→ 共享运行锁 / 作品操作锁 → 仓库 lease → 仓库操作锁 → SQLite 事务」；
  只读入口只取共享 lease，不取 owner lock。`run_repository_write` 保持素材板既有语义，
  不取共享运行锁；退出结算走 `run_repository_write_shutdown`。`run_foreground_read` 供
  纯只读的画板 DDS 检查等长任务使用：它取得前台运行锁与仓库操作锁保证扫描期间本进程
  不写入，但只**探测** owner lock，不持有它，避免只读长任务变成跨进程写者。全库完整性
  扫描会刷新节点级校验状态，因此改走前台写入口（持 owner lock）而不是只读入口。
- **进程内写入闸门按作用域区分**：闸门键是「仓库根 + 可选作品 ID」。作品级写命令
  （历史、发布、素材板）使用作品闸门，同一作品串行、不同作品可并行；全仓/跨作品写
  （作品树、清理队列、设置切换）使用全仓闸门。跨作品屏障与闸门分开表达正确性边界：
  普通作品操作取屏障共享，整仓备份、垃圾扫描、永久删除、全库扫描与升级取屏障独占。
  调度器后台任务走同一套顺序：先取屏障（自动备份取共享，候选扫描与空闲校验取独占），
  再按作品取闸门，因此与前台同作品命令串行、与其它作品并行，且不会插进跨作品操作里。
- **跨进程 owner lock 改为进程内引用计数共享**：同一进程的第一个写者取得内核锁并写入
  owner 元数据，后续同进程写者共享同一个 SQLite 锁，最后一个写者释放。这样不同作品的
  写可以在同一进程内并行，而另一个进程仍立即以 `repository_busy` 拒绝。owner 元数据
  增加 `shared` 标记与「(+shared)」操作说明；锁的存活仍只认内核锁。
- **作品级锁**：外置作品的载荷在仓库之外，仓库 owner lock 覆盖不到“两个仓库同时打开同一作品”。
  作品作用域写命令在取得仓库 owner lock 后，再按物理作品根取一次跨进程锁
  （`.lilith-artwork-lock.sqlite3`），两者挂在同一个守卫上，释放时先作品锁、后仓库锁；库内
  作品不取。锁只在
  写操作期间持有，存活只认 `BEGIN IMMEDIATE`，进程退出自动释放，元数据侧车仅用于诊断。
  同一进程内，同一仓库对同一作品根按引用计数共享一把锁；不同仓库仍各自去争同一个锁文件。
  不同作品可并行；作品根不可达时不建锁文件、直接按离线返回——读不到（权限）另按读取失败
  回报，不冒充离线。
- **有界长任务池与并发档位**：`settings.concurrencyLevel`（`low` / `medium` / `high`，
  默认 `medium`）决定长任务并发上限 1 / 2 / 4；每个作品同一时刻最多一个活动长任务。
  长任务按任务种类登记（`app/scheduling.rs` 的 `TaskKind`），整仓维护种类由
  `TaskKind::is_repository_maintenance` 单一定义；前台命令优先取配额，同优先级
  按 FIFO；交互任务不占长任务配额。`TaskBudget` 同时给出 outbox 重放批量（100 / 200 /
  500 行）、空闲校验每批节点数与时间预算（4 / 8 / 16 个，15 / 30 / 60 秒）与整仓备份
  复制缓冲（128 KiB / 256 KiB / 1 MiB）。档位只调资源用量，不改数据格式或校验口径。
- **运行状态改为任务列表**：`BackupRuntimeStatus` 在原有单槽字段之外增加 `tasks`、
  `activeCount` 与 `queueLength`；每条任务带 `operationId`、作用域、作品 ID、任务种类、
  档位、进度与开始时间。取消按 `operationId` 定向；`cancel_backup_operation` 接收可选
  id，只有退出流程仍取消全部。历史页只认当前作品的任务，设置页只认全仓维护/清理任务；
  快照里还没有本作品任务时不发取消命令，空值那条路只属于退出流程。其它作品的后台任务
  不再锁住当前页的写入口。
- **升级维护租约**是 owner 锁库里的第二种状态：`maintenance` 记录 pid、角色、批次 ID 与
  心跳。它拒绝其它进程**打开**仓库，而不只是拒绝写；GUI 的仓库就绪检查、headless 预检与 owner
  lock 都在打开/写入前检查它。心跳每 5 秒刷新，超过 30 秒无心跳视为上次升级已中断，必须显式接管；
  心跳间隔按单调时钟计量，墙钟前跳或进程挂起不会让真实经过时间失真。租约记录被其它批次覆盖后，
  原端在下一个破坏性步骤检查点主动中止。
  升级执行器之外没有任何路径写这条记录。开始界面通过 `run_startup_upgrade` 使用它；
  headless 的 `upgrade-repository` 走同一执行器。开始界面探测到过期租约时要求用户显式清除
  （`clear_stale_startup_maintenance`）或接管后重试。
- **租约补检落在切换入口**：`run_repository_switch` 带一个模式参数。换仓库时维护租约由目标仓库的
  owner lock 检查；`LiveRepository`（设置保存等普通读写）在不换仓库时由入口本身按当前仓库补检
  一次，普通保存因此不会在升级进行中碰仓库。升级、自检与清除过期租约传 `MaintenanceAllowed`，
  它们正是要在维护租约下运行，调用点不再各写一遍 `ensure_no_maintenance`。
- `CommandContext` 携带 `OperationId`、`OperationDomain`、当前运行分类、`CancelToken` 与仓库 key；
  use-case 只能通过它取得已加锁的 `RepositorySession`，不再自行读取设置或拼锁。仓库 key 一般
  取自设置里的仓库；目标不是当前设置仓库的命令（升级到探测到的候选仓库）经
  `spawn_for_repository` 按命令传入的路径盖章，前端按同一路径过滤事件。
- 领域与用例的跨模块公开函数统一返回 `AppError`：`ErrorCode` 决定稳定的线上 code、
  `ErrorKind` 与是否可重试（SQLite 的 `DatabaseBusy` / `DatabaseLocked` 映射到可重试的
  `repository_busy`），错误文案是 keyed `UiText`。认证模块内部保留模块私有的
  `AuthenticityError`，在公开边界转为 `AppError`。错误文案集中在 `locales/<locale>/errors.json`，
  Rust 只引用由 `gen-i18n-keys.mjs` 生成的 `keys::*` 常量；错误通道不按中文文案分类。
  错误文案里的可变标注（文件角色之类）用 `common.label.*` 的 key 作参数，参数值是 `i18n:v1:`
  编码的 `UiText` 时按当前语言展开（规则与写法见 `docs/guides/i18n.md`）。
- 命令边界统一返回 `CommandError`，保留既有 `code`、`kind`、`message`、`retryable`、
  `operationId` 与可选结构化 `data`（目前用于升级「需要决策」时随错误返回成功/失败作品清单），
  并追加结构化 `text`（`UiText`）；`message` 始终是 `text` 的 `zh-CN` 渲染结果，继续作日志与
  兜底。信封本身是装箱的（`Box<CommandErrorEnvelope>` + `#[serde(transparent)]`）：JSON 形状
  不变，但每个 `Result` 的成功侧只占一个字宽，错误类型不再把命令返回值整体撑大。
  前端 `invokeCommand` 识别结构化错误对象时重建为带可选字段的 `Error`，复制
  `code` / `kind` / `retryable` / `operationId` / `data` / `text`，字符串错误原样保留；
  `shared/errors.ts` 展示错误时优先翻译结构化 `text` 并按当前界面语言渲染，缺失时回退
  `message`。素材板后台结算与渲染器的重试/忙碌判定只看 `retryable` 与
  `code === "repository_busy"`，不再匹配中文文案。
- `AppEvent` v1 信封字段（repository key、operation id、domain、phase、current/total、
  cancellable、completion revision）与首批事件（`operationStarted` / `operationProgress` /
  `operationFinished` / `repositoryChanged` / `cleanupQueueChanged`）已冻结；事件消费侧只做订阅
  与轮询降级，不重定义事件。`operationFinished` 追加了两个可选字段：后台调度任务用
  `artworkId` 声明完成所属作品，用 `structureChanged` 声明本次是否改变了历史图结构；命令事件
  不带这两个字段，前端按未知处理。旧客户端忽略未知字段，v1 信封本身不变。进度事件追加可选
  `phaseText`（`UiText`，按阶段键渲染），冻结的 `phase` 字段仍保留旧版中文渲染文案以兼容 v1
  客户端；前端展示优先取 `phaseText`，旧事件再回退 `phase`。进度事件按阶段变化、完成或
  100 ms 间隔节流（按阶段键比较，不比较渲染文案），headless 的 marker 观察者不节流。
- **进度通道与可本地化文本**：Rust 进度回调（`OperationObserver`、`progress`、运行时任务
  上报与事件 `phaseText`）接收 `UiKey`，文案来自 `locales/zh-CN/progress.json`；运行状态与
  后台任务 DTO 的进度标签（如 `progressLabel`）是 `UiText | null`，前端统一经
  `shared/i18n` 的 `translateUiText` 按当前语言渲染。日志正文继续用 `zh-CN` 渲染的 `message`。
  除错误与进度外，报表、持久化记录与对外 DTO 中的人类可读文本字段（如 `reason`、`detail`、
  `lastError`、`verifyError`、`cleanupError`、`unavailableReason`、`migrationFailedReason`、
  `notes`）统一使用 `UiText`，升级报告的自检结果 `selfCheck` 是结构化对象
  `{ passed, error }`（`error` 为 `UiText`）。前端界面文案、结构化 `UiText` 与日期/数字格式
  共用 `src/shared/i18n/` 的轻量运行时：`messages.ts` 从 `locales/<locale>/*.json` 汇总各语言表，
  按 `UI_LOCALES`（源语言在首位）登记进 `messagesByLocale`，并导出 `MessageKey`；每张目标语言表
  都是 `LocaleMessages`，漏一条源语言 key 就编译失败，渲染时仍按「当前语言 → 源语言 → key」兜底；
  `store.ts` 持有当前语言偏好与已解析 locale（初始源语言，由 Rust 快照下发，不读
  `navigator.language`），收到未登记标签时回落源语言并在开发模式告警，
  `translate.tsx` 提供组件内随语言重渲染的 `useT()` / `<T>`、非组件与事件处理器使用的 `t()`，
  `uiText.ts` 复用同一查表规则渲染结构化 `UiText`，`format.ts` 提供接收显式 locale 的
  `formatDateTime`（默认 `short` 日期 + `medium` 时间，保留时分秒）、`formatDate`、
  `formatTime` / `formatNumber`（DateTimeFormat / NumberFormat 按语言与选项缓存复用）。
  界面代码从 `shared/i18n/index` 统一导入 `t` / `useT` / `useLocale` / 格式化函数；文案 key
  写在对应模块的 `locales/<locale>/<module>.json`（`common` / `app` / `settings` / `library` /
  `history` / `authenticity` / `pin-board` 与后端 `errors` / `progress`）。界面语言是登记制清单
  （Rust `Locale::ALL`、前端 `UI_LOCALES`、守门脚本 `LANGUAGES`、`locales/` 目录四处的口径与
  比对规则见 `docs/guides/i18n.md`），简体中文、English 与 日本語 已全部落地；前端测试 setup
  （`src/testSetup.ts`）通过 `setPreference(SOURCE_LOCALE)` 固定语言并在用例后复位。
  `check-i18n.mjs`（实现拆在 `tools/ci/i18n/` 下多个模块）对前端生产源码（排除测试与
  `src/testSetup.ts`）做 AST 中文扫描，跳过 `console.*`、`diagnosticsLog` 诊断日志与
  `throw new Error(...)` 参数，并扫描 JSX 文本与表达式子节点、`aria-label` / `title` /
  `placeholder` / `alt` 以及 `.ts/.tsx` 界面字段（`label` / `title` / `description` /
  `message` / `placeholder` / `alt` / `summary` / `hint`）里未登记的英文单词；文件级例外仅
  登记非界面文案并写明理由（当前包括 `shared/diagnostics.ts`、`repositoryTestSupport.ts`、
  `authenticity/testSupport.tsx` 与 `pin-board/rendererGpu.ts`），理由写在脚本中；前端 key
  字面量引用计数只统计真正存在于源语言表的 key，同时参与搬运审计与未使用 key 报表；登记为
  复数的语言（目前只有 `en-US`）中任何 `_one` / `_other` 变体必须成对出现，否则守门失败。
  错误、进度、报表、持久化失败文本、`ChunkFileError` / `format::container::ContainerError`
  诊断与无头 CLI 文案统一走 keyed `UiText`；嵌套子 `UiText` / `AppError` 经 `with_text_param`
  保留结构并按当前语言渲染，普通参数值以 `i18n:v1:` 开头时写入前转义为字面量；顶层查不到
  key 时 Rust `catalog::text` 与前端生产入口（`translate` / `T` / `translateUiText`）都回落
  安全占位 `errors.common.unknown`，不把内部 key 路径显示给用户（嵌套参数的未知 key 按共享
  渲染向量约定保留 key 本身），原始 key 只留在纯渲染测试入口。
  尚未处理的多语言后续项（默认标题数据库语言标记、语言包生成器、持久化 key 别名框架、
  系统语言热切换监听、多语言全量页面截图基线等）见 `docs/planning/todo.md`；无头入口的交互
  检查点与进度阶段 id 使用稳定 ASCII 键（见 `docs/guides/validation.md`），日志与旧客户端
  兼容字段保持中文渲染。
- 命令注册表集中在 `app/command_registry.rs` 的 `handler()` 中按领域分组列出全部命令，`lib.rs`
  只把它交给 `invoke_handler`；Tauri 的 `generate_handler!` 需要编译期函数列表，因此这里是一张
  静态表，不是运行时注册。

`OperationCoordinator` 同时承载作品作用域、跨作品屏障与有界长任务池，没有另建任务系统：
作品级写命令与长任务只锁当前作品，整仓备份/扫描/升级等跨作品操作取屏障独占；`TaskBudget`
与并发档位见 `src-tauri/src/app/scheduling.rs`。空闲完整性检查也按作品推进：每个作品单独取
共享屏障、作品闸门与作品锁并按最旧待查节点轮转，别的作品写不必等这一批。

## 前端模块契约与事件消费

每个业务模块按同一目录契约组织，模块之间不直接导入：

- `types.ts`：边界 DTO；纯前端计算放模块自己的 model/helper 文件。被两个模块共用的边界
  DTO（如运行状态、清理结果）放 `src/shared/`，不要在各自的 `types.ts` 里各写一份。
- `api.ts`：该领域 Tauri 命令的唯一前端入口，统一经 `invokeCommand` 重建结构化错误。
- `use*Controller.ts`：读取、mutation 回填、忙碌状态、错误上报与请求代次的唯一位置。
- `Module.tsx`：只做视图、弹窗、局部交互与 controller 注入。

三个共享工具避免每个 controller 复制同一段竞态代码：

- `useRequestEpoch`：`begin()` 取得本次读取编号，`isCurrent(id)` 丢弃过期结果；
  `invalidate()` 在切换仓库/作品或发起 mutation 时让在途读取失效。四个模块的
  controller 都用它，不再各自持有 `useRef` 计数器。
- `useAsyncOperation`：按计数维护 `busy`，在 `finally` 中复位；可选 `onError` 只负责上报，
  错误仍原样抛给调用方，避免「失败也被当成成功」地关闭弹窗。History、Library 与
  Authenticity 使用它；素材板同一时刻只允许一次导入或导出，忙碌由传输流程自己持有。
- `useRuntimeSubscription`：`AppEvent` v1 的统一消费入口。全进程只有一个原生监听，
  按版本、当前仓库 key 与事件时间戳过滤后分发给所有订阅者；controller 不各自 `listen`。
  消费方是 History、Library、Pin-board 三个 controller 与应用层的运行态、维护队列订阅；
  Authenticity 的写入结果只由命令响应带回，不订阅事件。

事件只做即时唤醒，命令响应仍是最终状态。运行态与历史刷新保留 3 秒快照轮询作为兜底：
事件丢失、进程启动恢复以及不经过 coordinator 的后台调度任务都由它收敛；设置页与维护操作
在收到进度事件时以 150 ms 合并读取一次运行状态。作品树另保留 30 秒刷新，用于后台自动备份
失败告警这类没有事件的写库。历史页对后台完成的 `structureChanged: false` 只合并分支状态行，
保留节点数组引用；其它情况或事件丢失时仍完整刷新。订阅失败与订阅者异常只写 `[runtime]`
诊断，不改变业务路径；事件的开始/结束、耗时与失败仍由原生 `operation` 日志记录，不重复一套
通道。

素材板导入/导出的进度不再使用 `Channel`：命令在 `CommandContext` 上报告进度并广播
`operationProgress`，controller 按 `domain = pinBoard` 消费；`Channel` 只保留给需要传输
大块载荷的通道。Pin-board 的生命周期结算由 controller 注册：画板切换只做同步的状态交接，
未保存改动经后台结算队列写回，不调用 `preparePinBoardRuntimeChange`；仓库切换与退出仍
走该入口。

## 日志与诊断

原生端启用 Tauri 日志插件，把日志写入操作系统应用日志目录（Windows 默认位于
`%LOCALAPPDATA%\com.lilith.artworks\logs`），单个文件达到 4_000_000 字节后轮转并保留最近 5 份。
插件构建时刻意不调用 `.level()`：插件内部用 fern 的 dispatch 级别做静态过滤，一旦在构建时
固定，运行时就无法再提级。等级因此完全由 `app::diagnostics::apply_level`
（`log::set_max_level`）控制，是唯一的等级开关。

等级分三层，生效值取最大者：

- **基线**：`LILITH_LOG_LEVEL`（`off`/`error`/`warn`/`info`/`debug`/`trace`）指定；未设置时
  调试构建为 `debug`、发布构建为 `info`。
- **诊断模式**：`AppState` 内的进程级开关，不写入设置文件；开启时要求至少 `debug`。
- 因此环境变量把基线抬到 `debug`/`trace` 后，关闭诊断模式也不会降级。

诊断模式默认跟随基线（调试构建默认开启、发布构建默认关闭），设置页「调试」栏目的
「详细日志」开关可随时切换且无需重启：`set_diagnostics_enabled` 立即更新全局
过滤器并广播 `diagnostics_mode_changed`，前端据此即时启停周期性探针。关闭时应用仍记录常规档
事件（生命周期、异常、阈值告警），只是不含周期性探针与取证通道。UI 只暴露「常规」与「诊断」
两档，更细的 `trace` 仅经 `LILITH_LOG_LEVEL` 启用，不进设置页。分档原则与新增日志的取舍见
[日志与诊断规范](../guides/logging.md)。

前端通过 `log_frontend_diagnostics` 把事件转发进同一份日志（WebView 侧没有写日志文件的路径），
统一使用 `webview` target。常规档写入事件驱动的低频记录（生命周期、保存、结算、切换、GPU 设备
健康）与阈值告警；诊断档追加周期性探针与取证通道，但探针只在异常时记录：主线程心跳每 2 秒刷新
一次取证通道（不写日志），500 ms 的事件循环延迟探针仅在明显迟到时记 `[lag]`，长任务观察器仅在
超过阈值时记 `[task]`。

原生端另有一个看门狗线程：诊断模式下每 2 秒向前端发 ping 并要求立即 pong。前端主线程一旦冻结
就无法应答，由原生端线程写出 `[watchdog] webview unresponsive` 告警，恢复后再记录停摆时长。
这是唯一能在冻结进行中留下证据的位置——前端此时已经写不出日志，而该记录还能扛过随后的 15 秒
兜底强退。把看门狗告警、取证记录与 `shutting down` / `forcing exit` 对齐，即可区分「监听器未被
调用（主线程冻结）」与「结算未返回（等待命令）」。

看门狗只能证明「主线程停了」，证明不了「停在哪一步、停了多久、有没有恢复」。这部分由
`src/shared/diagnosticsWorker.ts` 补上（仅诊断档启用）：一个独立线程的取证 Worker，主线程按
节流间隔向它上报「最近操作」，Worker 在静默超过阈值时把「最后心跳时刻 / 最后操作 / 静默时长」
写入 IndexedDB，下次启动回读并写成 `[forensic] previous freeze` 日志。之所以必须走 IndexedDB：
日志与心跳本身都要经过那条已经死掉的 IPC 通道，而 IndexedDB 由浏览器进程落盘，不经过主线程；
`localStorage` 在 Worker 里不可用，且同样挂在主线程上。主线程若在判定冻结之后恢复，会补记恢复
时刻，用于区分「永久挂起」与「长停顿后恢复」。

日志按「运行 + 等级 + target + 标签」建立索引：每行前缀为 `时间[run:xxxxxx][等级][target]`，
消息内再带方括号标签（`[hb]` / `[lag]` / `[task]` / `[slow]` / `[forensic]` / `[watchdog]` /
`[gpu]` / `[error]`），便于从按大小轮转的文件中按运行切片、按来源或标签筛选。标签含义与筛选
方式见 [日志与诊断规范](../guides/logging.md)。

前端还接管了 `error` / `unhandledrejection`（此前完全不可见），脚本异常与资源加载失败分开记录；
渲染器为每个 WebGPU 设备注册 `device.lost` 与 `device.onuncapturederror`，捕获错误作用域之外被
静默吞掉的 GPU 错误。

渲染器创建/销毁、GPU 设备序号与存活渲染器数、GPU 设备丢失与未捕获错误、画板保存与结算、
纹理批次加载、退出握手各阶段与仓库切换结算同样写入常规档日志。仓库读写与锁等待、纹理批次、
长任务只在超过阈值时告警，常速下零噪声；素材板各读命令通过 `with_repository_read_labeled`
带上命令标签，使慢读能归因到具体命令。

设置页提供配置文件夹、诊断日志文件夹和 About/Legal 入口；后者显示版本与
`Copyright 2026 ACSProgram`，并打开随包法律材料。日志记录启动、退出、窗口/托盘状态保存失败和
自动备份失败等诊断事件；私钥、证书内容、Artwork 内容和完整认证声明不得写入日志。

## 聚合模型

- Library tree：分组和 Artwork 构成任意深度树，Artwork 是叶节点。
- Artwork：作品级聚合根，拥有多个 branch。
- Branch：命名工作线，绑定唯一源文件路径和一个可变 head 指针。
- History node：不可变提交，只有一个父节点，可以被多个后继节点引用；创建分支是从选定节点派生新的 branch/head。
- Final artifact：分支可选的一份最终成品，固定关联进入发布状态时的 head。存在时分支被冻结，该 head 是强制检查点。
- Certification record：不可变导出快照，固定关联 final artifact、branch 和发布节点，记录 TrustMark ID、输出文件摘要、C2PA manifest 与验证状态。
- Pin board：Artwork 内平铺一层的画板聚合，拥有条目记录（位图/文字/笔迹）、step 历史、图层/顺序与回收站状态；不进入分支历史，位图条目的 DDS 实体存于 `boards/`，文字与笔迹条目只存数据库。

作品树删除使用数据库软删除。删除一个分组会把其完整子树作为同一个回收站根保存，恢复时优先回到原父分组，原父级不可用时回到根级。只有回收站中的永久删除才清理项目元数据。Artwork 内部的历史节点裁剪属于版本图操作，不进入项目回收站。

历史边的真正所有权属于 history node 的 `parent_id`；branch 只记录当前 head。因此同一祖先可以自然产生多个后继，且无需复制祖先数据。

## 存储布局

> **0.4 现状**：作品数据在 `artworks/<artwork-id>/artwork.sqlite3`，根库只保留作品目录、
> 跨作品投影与队列，打开旧仓库改为显式升级与回退。v7 根库/作品库的建表 SQL、表归属清单与
> 作品库句柄（`storage::ArtworkHandle`）已定稿，作品级命令与 DTO 显式携带作品 ID；作品树、
> 搜索、删除与清理、空间统计、整仓备份与调度候选按多库口径执行，根库投影由 outbox 重放收敛；
> 升级执行器负责维护租约、暂存、原子提交、回退、自检与旧根库清理。运行期按 v7 打开：旧仓库
> 必须经开始界面显式升级，提交后主界面打开 v7；新建仓库直接建 v7。`initialize`（v6 建库与
> 迁移链）仍供无头入口与迁移夹具使用。
> 计划正文见
> `docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`。

- **开库按作用域显式区分**：根级仓储（作品树、根投影、根队列）只经 `storage::open_repository(root)`
  打开根库；作品级入口是 `storage::ArtworkHandle`（仓库根 + 作品 ID + 物理作品根），它按根库
  `artworks.storage_root` 解析作品根（`NULL` 为库内 `artworks/<id>/`，非空为外置绝对路径），
  统一连接参数，并在打开作品库时校验 `artwork_meta` 身份与版本。领域模块不自行拼作品库路径，
  取连接一律经 `open_repository` 或句柄；`storage` 之外的裸 `Connection::open` 只出现在初始化、
  锁库与只读旁路文件（`.clip`）上。作品根解析带仓库会话缓存（`id → storage_root`），写入或
  切换后失效；缓存只保存位置，不保存可用性。
- **逻辑路径零迁移**：作品内文件在数据库里仍记 `artworks/<id>/...`，只把解析基准从仓库根换成
  作品根。读、写、清理边界三处经句柄映射；清理额外要求落点在该作品的六个受管条目内。v6 单库
  仍按仓库根解析。作品状态是「位置（持久）+ 可用性（运行期派生）」两维，树加载只做 `stat`，
  身份不符与损坏在打开作品时判定。详见 `docs/modules/library.md` 的「外置作品与作品根」。
- **v7 双库 DDL 与表归属**：`library/schema/v7.rs` 分组定义根库（作品树、`branch_index`、
  `certification_index`、根清理队列、整仓备份结果）与作品库（历史、认证、素材板、
  `artwork_meta`、`pending_projection`、作品内清理队列）的建表 SQL。`TABLE_OWNERSHIP` 登记
  每张表的数据库与领域归属，建表测试断言实际表集合与清单逐项一致；`pending_file_cleanup`
  在两库各有一份，按「数据库 + 表名」判定归属。`pin_board_texts` 的 `bold` / `italic` /
  `underline` 三列属于 v7 初始形状。根库 `artworks.storage_root` 为外置作品的位置
  （`NULL` 表示库内 `artworks/<id>/`）：批 10 起由导入写入、由作品级路径读取，批 11 起
  删除与空间统计按位置分流，批 12 补上备份选择与作品级锁（随 `0.4.0-alpha.3` 交付）。
  `branch_index` 额外保存调度候选需要的
  `source_path_key`、创建时间、快速检查计数、上次耗时与工作文件大小，以及
  `final_artifact_locked`；作品库的 `branches`、`final_artifacts` 与
  `certification_records` 触发器在同一写事务里写入 `pending_projection`。
- **投影 outbox**：`src-tauri/src/projection.rs` 是根库投影的唯一应用入口。作品库业务写提交
  后立即按序号把待处理行幂等 upsert / delete 到 `branch_index` / `certification_index`，
  成功后再删除待处理行。根库 `repository_meta` 的 `projection_dirty` 行记录「可能有待投影
  变更」的作品 ID（写事务之前置脏、应用成功后清除，缺行时按全部作品处理），启动重放只打开
  集合里的作品；失败只留下 outbox 与脏标记，由打开作品、启动重放（升级自检与 `open_existing`
  的 v7 分支都调用 `replay_all`）或后台修复继续收敛。全量校验（`validate_v7_repository`，升级
  自检与恢复副本校验）逐库扫描时按实际 outbox 校准该标记，修掉正常打开发现不了的漏标。
  树、搜索、调度候选与备份清单读投影或逐作品库汇总，不把领域详情复制进根库。读投影时补
  作品标题与回收站标记的 JOIN、以及「作品行不在回收站」的谓词由同一处提供
  （`projection::artwork_node_join` / `artwork_not_trashed`），树、调度、识别与清理回查不再各写一份。
  同一行格式还用于清理队列标记 `cleanup_dirty`（哪些作品的作品库队列可能有条目）：入队前置脏、
  投影重放时按队列复核、全量校验时校准，规则见 `docs/modules/history-and-backup.md` 的
  「文件清理」。两个标记共用 `storage::read_repository_id_set` / `write_repository_id_set`
  这一份读写口径（换行分隔的作品 ID 列表）。
- **每作品调度摘要**：根库 `repository_meta` 另按作品登记 `schedule_summary:<artwork_id>`
  （最近历史写入时间与最旧待校验时间各一行），由历史写入（提交、删除、精简、重置、导入、
  认领）与校验完成时按作品库权威值回写，与清脏标记共用同一根库事务。调度与空闲校验的仓库
  静默判定、待校验存在性与候选排序只读这一行，不再逐作品打开作品库；缺行按「可能有候选」
  保守放行，回写失败时尽力标成独立的「未知」值、读侧同样按可能有候选处理，命中后再按原流程
  开库确认，因此干净仓库一轮调度几乎不产生作品库打开。

```text
<repository>/
  lilith-artworks.sqlite3
  artworks/<artwork-id>/
    snapshots/<history-id>.lbc
    deltas/<child-id>-to-<parent-id>.lbd
    artifacts/<branch-id>/<artifact-id>.<ext>
    boards/<board-id>/<item-id>.dds
    temp/
  temp/
```

升级期间还会出现 `<仓库>/.upgrade/<uuid>/`：新根库、平铺作品库、v1–v5 工作副本、`state.json`、
`done.json` 与提交后的 `old-root.sqlite3`。它是受控的升级残留，不属于普通未引用文件；提交前
旧根库与载荷不动，提交成功后暂存收缩为旧根库 + 完成标记，自检通过、正常退出时删除。

数据库持有元数据和仓库内文件的相对路径。snapshot、delta 和最终成品先写临时目录、同步并以不覆盖方式发布，最后在 SQLite 事务中切换引用；认证导出由用户选择外部绝对路径，同时记录 SHA-256。删除类跨边界操作先在同一事务写入 `pending_file_cleanup`，提交后执行文件清理；失败保留并可重试，应用启动时自动处理历史遗留项。

普通数据库连接只使用 SQLite `READ_WRITE` 打开现有 `lilith-artworks.sqlite3`，不得带 `CREATE`。仓库目录和新 schema 创建只从 Library 显式初始化入口进入。`AppState` 缓存当前路径已通过完整校验的事实：首次访问、启动状态读取和设置保存执行 SQLite 完整性、外键、实体 UUID、受控相对路径、持久化 SHA-256 与 schema 版本检查，之后所有前台命令和后台调度统一执行轻量 format/version 检查。数据库被外部删除、清空或替换为其他格式/不受支持版本时会清除缓存并报告仓库不可用，不创建占位数据库。

提交、完整创建分支、历史删除/精简、进入/取消发布、认证发布、Artwork 永久删除、清理重试、仓库完整性扫描、整仓灾备和仓库设置保存经 `OperationCoordinator` 取共享 `BackupState` 运行锁与仓库 lease，再调用各领域公开服务；前端 busy 状态只负责交互反馈，不承担并发正确性。共享运行状态公开当前任务类型（自动备份 / 空闲完整性检查 / 用户操作）：前台长命令在取得锁前登记前台等待并请求后台任务让位，调度器据此让位；作品根不可达的候选按进程内短期退避让出其它到期分支，退避截止只存在内存里、重启清空，也不写分支失败记录；空闲校验对不可达作品根复用同一份 5 分钟退避（按作品记键），窗口内不再为它开库；空闲完整性检查默认关闭，开启后仅在主窗口隐藏或最小化、仓库静默 10 分钟时，按 `created_ms` 最旧优先逐节点物化并验哈希，每个空闲窗口最多一批（8 个节点或 30 秒），每个节点边界复查让位条件；连续 4 次自动备份后若已有就绪检查，先跑一批防饥饿。仓储视图的仓库完整性操作逐节点物化历史链，刷新节点级校验状态，并校验最终成品、认证副本、画板 DDS 及 C2PA 声明；同一取消命令可以中断节点之间的扫描。素材板命令走 `run_repository_write`，因此不持有共享运行锁：浏览走共享读租约，变更只持有仓库 lease + 仓库操作锁，长灾备或扫描运行期间的画板写入会等待操作锁释放。

整仓灾备核心归 `backup/repository_backup.rs` 所有，但由 `app/workflows.rs` 同时取得共享运行锁和仓库 lease 后调用。它先 checkpoint WAL，再复制仓库内普通文件；复制阶段同时计算完整 SHA-256 与首尾各 64 KiB 抽样摘要并写入 v3 manifest，领域校验由应用层注入的 `RepositoryIntegrityProvider` 完成，最后以同卷目录重命名发布。发布前复核按 `Sample` 模式只重读首尾采样（`Full` 作为内部强校验选项保留），同时核对文件集合与大小。前端只能提交文件选择器授权的目标父目录；临时 bundle 在失败或取消时清理，成功 bundle 内的 `repository/` 可作为新仓库打开。该流程不复制仓库外的分支工作文件。

## 增量历史策略

继续使用 LilithClient 的内容定义分块与 SHA-256。每个 branch head 保留完整 snapshot；父节点默认可由子 snapshot 加反向 delta 恢复。一个节点被多个分支/子节点引用时，清理逻辑按全图引用决定，不能再采用“旧 head 必删”的线性假设。

历史节点删除分两步：先在事务内计算并删除选定节点的完整后代集合、把受影响分支回退到最近未删除祖先；事务提交后再删除不再引用的文件。中间节点精简只处理单子节点普通节点，会用 ChunkFile 重新生成父子反向 delta 后再原子改接历史边。

## 认证边界

分支最终成品是认证输入，不替代备份历史。进入发布状态时先强制固化当前 head，再把成品复制进仓库并锁定分支。每次导出都强制签入 C2PA，TrustMark 可选；成功回读 C2PA 后才记录认证。TrustMark/C2PA 声明 ID 建普通索引以支持全库快速候选匹配；识别搜索与按标识符解码先查根库 `certification_index`，命中后再打开所属作品库取完整记录并比较文件哈希、C2PA 验证状态和 soft binding，不能把模型解码结果单独视为认证成功。作品库不可读时只展示投影级信息并明确标记详情不可用；识别页的“重建索引”只修复根库投影，不扫描算法或作品数据。

进入发布状态由应用工作流先读取认证发布目标，再通过公开 backup 能力建立检查点，最后调用认证服务保存最终成品；认证模块不读取 ChunkFile 或导入 history。history 只通过 `final_artifacts` 是否存在判断分支锁定，不导入认证实现。前端跨 Artwork 的溯源跳转由应用层完成，认证模块不导入 Library。
