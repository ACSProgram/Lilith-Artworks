# 素材板导入切换与全屏拖动修复

## 范围与证据

本计划记录素材板导入与全屏交互的已定位问题。2026-11-28 的应用轮转日志没有记录 21 点附近导入失败；22:24 的崩溃现已通过 WER、系统资源耗尽事件和匹配发布 PDB 进一步定位到 Rust 堆分配失败。崩溃转储未保留，因此具体失败分配及导入阶段仍未知。

## 问题一：导入期间切换画板会丢弃成功结果

### 现象

图片导入尚未结束时切换侧栏中的另一块画板，切换完成后原画板可能已经写入导入图片，但当前渲染器不再接收该次导入的返回结果。用户所见可能是切换过程中保存/导入状态异常，原画板内容和当前界面也可能短暂不一致。

### 定位

- `src/modules/pin-board/usePinBoardTransfers.ts` 的 `replaceAfterImageMutation` 在发出写命令前调用 `beginLoad()` 取一个请求代次，命令完成后只有 `isLoadCurrent(sequence)` 仍为真时才调用 `applyMutationResult`。
- `useRequestEpoch` 的语义是「只让最后一次读生效」；`selectBoard` 与切换作品都会 `beginLoad()`。于是切一次画板就让在途导入的成功结果被判为过期而丢弃。判据用错了对象：代次回答的是「这是不是最新一次读」，不是「这次写的结果是否仍然适用」。
- 渲染器本来就不会把结果错贴到别的画板：`renderer.ts` 的 `applyMutationResult` 首行就是 `view.boardId !== this.boardId` 时直接返回。因此实际后果只是「结果被丢弃、界面不更新」，不是跨画板污染。
- 丢弃的代价不止界面：`applyMutationResult` 会 `recordBoardRevision` 推进 revision 账本。结果被丢掉后渲染器仍停在发起时的 revision，而仓库已经推进，之后任何拿旧 revision 去写的路径（切走时的 `stagePendingBoard` 快照、导入期间的自动保存）都会被判「画板已被其他窗口修改」。
- `importImages` 与 `importDroppedFiles` 传入的闭包使用当次 React render 捕获的 `selected` 画板 ID，原生写入期间不会随侧栏选择变化。
- `PinBoardSidebar.tsx` 的画板行只在整画布导出期间禁用，传输期间本来就能切换；本次保留这个行为，不用「禁止切换」当修复手段。

这条路径能解释“传输中切换导致页面结果不一致”，但现有日志没有记录用户所见的保存失败文案，也没有捕获具体失败命令。因此不把原生日志中未出现的失败归因于 revision 冲突。

### 修改方案

写命令的适用性按**内容基线**判定，并保留用户在传输期间切画板的能力：

- `replaceAfterImageMutation` 的目标画板由调用方显式传入，先保存，再以**保存之后**的 revision 作为基线；命令返回后与它比对一次。渲染器仍停在同一块画板、且 revision 未被推进时才 `applyMutationResult`；否则只把「结果保存在原画板」写进状态栏，不动当前画布。
- 目标画板不能从渲染器现取：命令写的是调用方发起时那块画板，基线必须与它同源。读剪贴板、选文件期间用户切了画板时，现取会拿新画板的 revision 去写旧画板，后端只会回「画板已被其他窗口修改」。目标与当前画板不一致时不发命令，状态栏说明「画板已切换，本次操作未执行」。
- 基线必须在保存之后取：原生保存每次都在事务末尾 `bump_revision`，渲染器 `save()` 成功后也会把 `this.revision` 更新成新值。先记再存的话，只要有未保存编辑，保存一成功基线就被自己作废，命令根本不发出、也没有提示（导入与粘贴共用这条样板，一起静默失效）。
- 必须连 revision 一起比：`applyMutationResult` 是无去重的插入，切走再切回时 `boardId` 会重新相等，而重新装载的视图已含新条目，重放会把条目加两遍。
- 拖入导入是前端逐张落库的循环，画板被切走后必须停下：下一张会拿着新画板的 revision 去写旧画板，只会撞 revision 冲突。
- 曾按「传输期间禁止切换画板」实现过一版，随后撤掉：它挡住的只是「切换触发 finalize」这一条路径，代价是导入期间不能导航，而且没解决自动保存在导入期间拿旧 revision 写入的同类问题。

