# 成品与真实性模块

## 上下文入口

- Artwork 级页面切换与跨作品跳转：`src/app/App.tsx`、`src/app/ArtworkWorkspace.tsx`；Library 只接收应用层转换后的导航目标。
- 发布 UI：`PublicationView.tsx`（发布页、取消发布与记录列表）、`RecordView.tsx`（只读记录）、`PublicationPreviewDialog.tsx`（质量预览对话框；缩放/滚动/拖拽在 `usePreviewViewport.ts`，局部图去抖与缓存在 `usePreviewTiles.ts`）；样式只读 `src/styles/authenticity.css`。
- 识别 UI：`IdentificationView.tsx`；发布页、识别结果与记录搜索共用的记录列表是 `RecordList.tsx`，发布、识别与只读记录共用的框选组件是 `RegionEditor.tsx`，放大镜是 `RegionLoupe.tsx` + `loupe.ts`；预览几何与局部图纯函数在 `previewViewport.ts`、`previewTile.ts`。
- 发布状态、预览、发布、导出与删除：`usePublicationController.ts`；识别预览、解码与记录搜索：`useIdentificationController.ts`；两者共用的活动任务取消状态机：`useAuthenticityOperation.ts`；共享签名配置与 PEM 规范化：`publicationStorage.ts`。
- 前端 DTO 与 Tauri 命令：`src/modules/authenticity/types.ts`、`api.ts`；`api.ts` 只由上述两个 controller 消费。
- 发布编排、签名后清单核对与失败回滚：`src-tauri/src/authenticity/publish.rs`；最终成品固化：`src-tauri/src/authenticity/artifact.rs`（`store_final_artifact`）。
- 渲染与预览：`src-tauri/src/authenticity/rendition/`（`mod.rs` 配置归一化、缓存令牌与图片工具，`cache.rs` 会话缓存与淘汰，`render.rs` 合成、编码与缓存写入）与 `src-tauri/src/authenticity/preview/`（`quality.rs` 质量预览、`tile.rs` 高清局部、`thumbnail.rs` 固定尺寸缩略图）。
- 识别：`src-tauri/src/authenticity/decode.rs`（C2PA 回读、TrustMark 区域解码与候选合并）；导出与大小估算：`export.rs`、`estimate.rs`；复制与不覆盖发布：`file_ops.rs`；整文件 SHA-256 与首尾采样统一在 `src-tauri/src/digest.rs`，由认证、备份、清理与模型校验共用（`sha256_reader` 带取消检查，`sha256_reader_without_cancel` 供没有取消通道的调用方使用）。
- C2PA 和 TrustMark 实现：`src-tauri/src/authenticity/c2pa.rs`、`trustmark.rs`。
- 成品、配置、导出记录和全库匹配：`src-tauri/src/authenticity/repository.rs`；成品/发布/路径布局：`publication_repository.rs`。
- 强制发布检查点和共享运行锁：`src-tauri/src/app/usecases/authenticity.rs` 调用公开
  `backup::ensure_checkpoint` 后进入认证服务；跨领域的进入/取消/发布命令适配器在
  `src-tauri/src/app/workflows.rs`，单领域的发布状态、记录搜索、预览、导出、估算与识别经由
  `app/usecases/authenticity.rs`，`authenticity/commands.rs` 只保留参数与路径授权校验、
  命令调度和错误转换；认证模块不导入 backup 或读取 `chunk_file/`。

当前批次状态见 `docs/planning/current-handoff.md`，未完成事项见 `docs/planning/todo.md`。

## 发布状态

分支必须先有一个 head 才能进入发布状态。用户选择最终成品后，发布 use-case（`src-tauri/src/app/usecases/authenticity.rs`）在统一备份运行锁内完成以下步骤：

1. 把当前 head 物化并标记为强制检查点。
2. 流式复制最终成品到临时文件，同步并计算 SHA-256；正式发布前先在 `pending_file_cleanup` 登记带哈希的仓库文件意图。
3. 以不覆盖方式发布文件，在事务中确认 head 未变化、插入唯一 `final_artifacts` 行，并原子移除清理意图；中途失败或进程退出时由清理队列回收孤儿文件。

最终成品存在后分支停止提交和自动调度，历史中的发布节点不能被删除或精简。用户可在二次确认后解除发布状态；命令在统一运行锁和 SQLite 事务内登记仓库内最终成品与认证副本的待清理项，删除认证记录和该分支保存的认证配置，再解除分支发布元数据。登记前先核对磁盘内容与记录中的 SHA-256：一致才进入待清理队列；文件已被替换或已不存在时不登记、原样留在仓库里（日志记一条 `[cleanup] retained`）。**这类保留文件由设置页「空间」页的垃圾文件扫描负责发现**：`ArtifactReferenceInventory::scan_candidates` 报告 `artworks/<artwork>/artifacts/<branch>/` 的直属普通文件与其中 `certifications/` 的直属普通文件，原因分别是「最终成品副本未被引用」与「认证副本未被引用」；仍被成品或认证记录引用的副本由扫描的引用反查自动排除，崩溃残留的 `.tmp*` 暂存文件与用户手工改名的副本同样能被列出。候选受 30 分钟宽限期约束，刚被替换的副本不会立刻出现。取消发布本身仍然成功，首次导出的 JPG 属于用户发布产物，始终保留在原路径。仓库文件清理失败项保留并返回 UI 重试，之后分支恢复提交和调度。