### 验证

- 传输期间切画板：切换正常完成，导入结果不贴到新画布，状态栏说明去向。
- 切走再切回：`boardId` 相同但 revision 已推进，结果不得重放。
- 传输结束后选择与导入都正常。
- 运行素材板控制器与侧栏相关前端测试，并运行 `npx tsc --noEmit`。

## 问题二：素材板全屏时窗口顶部拖动仍生效

### 现象

素材板处于全屏布局时拖动窗口顶部，原生窗口会离开最大化状态，但网页仍显示覆盖窗口的无标题栏全屏画布。

### 定位

- `src/app/WindowTitleBar.tsx` 将应用标题栏标记为 `data-tauri-drag-region`。
- `src/styles/index.css` 全局将该标记设置为 `app-region: drag`。
- `src/modules/pin-board/PinBoardModule.tsx` 通过 `.pin-board-workspace.fullscreen` 覆盖窗口内容，并通过原生命令切换窗口全屏状态。
- `src/styles/pin-board.css` 原先只将全屏素材板工具栏隐藏，没有在全屏状态禁用标题栏拖动区域。标题栏被画布覆盖后，底下的拖动区域仍能接收窗口拖动手势。

### 修改方案

当文档中存在 `.pin-board-workspace.fullscreen` 时，以 CSS `:has()` 选择器将窗口拖动区域的 `app-region` 改为 `no-drag`。离开全屏后选择器自然失效，标题栏恢复原有拖动能力。此规则放在素材板样式中，跟随素材板全屏状态，不改变其它页面的窗口交互。

### 验证

- 自动验证全屏状态选择器与既有样式检查；运行 `npx tsc --noEmit` 与相关素材板测试。
- GUI 手工验收：进入素材板全屏后拖动上边缘不改变原生窗口状态；通过工具栏/快捷键退出后，普通标题栏仍可拖动。

## 问题三：图片导入期间分配失败导致进程退出

### 现象

2026-11-28 22:24:51，Windows 记录 `lilith-artworks.exe` 异常退出；22:24:52，`Microsoft-Windows-Resource-Exhaustion-Detector` 同步记录系统虚拟内存不足。资源事件列出的进程包括 `python.exe` 使用约 35.4 GB、`CLIPStudioPaint.exe` 使用约 8.36 GB、`explorer.exe` 使用约 1.42 GB 虚拟内存。应用本身已先退出，因此事件没有把它列入前三名。

### 定位

- WER 报告给出故障偏移 `0x1115511`、异常码 `0xc0000409`、异常数据 `7`。对应 WER 归档只保留 `Report.wer`，崩溃转储没有保留。
- 使用与崩溃 EXE 同批生成的 `src-tauri/target/release/lilith_artworks.pdb` 符号化该偏移，结果落在 `std::alloc::rust_oom::closure$0`，Rust 标准库 `library/std/src/alloc.rs:429` 的 `process::abort()`。这表明崩溃经过 Rust 全局分配失败处理器，和同一秒记录的系统虚拟内存不足相互印证。
- 因此可以确认这次退出由 Rust 堆分配失败触发；现有证据不能给出失败分配的字节数，也不能还原调用者栈，不能把失败点精确到图像解码、缩放或 BC7 编码。
- 用户报告崩溃发生于导入图片时。普通栅格图片入口是 `src-tauri/src/pin_board/repository/create.rs::import_images` → `src-tauri/src/pin_board/dds/mod.rs::decode_raster_path` → `normalise_rgba_image` → `encode_bc7_dds`。该路径允许 9600 万源像素，解码阶段单张 RGBA 分配上限约 366 MiB；归一化目标仍可到 6400 万像素，即约 244 MiB RGBA。缩图期间源图与目标图可能同时存活，BC7 编码还有独立临时内存，因此高内存压力下这些入口是优先排查的分配热点。
- DDS 导入走 `prepare_dds_import`，大于纹理上限时通过 `downscale_bc7` 解码行带；它的分配形态不同，不能在没有转储的情况下与栅格解码路径混为一谈。