## C2PA 与 TrustMark

C2PA 是每次认证导出的强制基础，不能关闭。发布版固定输出 JPEG，并包含：

- `com.lilith.artworks.claim` 自定义声明；
- `stds.schema-org.CreativeWork`；
- 最终成品的 `parentOf` ingredient；
- `c2pa.transcoded` action；
- 启用 TrustMark 时的 `c2pa.soft-binding` 和 `c2pa.watermarked` action。软绑定区块在清单定义里声明，写入时按规范编码为 CBOR 字节串；区域只带 `name` / `identifier`，不写 0.91 起废弃且无法从 CBOR 反序列化的 `role`。

TrustMark 可关闭。启用时使用 Q/BCH_SUPER 模型和 40 位二进制 ID，只在用户框选的最多 8 个矩形区域内嵌入，强度范围为 0.50 到 1.50；没有框选区域时自动降级为仅 C2PA。模型文件不可用时 UI 也强制降级为仅 C2PA。模型变体和编码/解码模型 SHA-256 由后端读取后显示，不在前端写死。私钥只存在于单次命令内并用 `Zeroizing` 包装，不写入配置、数据库、localStorage 或日志。

**小选区水印警告**：编码前按每个选区在 rendition 上的像素边界判定（`trustmark::region_bounds`，与 `encode_regions` 共用同一套换算，起点 `floor`、终点 `ceil`）；任一边长小于 `WATERMARK_MIN_STABLE_EDGE = 256` 时，发布结果（`PublishResult.watermarkWarnings`，由 `publish::publish` 直接返回）回传结构化警告（区域序号、rendition 像素边长、阈值）并写一行 `log::warn!`。前端在框选时就地提示（按源像素尺寸=rendition 像素尺寸即时算出），并在发布结果区显示后端返回的同一警告。这是提示不是错误：发布照常成功。阈值 256 取实测最小稳定边长（见 `docs/guides/stress-test-evidence.md` 的「认证（G 组）」），
是降低风险而不是保证——更大的选区或更平滑的内容仍可能失败，C2PA 声明与本地记录匹配始终不受影响。

**模型完整性**：两个随包 ONNX 文件（`encoder_Q.onnx` / `decoder_Q.onnx`，约 62 MB）的 SHA-256 固化为 `authenticity/state.rs` 的常量，与 `src-tauri/resources/models/README.md` 记录的值一致。首次需要模型时（`model_files_ready` / `model_info` / `with_engine`）读一次摘要并缓存结论；文件缺失或摘要不匹配时 `model_files_ready` 为假、`with_engine` 直接拒绝加载并给出明确错误（指明是编码器还是解码器），不再静默加载被替换的模型。缓存意味着运行期间替换文件要到下次启动才被发现，与引擎只初始化一次的语义一致。`pinned_digests_match_the_shipped_models` 单测把常量与本仓 `resources/models` 的实际文件对齐，换模型忘记更新常量会在提交前失败；**换模型时必须同步更新这两个常量与该 README**。模型目录只从随包资源目录解析，不保留编译期 `CARGO_MANIFEST_DIR` 回退路径——开发机路径不应进入发布产物，也不该让「模型是否被替换」多一个不可预测的落点。

签名流程先在目标目录生成临时 JPEG，再写 C2PA 并回读验证。只有回读到 manifest 后才计算哈希并登记外部输出与仓库副本的清理意图；两个文件都以不覆盖方式发布，`certification_records` 事务提交时原子移除意图。数据库失败、文件步骤失败或进程中断留下的文件由队列立即清理或在下次启动时重试。