### 修改方案

只移除可以确认不改变图像内容的重复缓冲区，不改图片尺寸上限、解码结果、缩放算法、BC7 参数或导入顺序：

- 在 `dds::decode_raster_path` 与 `dds::decode_raster_bytes` 中，将解码结果的 `to_rgba8()` 改为消耗式 `into_rgba8()`。对已是 RGBA8 的结果复用原缓冲区；其它像素格式仍调用相同转换，保持输出像素一致。
- 将 `dds::prepare_dds_import` 改为消费读入的 `Vec<u8>`。尺寸无需变化时，在原缓冲区上截到当前返回的有效 DDS 长度并直接返回，替代 `bytes[..end].to_vec()`；校验与最终字节范围保持一致。
- 为 BC7 导入增加直接写入临时文件的路径，复用现有 DDS 序列化和 `NamedTempFile` 原子发布流程。避免先把完整 DDS 序列化到 `Cursor<Vec<u8>>`，再复制到临时文件；文件同步、发布和失败清理语义保持原样。

这几项只减少重复副本，不承诺在系统虚拟内存已经耗尽时进程仍能继续运行，也不试图在 `std::alloc::rust_oom` 之后恢复进程。暂不调整 `MAX_SOURCE_PIXELS`、`MAX_IMAGE_PIXELS`、`raster_decode_limits`，不改变 `normalise_rgba_image` 的缩放算法，也不加入基于瞬时可用内存的拒绝策略。

### 验证

- 覆盖 RGBA8 与其它像素格式转换，确认 `into_rgba8()` 与当前 `to_rgba8()` 结果逐像素一致。
- DDS 不缩放路径与当前有效字节范围逐字节比较；直接写文件路径与内存序列化结果逐字节比较，并验证同步失败、发布失败时临时文件清理和 SQLite 事务回滚仍成立。
- 运行素材板 Rust 单元测试、`cargo fmt --check` 与 `cargo check --lib`；不通过实际申请数百 MiB 来模拟系统内存耗尽。


## 问题四：导入写入期间画布仍可编辑

### 现象

导入命令执行期间（几十秒到几分钟），用户仍能拖动、缩放、框选条目。随后的自动保存、或切走画板时
`stagePendingBoard` 导出的快照会带着导入前的 revision 去写，导入提交后被判「画板已被其他窗口
修改」。

### 定位

- `import_pin_board_images` 与 `import_pin_board_clipboard_image` 在原生侧用一次写事务完成解码、
  BC7 编码与落库，整段持着 SQLite 写锁。
- 前端只有 `replaceAfterImageMutation` 的入口检查 `interactionState.locked`；导入开始后画布没有
  只读状态，`dirty` 可以再次变为真，`autoSave` 到点就发 `save_pin_board`。
- 这条与「导入结果贴回哪块画板」无关：问题一改成内容基线判定后它依然存在，禁止切换画板也挡不住
  ——用户不切画板、只在原地拖图就会撞。
- 不采用「让本地写排队等导入结束」：原生写锁已经把写串行化了，前端再排一次只是把一次明确的失败
  换成几十秒的假死。

### 修改方案

把导入期间设为**临时只读**，与整画布导出的 `exporting` 同类，但语义独立：

- 渲染器拆开两个只读来源：`lockedByUser`（锁按钮切换、随视图会话持久化）与 `transferLocked`
  （导入期间临时）；内部输入判据 `locked` 取两者并集，因此指针、滚轮、快捷键与工具入口一处不漏。
- 对外 `interactionState.locked` 仍只表示用户锁定（锁按钮文案、锁定指示条与 `persistSession`
  只认它）；新增 `interactionState.transferLocked` 供工具栏与画布舞台禁用编辑入口。锁按钮在只读
  期间禁用，避免把临时只读当成用户锁定解掉。
- `usePinBoardTransfers` 的 `importImages` 与 `importDroppedFiles` 在整段导入前后各调一次
  `setTransferLocked`。传输入口的「画板已锁定」判断改用 `renderer.userLocked`，否则拖入导入逐张
  落库的第二张会被自己设下的只读挡下。
- 只读不取消挂起的自动保存：命令发出前的那次保存本来就是导入的前置步骤。切换画板仍然允许，新画板
  在导入结束前同样只读，期间没有未保存改动，切换因此不产生写。
- 只读挡的是画布输入，两条绕过画布的写入口单独处理：`pasteItems`（Ctrl+V 与右键菜单）在
  `isTransferBusy()` 时直接拒绝并在状态栏说明；导入开始前先 `await strokeQueueRef.current`，
  让排队中的笔迹先落地，否则它会拿着导入前的 revision 撞上去。只读标志必须早于这次等待打开：
  等待期间画布若还能编辑，新画的一笔会排到队列尾巴之后，这次等待收不到它，它却会和导入撞上
  同一个 revision。

### 验证

- 渲染器：只读期间 `setTool` 与 `toggleLock` 无效，`interactionState.locked` 保持 false、
  `transferLocked` 为 true，解除后恢复；`persistSession` 不把临时只读写进视图会话。
- 控制器：导入期间 `setTransferLocked(true)`，命令返回后 `(false)`；切画板用例保持通过（只读不
  影响切换）。
- GUI 手工验收见 `docs/planning/todo.md`。


## 实施与验收记录（2026-11-30）

- 结果归属改为内容基线判定：`replaceAfterImageMutation` 比对保存之后的 `boardId` 与 revision，切走
  的画板不再丢结果、只把去向写进状态栏；拖入循环在画板切走后停下。首版「传输期间禁止切换画板」
  已撤掉（侧栏不再置灰，`selectBoard` 不再拦截）。
- 首版实现把基线取在 `save()` 之前，有未保存编辑时保存一推进 revision 就被自己的检查判成过期，
  导入与粘贴都不发命令、也不提示。已改为保存之后取基线；控制器测试替身的 `save` 原先只返回
  `true`、从不推进 revision，因此这条链路在测试里不存在，现按原生 `bump_revision` 补齐，并新增
  「导入带保存后的 revision」用例。
- 第二版仍有一处：基线取自渲染器当前画板，命令目标却是闭包里捕获的 `selected`。读剪贴板、选文件
  期间切了画板，就会拿新画板的 revision 去写旧画板。已改为目标画板显式传入，目标与当前画板不一致
  时不发命令并说明；粘贴与拖入循环同样受益。同期补上两条写入口：传输期间拒绝粘贴、导入前等笔迹
  队列清空。三条新用例都做过「去掉修复后失败」的对照。素材板相关测试 31 个文件、325 项通过，
  `npx tsc --noEmit` 通过。
- DDS 导入已改用 `into_rgba8()`，DDS 准备函数消费拥有型输入并在无需缩放时截断复用原缓冲区。
  新增 `trims_trailing_bytes_when_a_dds_needs_no_downscale` 覆盖不缩放路径的字节范围（与有效
  长度逐字节一致）。`cargo test pin_board --lib` 91 项通过，DDS 单元测试 14 项通过，
  `cargo fmt --check` 通过。逐像素对比 `into_rgba8()` 与 `to_rgba8()` 未单独写测试：两者的
  等价性属于 `image` crate 的契约，本地断言只能复述依赖实现。