正式签名前必须先生成质量预览。预览从仓库内最终成品重新执行与发布相同的透明背景合成、TrustMark 区域编码和 JPEG 质量编码，完整 JPEG 写入当前进程的仓库 `temp/authenticity-preview-<session>/` 会话缓存以取得真实输出大小，IPC 只返回最长边不超过 2400 px 的导出缩略图和原图缩略图作为基础层与首屏。界面显示原始像素尺寸，缩放以源像素为基准（100% 即一个源像素对屏幕上的一个 CSS 像素），缩略图只是放大前的底图；只要缩略图被放大（显示尺寸超过缩略图本身），界面就通过 `preview_authenticity_tile` 按可视区域向源分辨率请求高清局部：`source` 为 `compressed` 时裁剪缓存的无签名 JPEG（令牌格式、矩形范围与解码资源预算都在后端校验），为 `original` 时按分支解析受控成品路径裁剪仓库最终成品。裁剪块只缩不放，输出边长按局部在屏幕上的显示尺寸给出（上限 4096 px），因此放大后是真正的 1:1 源像素，而不是插值放大的缩略图；局部统一编码为无损 PNG，因为预览的用途就是观察 JPEG 与 TrustMark 造成的损失，若再按有损 JPEG 回写一次，界面会叠加并非成品本身带来的压缩痕迹。局部去抖后叠加在基础缩略图上，按「来源 + 矩形 + 分辨率」做客户端缓存（上限 12 块），并且只有与当前对位一致的局部图才会渲染。缩略图未被放大时直接显示缩略图就已经是 1:1 或更好，不请求局部。同一个 `preview_authenticity_tile` 也服务框选放大镜：除 `compressed`（缓存的无签名 JPEG）与 `original`（分支最终成品）外还支持 `external` 源，携带已授权的外部图片绝对路径，由前端按源像素网格分块取用并缓存。读取前必须先把文件 SHA-256 与 `final_artifacts.source_sha256` 对照。C2PA 只写元数据且不重新编码像素，因此在用户确认并选择输出路径后才执行。自动生成的 TrustMark ID 会随预览回填，后续正式发布复用同一 ID；该 ID 只属于当前分支的一次待发布操作，切换分支、关闭 TrustMark 或发布成功后立即清空。

质量预览会在当前进程的仓库 `temp/authenticity-preview-<session>/` 会话目录缓存无签名 JPEG，并返回缓存 token 与渲染/编码耗时。会话内每写入一份新缓存就按修改时间淘汰一次：先只留最近 16 份，JPEG 总字节超过 512 MiB 时继续从最旧的删（同名元数据 JSON 只有几百字节，不计入），`.jpg` 与同名 `.json` 成对删除；淘汰失败静默忽略，当前正在使用的那份总是最新、不会被删掉。token 由最终成品 SHA-256、分支和全部像素影响参数、TrustMark ID 绑定；发布命令只有在 token、缓存元数据、JPEG 摘要/尺寸和最终成品 SHA-256 全部重新核验通过时才复用，否则删除失效缓存并回退重算。缓存不作为仓库记录或外部输出，签名失败时不会被当作成品发布。发布结果另外返回无签名成品是否命中缓存、重算耗时和 C2PA/时间戳签名耗时，供界面显示阶段状态与诊断信息。

质量预览和签名发布共享单一认证活动任务；前端可通过 `cancel_authenticity_operation` 请求取消，切换分支或离开发布页也会请求取消旧任务。质量预览运行时显示独立的“正在生成”状态和取消动作，手动取消只有在任务实际以取消结果结束后才通过全局操作提示报告“质量预览已取消”，不会把刚发出的请求或正常完成误报为已取消。图像打开、缩略图、背景合成、TrustMark、JPEG 编码、缓存发布、C2PA 签名、回读和摘要之间都检查取消；TrustMark 推理、单次图片编解码和 C2PA SDK 的本地调用无法在函数内部强制中断，因此取消延迟取决于当前阶段，并在下一边界生效。取消发生在缓存发布前时不留下缓存文件，发生在外部输出发布前时由临时目录自动清理；一旦清理意图已提交并开始原子发布，流程会完成数据库收尾或既有失败恢复，不在中间中断。

RFC 3161 时间戳请求使用无重定向客户端，单次硬超时为 30 秒；等待期间每 100 ms 检查取消。取消后签名命令立即停止等待，独立网络请求最多继续到自身 30 秒超时，但不持有私钥且不能发布文件或写入记录。未配置时间戳 URL 时不启动网络请求。

所有认证图像在真正解码前先读取图片头并统一检查资源预算：单边最多 32768 px、总像素最多 300 MP，解码器同时分配预算为 1.5 GiB；16K 图像约 268 MP，属于允许范围。不按压缩文件字节数拒绝输入，因此 100 MB 以上的正常图片不会仅因文件大而失败。普通发布、记录与识别预览只通过 IPC 返回最长边 1600 px 的 PNG 缩略图。透明背景合成直接遍历源像素，不再额外生成一份全图 RGBA；完成合成后立即释放源解码图，大小预估使用计数写入器而不保留完整 JPEG 字节。工作区只挂载当前活动的历史、发布或识别页面，离开页面会释放对应 controller、base64 和浏览器解码图。

## 导出记录与识别

当前版本仅支持 ES256、ES384 和 Ed25519 C2PA 签名。PS256 因 `c2pa` 原生加密依赖链中的 `rsa` 安全公告被同时从界面与后端校验中禁用；绕过界面提交原生命令也会在读取签名材料前被拒绝。