- BC7 直接序列化到临时文件未实施。当前仍经过 `Vec<u8>`，本次未改变文件落盘和事务回滚路径，
  因此「直接写文件路径与内存序列化结果逐字节比较」一项不适用。
- `cargo check --lib` 通过。全屏拖动 GUI 手工验收未运行，待办见 `docs/planning/todo.md`。
- 导入期间画布改为临时只读（见问题四）：`interactionState` 新增 `transferLocked`，锁按钮与会话
  持久化仍只认用户锁定。素材板相关测试 31 个文件、321 项通过，`npx tsc --noEmit` 通过。
- 第三版补掉两处仍然靠代次或靠「恰好 clean」的地方。其一，`replaceAfterImageMutation` 还留着
  `beginLoad()`：它与 `selectBoard` 共用读取代次，用户在导入开始前点了另一块画板、装载还在飞时，
  这次切换会被判成过期、静默丢弃，画板不会换；`createText` 同样用代次判定写结果。两处都改为
  `boardId`（+revision）基线，`usePinBoardTransfers` 不再接收 `beginLoad`/`isLoadCurrent`。
  其二，只读标志原先在 `await strokeQueueRef.current` 之后才打开，等待期间画布仍可编辑，新画的
  一笔会排到队列尾巴之后，与导入撞同一个 revision；现改为先打开只读再等待。回收站操作会推进
  画板 revision，因此在传输期间与排序一样让路。两条新用例都做过对照：注入一次代次推进后
  「切换已开始装载」用例失败（`selected` 停在 1），把只读移回等待之后「笔迹先落地」用例失败。
  素材板相关测试 31 个文件、326 项通过，`npx tsc --noEmit` 通过。
- 第四版补掉账本漏记。`recordBoardRevision` 原先只在 `applyMutationResult` 里，而「命令成功但
  结果不贴回当前画布」（用户切走了、或期间重新装载过）会直接 `return`，跳过它：后端已经把画板
  推到新 revision，账本却停在导入前那个。revision 是 SHA-256，账本没有新旧比较，`resolveBoardRevision`
  又优先取账本，于是切回原画板时装载拿到的是旧值、并被写回账本，此后这块画板每次保存都被判
  「画板已被其他窗口修改」，直到进程重启——正是这批要消灭的失败，只是从「导入中切走」挪到了
  「切走再切回」。三条写命令（`replaceAfterImageMutation`、`createText`、`commitStroke`）改为在
  命令返回处就记账本，早于归属判断。同类：移入回收站与从回收站恢复都会换 revision 却不把新值
  交回前端，两处改用新增的 `forgetBoardRevision` 作废账本项。
- 测试替身同步修正：控制器测试的 `loadBoard` 原先直接采信查询结果、完全不读账本，账本漏记在测试
  里不可能暴露；现按 `activateBoard` 的规则先 `resolveBoardRevision` 再回写，并在 `beforeEach`
  清空模块级账本。新增三条用例：导入落在别的画板时账本推进、笔迹落在别的画板时账本推进、回收站
  换 revision 后账本作废。三条都做过「去掉修复后失败」的对照（分别报 `expected 'r1' to be 'r3'`、
  `expected 'r1' to be 'r3'`、`expected 'r1' to be 'missing'`）。素材板相关测试 31 个文件、329 项
  通过，全量前端 63 个文件、555 项通过，`npx tsc --noEmit` 通过。
- 已知残留（未处理）：命令已提交、回包还没到之间若发生一次装载，账本仍是旧值，`boardRevision !==
  revision` 这条防重放会失效，结果可能被贴进一份已经含它的视图（窗口在一次 IPC 往返内）。彻底
  消除要给 `applyMutationResult` 按 `itemId` 去重，本次未改。
- 本次优化减少可确定的重复缓冲区，不构成系统内存耗尽时的恢复保证。具体 OOM 分配点仍未确认。