每条导出记录固定关联分支、发布节点和最终成品，保存时间、首次输出路径、仓库内认证 JPG 副本、大小/SHA-256、内容声明、TrustMark ID、范围 JSON、C2PA manifest JSON 和验证状态。记录 ID 在签名前生成，并始终写入 `com.lilith.artworks.claim.recordId`；因此关闭 TrustMark 的仅 C2PA 发布也能稳定回查本地记录。所有记录必须有仓库副本，查看和再次导出只读取该副本并先核对 `output_sha256`，不依赖首次输出路径；缺失、损坏或被替换时明确拒绝。再次导出在后端使用不覆盖发布，目标已存在时明确拒绝。记录可按 ID、TrustMark ID（`watermark_id`）、标题、创作者或首次输出路径搜索。

单条记录可以在记录查看页的“更多记录操作”菜单中通过“删除本记录”删除，经应用内二次确认后由 `delete_certification_record` 执行：命令先解析记录所属分支并取得独占运行锁，在事务内为仓库副本登记带哈希的清理意图，再删除记录行并立即执行清理；哈希不匹配等清理失败会进入共享待清理队列并在界面提供重试。首次导出的 JPG 始终保留在原路径。删除记录不影响分支发布状态与最终成品；分支的全部记录仍只能通过“取消发布并删除本地数据”整体清除。

签名完成后的回读采用 fail closed：必须存在 active manifest，验证状态必须是 `Valid` 或 `Trusted`（当前上下文不配置信任锚，实际只会出现 `Valid`），并逐项核对本次 record ID、TrustMark ID（启用时）、标题、创作者、权利声明和认证内容，任一不匹配都不会发布或写入记录。设置页全库完整性扫描会对已有认证仓库副本重复 SHA-256、C2PA 验证状态和数据库声明核对。

**验证口径**：`c2pa` 的 `Reader` / `Builder` 统一使用一个只验证签名与声明、不验证 CA 信任链的 `Context`（`verify.verify_trust = false`、`verify_after_sign = false`）。证书由用户自己提供，通常不在公共信任列表里；0.91 把 `signingCredential.untrusted` 判为失败，沿用默认值会让所有自管证书签出的清单变成 `Invalid`。同时 `Store::from_context` 会清空内置 EKU 列表，因此上下文里显式补回 C2PA / 文档签名等允许的 EKU OID。签名后的把关仍由 `validate_signed_manifest` 完成：回读必须是 `Valid` 且全部声明逐项匹配。界面和记录里的 `Valid` 只表示「签名完整、声明匹配」，不表示 CA 信任。

**旧清单只读兼容**：`c2pa 0.90` 及更早把 `c2pa.soft-binding` 的 `value` 写成 CBOR 文本串（`1*<40 位 ID>`），而规范要求字节串；`0.91` 起严格解析会把整条清单判为 `claim.malformed`。当前依赖是 `c2pa 0.91.10`，新写出的软绑定是字节串；`authenticity/legacy.rs` 只为 0.90 及更早的清单保留只读识别：直接解析 JPEG 的 APP11/JUMBF，只取 `com.lilith.artworks.claim`、`c2pa.soft-binding` 与 claim 的 `dc:title`，不验签、不解码图片、不读签名盒；段数、字节数、盒数、CBOR 深度与条目数都有上限，任何结构异常都按「不是旧清单」处理。回退必须同时满足两点：严格读取器读不出，或读得出但把软绑定判为 `claim.malformed`；并且旧格式解析确实找到软绑定为文本串、带合法 `recordId`（或 40 位 TrustMark ID）的本应用 claim 断言。结果状态固定为 `LegacyUnverified`、附带 `lilith.legacy_format` 说明，`validation_accepted` 恒为 false：发布回读不接受旧格式；全库完整性扫描只在仓库副本 SHA-256 与数据库声明都核对通过时才接受它，因为「字节与登记一致 + 声明一致」不依赖签名。软绑定值是字节串时说明已经是规范写法，旧格式解析主动返回 `None`，把错误交回严格读取器；软绑定缺失的清单也不按旧格式降级。

`src-tauri/tests/fixtures/authenticity/` 保存约 40 KB 的公开测试专用 ES256 凭据、128 x 128 源图、真实 C2PA/TrustMark 签名图、覆盖字节被篡改的签名图，以及一份冻结的 `legacy-0.90-trustmark.jpg`（0.90 写出的 tstr 软绑定）。定向 Rust 测试使用生产回读、TrustMark 模型解码与发布校验函数，固定覆盖合格状态、像素水印与 C2PA 中的 record ID/TrustMark ID/全部声明匹配，以及文件替换、C2PA 无效状态和声明不匹配的 fail-closed 行为；旧格式夹具另有独立测试覆盖字段读取、缺断言、字节串（新格式）、CBOR 炸弹与畸形盒。`legacy-0.90-trustmark.jpg` 不得用 `regenerate_c2pa_fixtures` 重签，否则旧格式回归会失去样本；fixture 私钥不得用于生产。

**0.4 现状**：认证配置、记录与成品随作品库搬进 `artworks/<id>/artwork.sqlite3`，根库只保留可
重建的 `certification_index`；发布页命令与请求 DTO 显式携带 `artworkId`，`publication_target`
校验分支属于该作品，成品预览、记录预览/导出/删除、大小估算与局部图都按同一作品打开。作品
标题与回收站状态是根库事实，作品库里没有 `artworks` / `library_nodes`：默认配置的作品标题、
记录查询里的作品标题都由调用方从根库取好后传入，`publication_target` 先查根库再查作品库，
不在作品库连接上 JOIN 根表。识别搜索与解码保持跨作品，只带查询或标识符，数据来源见下一节；
识别算法、C2PA/TrustMark 校验口径与外部图片授权规则不变，计划正文见
`docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`。

识别始终读取 C2PA；严格读取器读不出、或把旧软绑定判为 `claim.malformed` 且确认是本应用旧格式时，回退到只读兼容解析（见上），结果状态明确标为 `LegacyUnverified` 而不是「已验证」。模型不可用时只读取 C2PA 清单，不打开整图，模型可用时还会对整图或用户框选区域解码 TrustMark（区域解码接收拥有的解码图，裁剪后释放原图，不再复制整幅图）。整图解码对小区域水印可能检不出，框选与嵌入区域一致时命中率更高；识别页空状态也写明这一限制，不承诺整图必检出。候选匹配分别使用 C2PA `recordId` 与解码出的 TrustMark ID 查询全库索引；旧 C2PA 记录没有 `recordId` 时回退使用声明中的 TrustMark ID。两组结果按记录 ID 去重并保留 `c2pa` / `trustmark` 证据来源，冲突时同时显示两个通道的候选，不把任一候选自动判为可信。点击候选会切换到所属 Artwork、发布分支并高亮具体导出记录。模型解码本身不等于真实性认证，必须结合 C2PA 验证状态和本地记录判断。

## v7 投影索引

拆库后 `final_artifacts` 与 `certification_records` 留在作品库，根库只保留可重建的
`certification_index`（记录 ID、作品/分支 ID、水印 ID、记录标题、创建者、输出路径、输出字节、
校验状态与创建时间）。发布、删除记录或删除/替换成品时，作品库在同一事务里由触发器写入
`pending_projection`；`src-tauri/src/projection.rs` 按序号幂等地 upsert 或删除根库投影，
成功后清除待处理行。投影失败不影响发布事务，待处理行保留到下次打开作品、启动重放或后台修复。

识别页的记录搜索只查根库 `certification_index`，join `library_nodes` 与 `branch_index` 取
作品标题、分支标题与作品回收站状态（`trashed_ms`），上限 100 条；返回的是投影级摘要，
不含 C2PA manifest、区域或认证副本路径。回收站里的作品仍可搜到，摘要带 `artworkTrashed`，
列表在作品标题旁标注「作品在回收站」，不从可搜范围里剔除。v6 单库没有投影表，搜索直接查
`certification_records`，回收站标记另查 `library_nodes`——这张表拆库后不在作品库里，两段查询
不能合并。按记录 ID / 水印 ID
解码时先查投影命中候选，再打开所属作品库取完整记录；作品库不可读
时保留投影级信息并标记 `detailsAvailable = false`，界面提示完整详情暂不可用；投影指向的
记录已不存在时同样保留投影级候选并标记 `detailsAvailable = false`，读路径不删除投影行，
陈旧行由删除记录时的 outbox 重放或「重建索引」清除。投影未命中不自动全库扫描：识别页提供“重建索引”手动入口，由全仓前台
长任务清空并逐作品回填，单个作品库不可读时跳过并在结果里指名；该入口只改根库投影，不改作品库。

## 命令

```text
enter_branch_publication
get_branch_publication
cancel_branch_publication
publish_branch_artifact
decode_authenticity
search_certification_records
rebuild_certification_index
preview_authenticity_image
preview_branch_artifact
preview_branch_artifact_output
preview_authenticity_tile
stage_authenticity_input
preview_certification_record
export_certification_record
delete_certification_record
estimate_authenticity_output_size
cancel_authenticity_operation
```

发布作用域命令（进入/读取/取消发布、成品与记录预览、大小估算、局部图、导出与删除记录）都同时携带 `artworkId` 与分支/记录 ID；`preview_authenticity_tile` 只在原始成品源上要求作品 ID（压缩源按预览缓存令牌取图，外部源仍只要已授权路径）。`decode_authenticity`、`search_certification_records`、`preview_authenticity_image` 与 `stage_authenticity_input` 保持跨作品，只收查询或标识符。

## 数据版本

认证记录的 `stored_path` 为非空约束，每条记录都必须有仓库内 JPG 副本；DTO 和界面不暴露冗余的 `contentStored` 状态。共享待清理队列处理发布创建失败和取消发布的数据库/文件边界；取消发布只清理仓库拥有、且内容仍与记录摘要一致的文件，不清理首次导出路径。

## 前端交互约定

- Authenticity 不直接导入 App、Library 或 History。应用层传入只含 `id`、`title`、`headHistoryId` 的认证分支视图，注入清理重试，并把认证记录转换为 Library 导航目标。
- `usePublicationController.ts` 与 `useIdentificationController.ts` 是 `authenticity/api.ts` 仅有的消费者；`PublicationView` 与 `IdentificationView` 只渲染控制器状态，不自行调用命令。发布状态、成品预览、记录预览、大小估算、识别预览/解码与记录搜索分别使用共享 `useRequestEpoch` 的请求代次，分支或输入变化后旧响应不会回填当前页面；导出与删除记录的 busy/错误走共享 `useAsyncOperation`，错误先接到统一提示通道再原样抛给调用方。质量预览与签名发布共享 `useAuthenticityOperation` 的活动任务生命周期：取消请求先被接受、任务随后结束时由任务收尾报告「质量预览已取消。」/「签名发布已取消。」；任务先于取消请求结束时由取消入口报告同一条提示，正常完成不会误报为已取消。
- 取消发布与删除记录的确认弹窗统一走共享 `ConfirmDialog`，模块内不再有手写的同类弹窗标记；两个入口的文案、危险样式与页脚布局由共享组件决定，两者都走滑动确认。两者都是一步到位的短操作、底层没有取消检查点（`app/workflows.rs` 在共享运行锁内一次事务 + 一次清理重放），因此**确认后立即关窗**，不把弹窗留在运行态：共享控件的 `busy` 契约规定，不可中断的操作不应提供「取消操作」入口，否则就变成点了不生效的假取消（见 `docs/architecture/overview.md` 的「前端共享控件」）。
- 当前分支由 `ArtworkWorkspace` 统一持有；历史页和发布页共用同一选择，任一页面切换分支都会同步到另一页面。发布、进入发布和取消发布后刷新 Artwork 工作区分支数据，发布状态与当前内容保持同步。识别/搜索结果跳转携带单调递增的导航代次；即使目标仍是同一 Artwork 或同一记录，也会重新切到发布页并选择目标分支，同时保留已经加载的分支列表。
- 工作区分支数据有两条来源：历史页回调，以及应用层在「活动视图不是历史页且当前作品的分支尚未加载」时发起的工作区摘要读取（`src/modules/history/useArtworkSummary.ts`，同样只消费 `history/api.ts`）。因此直接以发布/识别视图进入不再依赖历史页挂载：加载期间发布页显示「读取分支历史…」并禁用分支选择，失败时显示内联错误与重试入口；只有加载完成且确实没有分支时才显示「此 Artwork 尚无分支。」。跳转携带的 `branchId` 在摘要到达后被保留，只有该分支已不存在时才回退到首个分支。
- 发布元数据、成品预览和大小估算使用各自的 latest-request-wins 请求代次；分支切换后旧请求不得覆盖新分支状态。发布元数据成功后立即进入已发布视图，成品预览独立加载和重试；预览缺失、损坏或被替换时不得隐藏发布状态、导出记录或取消发布入口。发布命令发出前再次确认当前选择、配置、最终成品和已加载发布状态属于同一分支。
- PEM 私钥仅以密码输入控件接收，并且发布完成后清空，不写入共享配置。
- 发布命令先按正式编码参数生成质量预览缩略图；预览层提供返回调参和直接签名发布，参数改变后再次生成会替换旧预览。
- TrustMark 仅在存在框选区域时启用；首次完成框选自动启用，清空全部区域自动关闭。
- JPG 质量、预估大小和透明背景色位于 TrustMark 之前；TrustMark 区明确提示在左侧图片拖动框选区域，避免把开关误解为唯一入口。
- 点击导出记录进入只读查看模式。查看页复用发布编辑页的左右分栏和图片预览结构，显示锁定字段、框选范围、发布节点、文件摘要和 C2PA 报告，并提供再次导出、删除记录和明确的退出入口；任何认证参数均不可编辑。删除记录收纳在“退出查看”右侧“更多记录操作”二级菜单中，菜单项为“删除本记录”，使用共享 `ConfirmDialog` 的点击确认，成功后退出查看并刷新分支记录列表。
- “取消发布并删除本地数据”收纳在页头“更多发布操作”二级菜单，使用共享 `ConfirmDialog`，其最终动作由滑动确认控件承担（不可逆，见 `docs/architecture/overview.md` 的「前端共享控件」）；确认后删除仓库内最终成品、全部认证记录、仓库副本和保存配置，但保留记录指向的首次导出文件。
- 识别区域支持撤销并恢复整图识别；识别结果继续提供匹配记录与记录搜索。
- 识别页支持把外部图片拖入左侧预览面板导入：前端用 `FileReader` 读取原始字节，经 `stage_authenticity_input` 落到系统临时目录（仓库之外）并加入 filesystem scope，再走与文件选择器相同的外部图片预览与识别流程；只接受 PNG、JPEG、WebP、TIFF，拖放失败以统一操作提示报告，拖放期间显示覆盖提示。应用层统一取消窗口级 `dragover`/`drop` 默认行为，避免拖入文件时 WebView 导航到该文件。
- 拖放暂存的落盘目录是 `%TEMP%/lilith-artworks-drop-<UUID>`（`authenticity/drop_stage.rs`），生命周期三条：首次落盘才创建；进程退出（确认退出与兜底强退都算）时整目录删除；进程被强杀留下的目录由下一次启动按 10 分钟宽限期清扫。清扫只认「前缀 + 合法 UUID」的目录名，手工放在系统临时目录里的同名条目不动。因此暂存目录不会随启动次数静默累积。
- 图片预览、识别和记录搜索各自使用共享 `useRequestEpoch` 的请求代次丢弃乱序响应；识别 busy 与记录搜索 busy 独立，后台搜索不会解除或阻塞正在进行的图片识别。
- 发布预览和识别预览的文件标题栏使用固定内容高度，图片舞台独占剩余空间；超大分辨率图片不能拉高标题栏。
- 只读记录中的输出路径、Manifest 标签和 SHA-256 允许完整换行，不用省略号隐藏校验信息；窄布局下危险区改为纵向排列，长 Artwork 标题在操作按钮前省略。
- 警告文本使用主题变量，在浅色与深色主题分别保持可读对比度。
- 框选坐标只相对 `object-fit: contain` 后的实际图片矩形归一化；舞台留黑不进入坐标。图片显示矩形由 `ResizeObserver` 随窗口尺寸同步更新，标签禁用文本选择。识别页开始新拖动时立即清除唯一旧框，并在有效拖动完成后写入新框。
- 发布页与识别页的框选（`RegionEditor`）在指针悬停到图片上时显示放大镜（`RegionLoupe`）：镜片以指针所在源像素为中心、相对主视图固定 3× 放大，取样跨度按主视图显示比例反比缩放（= 镜片边长 /（3 × 显示比例）），因此始终覆盖源图的固定比例，大画布不会被过度放大，十字准星标出精确落点（镜片为 1:1 或放大时另显示像素框），镜片跟随指针并在舞台边缘翻转到另一侧；覆盖层 `pointer-events: none`，不参与命中测试、也不改变归一化坐标语义，只读记录视图不显示放大镜。
- 放大镜是无缝的：镜片内容用 canvas 绘制，指针移动只重绘、**不产生任何请求**，因此不存在「一移动就重新加载」。像素按优先级取用——覆盖当前窗口的**源分辨率瓦片** → 本页已加载的**整幅降采样底图**（预览缩略图）→ 底色。瓦片边长取「至少 512 源像素、窗口更大时按窗口的 1.25 倍放大」（源图更小时退化为整幅），保证窗口恒被完整覆盖；输出边长取该格在镜片内的显示尺寸（含设备像素比），上限为源分辨率与 1024 px，因此大画布下镜片是缩小取样、按显示分辨率传输而不是源像素，缩小后的瓦片用平滑取样，指针停留 120 ms 后取当前格、再停留 400 ms 预取四个相邻格，按「来源 + 格子 + 输出边长」缓存（上限 12 块，按插入顺序淘汰、命中不重排），切换来源时清空；底图保证镜片在瓦片到达前立即出画，因此从不出现加载状态或空白。瓦片通道是 `preview_authenticity_tile`：发布页的源是分支最终成品（`original`，按 branchId 解析受控路径），识别页的源是待识别图片（`external`，携带绝对路径，与 `decode_authenticity` 共用同一条 `ensure_dialog_authorized` 授权检查，并在 `preview::tile` 内做仓库边界与源矩形范围校验）。
- PEM 私钥非空检查在生成质量预览时进入统一操作提示，不常驻显示独立警告行，也不因输入为空而禁用预览按钮。
- 质量预览生成前先检查标题、创作者、证书链和 PEM 私钥；图片超出视口时显示导航小图，可点击或拖动视口框快速定位。
- 质量预览没有独立的“适应”模式：缩放始终是数值且以源像素为基准（显示尺寸 = 源像素 × 倍率，100% 即 1:1），初始值由画布尺寸与源图尺寸算出的适应倍率决定（画布尺寸尚未测得时退化为 1），画布拖拽从打开预览起即可用；普通滚轮用原生非被动监听按滚轮增量平滑缩放（鼠标滚轮约 10%/格，触控板保留更细粒度），工具栏按钮按 10% 比例步进；缩放时保持鼠标指向的图像位置，放大后通过画布拖拽或导航小图定位，不显示滚动条。“适应窗口”只把数值缩放重置回当前适应倍率，并在画布尺寸变化时自动跟随。
- 质量预览在导出图和原始成品之间切换时保留当前数值倍率，允许在放大状态下往返对比同一位置。
- 质量预览的高清局部只在缩略图被放大时请求（显示尺寸超过缩略图本身；缩略图未被放大时直接显示缩略图即为 1:1 或更好）：矩形按当前可视区域换算到源像素并带 25% 边距，起点向下吸附、终点向上吸附到「可视跨度 × 25%」的格宽（吸附后的矩形一定仍覆盖可视区域），因此小幅平移落在同一格内、复用同一块局部而不是每移动一个像素就重新请求；`maxEdge` 取局部在屏幕上的显示尺寸（上限 4096 px）让后端把裁剪块缩放到正好一源像素对一屏幕像素，去抖 180 ms 后请求，请求经 `usePublicationController.previewOutputTile` 发出——`compressed` 绑定本次预览的缓存 token、`original` 绑定当前分支，对话框只提交来源与矩形、不自行拼命令参数；响应按请求代次丢弃、结果按「来源 + 矩形 + 分辨率」缓存（上限 12 块，按插入顺序淘汰）。局部图按源矩形百分比叠加在缩略图上，定位必须通过内联 `style` 下发（把定位对象当作 props 展开会让它退回静态位置、掉到基础图下方）；只有 key 与当前对位一致的局部图才渲染，因此平移或缩放时不会残留错位的旧局部图，切换导出图/原图时按来源区分，请求失败静默回退到缩略图。签名发布进行中不发起新请求，但保留已加载的局部图。
- 仓库最终成品预览和大小估算只接收分支 ID，由后端解析受控路径；发布与再次导出目标拒绝仓库内部路径。文件选择器打开的最终成品、证书、外部预览/识别图片和输出目标会进入临时 filesystem scope；拖入的待识别图片由 `stage_authenticity_input` 落到系统临时目录后同样加入 scope，因此后续预览与识别仍走同一条授权检查。原生命令同时核验 scope 和仓库边界；应用重启后 scope 清空，证书等外部路径必须重新选择。filesystem 插件未向前端授予读写命令权限。
- 路径授权来源（`authenticity::ensure_dialog_authorized` 的 scope 参数）是**可注入的**：GUI 侧实现是 `window.fs_scope()`，开发/验证期的无头入口实现是一个只允许工作区之内路径的显式作用域。两条实现都要求路径被显式授权、都拒绝空路径，不存在可关闭该检查的开关；GUI 侧的判断与文案与重构前逐位一致。
- 界面文案从 `src/shared/i18n` 的 `t` / `useT` 读取，key 位于 `locales/zh-CN/authenticity.json`（共享确认控件与公共操作在 `common.json`）；发布/识别记录与操作提示中的日期时间统一用 `formatDateTime(ms, locale)` 并由 `useLocale()` 提供 locale。后端返回的 `UiText` 经 `translateUiText` 按当前语言渲染，不再由页面自行拼中文错误文案。

## 可靠性不变量与覆盖

认证模块的安全边界与可靠性承诺，由自动化压力测试（`stress_authenticity`，随 Windows CI 运行，见
`docs/guides/validation.md`；逐组结果与场景编号见 `docs/guides/stress-test-evidence.md`）以独立进程
调用真实可执行文件验证：

| 不变量 | 证明场景 |
| --- | --- |
| 16K 源图（16384×16384，约 2.68 亿像素）的解码 + TrustMark 编码 + C2PA 签名峰值内存不超出声明的 1.5 GiB 解码预算量级；渲染 / 编码 / 签名各阶段耗时被记录，无超时与挂起 | G1、G2 |
| 渲染 / 编码 / 签名任一阶段取消都不留下半成品：无输出文件、输出目录无残留临时产物、认证记录数为 0；`cancel-publication` 后仓库内成品与记录被清除，仓库重开可用 | G3 |
| `decode-authenticity` 能读回 C2PA 声明（record ID、标题、创作者、权利声明）与 TrustMark 绑定并与本地记录一致，候选带 `c2pa` + `trustmark` 两条证据 | G4 |
| `scrub` 覆盖最终成品与认证仓库副本的摘要比对：替换副本字节后校验失败（「已损坏或被替换」），证明是真实比对而非计数 | G5 |
| 小选区水印警告如实回传：任一边小于 256 px 的选区各返回一条警告（含 rendition 像素边长与阈值），不小于 256 px 的选区不产生警告，发布不因警告失败 | G6 |
| 路径授权来源可注入，但两条实现都要求路径被显式授权、都拒绝空路径，不存在可关闭该检查的开关；无头进程只授权工作区之内的路径 | 复用同一条检查（`ensure_dialog_authorized`） |
