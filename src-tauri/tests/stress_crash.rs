//! B 组：跨进程强制退出。
//!
//! 发布顺序是「先发布文件、后提交数据库」，因此崩溃点落在两者之间必然产生孤儿文件。
//! 这类缺陷只能靠真实进程被杀来暴露，且必须验证「重开可用」而不是「重开不报错」。
//!
//! 干预方式：测试以逐检查点闸门（`--cancel-on-stdin`）启动真实可执行文件，进程在到达
//! 目标检查点时**阻塞**，测试随即 `Child::kill()`（Windows 等价 `TerminateProcess`，
//! 不运行任何清理）。因此强杀落在确定的代码位置，不依赖 sleep、不与进程赛跑。
//!
//! 断言只用「进程被杀」这一事实与「新的无头进程返回的 JSON / 磁盘事实」：
//! `verify`（迁移 + `integrity_check` + 外键 + 语义校验）、`scrub`（逐块摘要链）、
//! `cleanup`（清理队列重放），以及随后重跑同一命令必须成功。
//!
//! 覆盖压力测试计划 `docs/planning/archive/plans/2026-10-04-stress-test.md` §11.1
//! 的「损坏文件的恢复路径」中的崩溃窗口部分。
//!
//! 运行：`cargo test --features headless --test stress_crash`

// 只在启用 `headless` feature 时编译。理由见 `tests/stress_support/mod.rs` 顶部说明。
#![cfg(feature = "headless")]

mod stress_support;

use std::{fs, path::PathBuf};

use serde_json::json;
use stress_support::*;

/// 投影重放强杀窗口的重复次数：注入点固定（检查点闸门 + 阶段名），因此重复是为了
/// 证明不依赖时序运气，而不是抽样。
const PROJECTION_CRASH_REPEATS: usize = 20;

/// 搜索命中的节点 ID 清单（按返回顺序）。投影重放不影响搜索结果集，用来做前后比对。
fn search_ids(fixture: &ArtworkFixture, query: &str) -> Vec<String> {
    let outcome = fixture.command("search").arg("query", query).finish();
    outcome.expect_ok();
    outcome
        .data("results")
        .as_array()
        .map(|results| {
            results
                .iter()
                .filter_map(|result| result["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// 调度候选数（只读根库投影）。投影重放漏行或多行都会让它偏离。
fn scheduled_branch_count(fixture: &ArtworkFixture) -> u64 {
    let outcome = fixture.command("scheduler-scan").finish();
    outcome.expect_ok();
    outcome.data_u64("branchCount")
}

/// 重放一次待清理队列并断言排空（强杀点在提交的清理重放之前，会留下已释放的 snapshot）。
fn drain_cleanup(fixture: &ArtworkFixture) {
    let outcome = fixture.command("cleanup").finish();
    outcome.expect_ok();
    assert_eq!(
        outcome.data_u64("pendingCount"),
        0,
        "重放一次待清理队列后必须排空：\n{}",
        outcome.describe()
    );
}

/// 收敛判据：再打开一次仓库时不再发出任何投影检查点。
///
/// `verify` 本身会走 `open_existing` → 启动重放；干净仓库不打开任何作品库，因此
/// 一枚检查点都不该出现。反过来，只要脏标记还在，重放就会打开作品并发出检查点。
fn assert_projection_converged(fixture: &ArtworkFixture) {
    let probe = headless(&fixture.workspace, "verify")
        .repository(&fixture.repository)
        .projection_checkpoints()
        .finish();
    probe.expect_ok();
    assert!(
        probe.checkpoints.is_empty(),
        "重开一次后必须收敛：不应再发出投影检查点，\n{}",
        probe.describe()
    );
}

/// B6 提交的投影重放中途强杀：根库投影已写入、作品库待处理行尚未删除。
///
/// 这个窗口能收敛靠的是「待处理行还在 + 脏标记还在」：重开会重新打开该作品，按幂等
/// upsert 再应用同一批行，然后删行、清标记。强杀落在 `history::commit` 已提交之后，
/// 因此断言分四层：
///
/// 1. 业务写入已落盘：head 前进一格，`verify` + `scrub` 全过（强杀不撤销已提交的事务）；
/// 2. 投影不重不漏：根库分支索引恰好一行（调度候选数与强杀前一致），搜索命中不变；
/// 3. 收敛：第二次打开不再发出投影检查点；
/// 4. 同一注入点重复 20 次，每次都成立。
#[test]
fn b6_commit_killed_after_projection_applied_converges_on_reopen() {
    let fixture = ArtworkFixture::new();
    let before_search = search_ids(&fixture, "Artwork");
    let before_scheduled = scheduled_branch_count(&fixture);
    let mut last = None;

    for iteration in 0..PROJECTION_CRASH_REPEATS {
        let len = 80 * 1024 + iteration * 16;
        let seed = 300 + iteration as u64;
        write_work_file(&fixture.work, len, seed);
        let outcome = fixture
            .commit_command()
            .arg("note", "killed after projection applied")
            .projection_checkpoints()
            .gate()
            .start()
            .kill_at(|_index, stage| stage.contains("projection.after-apply"));
        outcome.expect_killed();
        assert!(
            outcome.target_stage() == "projection.after-apply",
            "强杀应落在「根库已应用、待处理行未删除」的窗口：\n{}",
            outcome.describe()
        );
        if iteration == 0 {
            // 序号契约只钉一次：后续迭代若因为上一次没收敛而让启动重放先发检查点，
            // 这里或下面的节点数断言会立刻失败。
            outcome.expect_killed_at(PROJECTION_AFTER_APPLY_CHECKPOINT);
        }

        assert_eq!(
            fixture.healthy(),
            (iteration + 1) as u64,
            "重开后已提交的节点不得丢失：\n{}",
            outcome.describe()
        );
        drain_cleanup(&fixture);
        assert_projection_converged(&fixture);
        assert_no_stray(&fixture.repository);
        last = Some(outcome);
    }

    record_crash(
        "B6 commit killed after projection applied",
        "B",
        "small",
        last.as_ref().expect("循环至少跑一次"),
        json!({ "repeats": PROJECTION_CRASH_REPEATS }),
    );

    assert_eq!(
        search_ids(&fixture, "Artwork"),
        before_search,
        "搜索结果集不得因投影重放变化"
    );
    assert_eq!(
        scheduled_branch_count(&fixture),
        before_scheduled,
        "根库分支索引必须与实际分支一一对应"
    );
}

/// B7 提交的投影重放中途强杀：待处理行已删除、根库脏标记尚未清除。
///
/// 这一窗口重放只会打开作品库确认 outbox 为空，然后清掉标记，不重复应用任何行。
/// 断言与 B6 相同：业务写入已落盘、重开可用、投影不重不漏、第二次打开收敛；
/// 同样重复 20 次。
#[test]
fn b7_commit_killed_before_clearing_the_dirty_marker_converges_on_reopen() {
    let fixture = ArtworkFixture::new();
    let before_search = search_ids(&fixture, "Artwork");
    let before_scheduled = scheduled_branch_count(&fixture);
    let mut last = None;

    for iteration in 0..PROJECTION_CRASH_REPEATS {
        let len = 72 * 1024 + iteration * 16;
        let seed = 400 + iteration as u64;
        write_work_file(&fixture.work, len, seed);
        let outcome = fixture
            .commit_command()
            .arg("note", "killed before clearing the dirty marker")
            .projection_checkpoints()
            .gate()
            .start()
            .kill_at(|_index, stage| stage.contains("projection.before-clear"));
        outcome.expect_killed();
        assert!(
            outcome.target_stage() == "projection.before-clear",
            "强杀应落在「待处理行已删、脏标记未清」的窗口：\n{}",
            outcome.describe()
        );
        if iteration == 0 {
            outcome.expect_killed_at(PROJECTION_BEFORE_CLEAR_CHECKPOINT);
        }

        assert_eq!(
            fixture.healthy(),
            (iteration + 1) as u64,
            "重开后已提交的节点不得丢失：\n{}",
            outcome.describe()
        );
        drain_cleanup(&fixture);
        assert_projection_converged(&fixture);
        assert_no_stray(&fixture.repository);
        last = Some(outcome);
    }

    record_crash(
        "B7 commit killed before clearing the dirty marker",
        "B",
        "small",
        last.as_ref().expect("循环至少跑一次"),
        json!({ "repeats": PROJECTION_CRASH_REPEATS }),
    );

    assert_eq!(
        search_ids(&fixture, "Artwork"),
        before_search,
        "搜索结果集不得因投影重放变化"
    );
    assert_eq!(
        scheduled_branch_count(&fixture),
        before_scheduled,
        "根库分支索引必须与实际分支一一对应"
    );
}

/// B1 提交中途强杀：snapshot/delta 已发布、`history::commit` 未执行。
///
/// 这是一个**预期会留下孤儿文件**的崩溃点（`cleanup` 队列的设计初衷正是回收这类文件）。
/// 断言分两层：
///
/// 1. 重开可用：`verify` + `scrub` 全过，head 未推进（历史节点数不变）；
/// 2. 孤儿事实：比基线多恰好一个 snapshot 与一个 delta、是完整文件、且在任何历史节点
///    都不引用它的情况下仓库依然自洽。
///
/// 如实记录的**缺口**：崩溃发生在入队之前，已发布的文件不会进入 `pending_file_cleanup`，
/// 而 `cleanup` 只重放队列，因此当前实现**不会自动回收**这枚孤儿（见交接文档）。本批次
/// 不修改产品行为，只把这作为实测结论记录下来。
#[test]
fn b1_commit_killed_after_publish_keeps_a_recoverable_orphan() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 1, "first");
    let before = assert_no_stray(&fixture.repository);
    assert_eq!(before.snapshots.len(), 1, "{:?}", before.snapshots);
    assert_eq!(before.deltas.len(), 0, "{:?}", before.deltas);

    // 第二次提交：发布前的检查点全部放行，在第 5 个检查点（「发布后、提交前」）强杀。
    write_work_file(&fixture.work, 80 * 1024, 2);
    let outcome = fixture
        .commit_command()
        .arg("note", "killed before commit")
        .gate()
        .start()
        .kill_at(|index, _stage| index == COMMIT_AFTER_PUBLISH_CHECKPOINT);
    outcome.expect_killed_at(COMMIT_AFTER_PUBLISH_CHECKPOINT);

    // 重开可用：不是「不报错」，而是完整性与链路校验全过、head 未推进。
    assert_eq!(fixture.healthy(), 1, "head 不应被推进");

    // 已发布的文件成为磁盘孤儿：恰好比基线多一个 snapshot、一个 delta。
    let after = assert_no_stray(&fixture.repository);
    assert_eq!(
        after.snapshots.len(),
        before.snapshots.len() + 1,
        "应多出一个孤儿 snapshot：{:?}",
        after.snapshots
    );
    assert_eq!(
        after.deltas.len(),
        before.deltas.len() + 1,
        "应多出一个孤儿 delta：{:?}",
        after.deltas
    );
    let orphans = after
        .snapshots
        .iter()
        .filter(|path| !before.snapshots.contains(path))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(orphans.len(), 1, "孤儿 snapshot 不唯一：{orphans:?}");
    // 发布前已 sync + rename，因此孤儿是**完整文件**而非半写文件。
    let orphan_bytes = fs::metadata(fixture.repository.join(&orphans[0]))
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    assert!(orphan_bytes > 0, "孤儿 snapshot 应为完整文件");

    // 清理队列不含该孤儿：崩溃发生在入队之前，当前实现不会自动回收它。
    let cleanup = fixture.command("cleanup").finish();
    cleanup.expect_ok();
    assert_eq!(
        cleanup.data_u64("pendingCount"),
        0,
        "{}",
        cleanup.describe()
    );
    assert_eq!(
        cleanup.data_u64("cleanedCount"),
        0,
        "{}",
        cleanup.describe()
    );

    record_crash(
        "B1 commit killed before commit",
        "B",
        "small",
        &outcome,
        json!({ "orphanSnapshot": orphans[0], "orphanBytes": orphan_bytes }),
    );

    // 正向对照：同一仓库上重跑提交成功，节点前进一格、链路完好；孤儿仍在（不被回收）。
    fixture.commit(80 * 1024, 2, "retry after crash");
    assert_eq!(fixture.healthy(), 2);
    let after_retry = storage_state(&fixture.repository);
    assert!(
        after_retry.snapshots.contains(&orphans[0]),
        "崩溃孤儿不会自动回收：{:?}",
        after_retry.snapshots
    );
}

/// B2 恢复中途强杀：链解析完成后、发布输出之前。
///
/// 覆盖两个位置：检查点 5（创建输出临时文件之前）与检查点 6（导出并 `sync_all` 之后、
/// `persist` 之前）。两者都断言目标输出**不存在**——「不覆盖 + 原子发布」的语义在崩溃
/// 下同样成立：即使临时文件已完整写出，它也从未出现在目标名字上，因此不存在「半写文件
/// 被当作产物」。检查点 6 留下的未发布临时文件位于工作区 `out/`（仓库之外），
/// 由测试自行清理。
#[test]
fn b2_restore_killed_never_publishes_partial_output() {
    let fixture = ArtworkFixture::new();
    let first = fixture.commit(96 * 1024, 11, "first");
    fixture.commit(80 * 1024, 12, "second");
    fixture.commit(64 * 1024, 13, "head");
    let expected = pattern_bytes(96 * 1024, 11);

    // 恢复链为 [head, second, first]：入口、链解析入口、2 跳、导出前、发布前，共 6 个检查点。
    let cases = [
        ("before-export-temp", 5_usize, false),
        ("after-export-sync", 6_usize, true),
    ];
    for (label, index, leaves_temp) in cases {
        let output = fixture.workspace.out(&format!("restore-crash-{index}.bin"));
        let outcome = fixture
            .artwork_command("restore")
            .arg("history", &first)
            .arg("output", output.to_string_lossy())
            .gate()
            .start()
            .kill_at(|checkpoint, _stage| checkpoint == index);
        outcome.expect_killed_at(index);

        assert!(
            !output.exists(),
            "强杀后不得出现恢复输出：{}",
            output.display()
        );
        assert_eq!(fixture.healthy(), 3, "重开可用且历史图未变");

        let leftovers = directory_names(&fixture.workspace.out_directory());
        if leaves_temp {
            // 导出已完成并同步，但 persist（重命名）前被杀：留下一个未发布的临时文件。
            assert_eq!(
                leftovers.len(),
                1,
                "应恰好留下一个未发布临时文件：{leftovers:?}"
            );
            let target_name = output
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            assert_ne!(leftovers[0], target_name, "临时文件不得占用目标输出名");
            let temporary = fixture.workspace.out_directory().join(&leftovers[0]);
            assert_eq!(
                fs::metadata(&temporary)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0),
                expected.len() as u64,
                "临时文件已是完整导出，只是尚未发布"
            );
            fs::remove_file(&temporary).expect("无法清理未发布临时文件");
        } else {
            assert!(
                leftovers.is_empty(),
                "创建临时文件之前的强杀不应留下任何输出：{leftovers:?}"
            );
        }

        record_crash(
            "B2 restore killed",
            "B",
            "small",
            &outcome,
            json!({ "position": label, "leavesUnpublishedTemp": leaves_temp }),
        );
    }

    // 正向对照：同一节点仍能完整恢复，且字节逐位一致。
    let output = fixture.workspace.out("restore-crash-verified.bin");
    fixture
        .artwork_command("restore")
        .arg("history", &first)
        .arg("output", output.to_string_lossy())
        .finish()
        .expect_ok();
    assert_eq!(fs::read(&output).expect("无法读取恢复输出"), expected);
}

/// B3 整仓灾备中途强杀：复制阶段。
///
/// 灾备先把副本写进目标目录下的 `.lilith-artworks-<id>.tmp` 暂存目录，全部校验通过后
/// 才 `rename` 成 `Lilith-Artworks-backup-*` 发布目录。强杀落在复制中途时：
///
/// - 源仓库不受影响（只读扫描），并可独立校验；
/// - 目标目录留下**可识别**的未发布暂存目录（以 `.tmp` 结尾），且不存在已发布 bundle。
///
/// 崩溃留下的未发布暂存目录由**下一次灾备启动时**清扫，且只清扫超过 30 分钟宽限期的
/// 目录；因此本用例随后重跑灾备（发生在强杀后数秒内）时暂存目录仍在，只有真正过期的
/// 残留才会被回收（`StagingDirectory::drop` 在进程被杀时不运行，宽限期是它之外的兜底）。
#[test]
fn b3_repository_backup_killed_during_copy_leaves_identifiable_staging() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 21, "first");
    fixture.commit(80 * 1024, 22, "second");
    let destination = fixture.workspace.backup_directory();

    let outcome = fixture
        .command("repository-backup")
        .arg("destination", destination.to_string_lossy())
        .gate()
        .start()
        .kill_at(|_index, stage| stage.contains("progress.backup.copying-files"));
    outcome.expect_killed();
    assert!(
        outcome
            .target_stage()
            .starts_with("progress.backup.copying-files"),
        "强杀应落在复制阶段：\n{}",
        outcome.describe()
    );

    // 源仓库未受影响，且可独立打开并通过完整性与链路校验。
    assert_eq!(fixture.healthy(), 2, "源仓库不受影响");

    // 未发布的暂存目录可识别，且没有已发布 bundle。
    let leftovers = directory_names(&destination);
    assert_eq!(
        leftovers.len(),
        1,
        "应留下一个未发布的暂存目录：{leftovers:?}"
    );
    assert!(
        leftovers[0].starts_with(".lilith-artworks-") && leftovers[0].ends_with(".tmp"),
        "暂存目录命名应可识别为未发布：{leftovers:?}"
    );
    assert!(
        !leftovers
            .iter()
            .any(|name| name.starts_with("Lilith-Artworks-backup-")),
        "不得出现已发布 bundle：{leftovers:?}"
    );

    record_crash(
        "B3 repository backup killed",
        "B",
        "small",
        &outcome,
        json!({ "staging": leftovers[0] }),
    );

    // 正向对照：灾备可重新完成，副本可独立打开并通过链路校验。
    let retried = fixture
        .command("repository-backup")
        .arg("destination", destination.to_string_lossy())
        .finish();
    retried.expect_ok();
    let copy = PathBuf::from(retried.data_str("repositoryPath"));
    assert!(copy.is_dir(), "{}", retried.describe());
    headless(&fixture.workspace, "verify")
        .repository(&copy)
        .finish()
        .expect_ok();
    let scrub = headless(&fixture.workspace, "scrub")
        .repository(&copy)
        .finish();
    scrub.expect_ok();
    assert_eq!(scrub.data_u64("historyNodes"), 2);

    // 重跑发生在强杀后数秒内，崩溃暂存目录仍在 30 分钟宽限期内，因此不会被清扫：
    // 只有真正过期的残留才在下一次灾备启动时回收。
    let names = directory_names(&destination);
    assert!(
        names
            .iter()
            .any(|name| name.starts_with(".lilith-artworks-")),
        "宽限期内的崩溃暂存目录必须保留：{names:?}"
    );
    assert!(
        names
            .iter()
            .any(|name| name.starts_with("Lilith-Artworks-backup-")),
        "重跑后应存在已发布 bundle：{names:?}"
    );
}

/// B4 事务中途强杀：事务已 `BEGIN`、`INSERT` 已写、尚未 `COMMIT`。
///
/// B1 的强杀点落在「文件已发布、事务还没开始」，本用例落在事务**内部**：无头入口在
/// `history::commit` 的 `transaction.commit()` 之前有一个 headless-only 标记点
/// （feature 门控，发布产物中不存在），测试在此经闸门停住后强杀。
///
/// 断言 `synchronous = FULL` 承诺里**可观测**的那一面：未提交事务被完整丢弃——
/// head 不前进、父节点的 snapshot 未被释放（释放语句与提交同事务）、清理队列没有多出
/// 条目；仓库重开（迁移 + `integrity_check` + 外键 + 语义校验）与逐块摘要链校验全过；
/// 随后同一命令重跑成功且只前进一格。断电持久性本身不在此列（见计划 §6）。
#[test]
fn b4_commit_killed_inside_transaction_discards_uncommitted_writes() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 31, "first");
    let before = assert_no_stray(&fixture.repository);
    assert_eq!(before.snapshots.len(), 1, "{:?}", before.snapshots);
    assert_eq!(before.deltas.len(), 0, "{:?}", before.deltas);
    let parent_snapshot = before.snapshots[0].clone();

    // 第二次提交：发布路径上的检查点全部放行，在事务内标记点强杀。
    //
    // 这里按**阶段名**而不是序号定位：`commit.uncommitted` 只由 `commit_marker`
    // 标记一次，因此发布路径上插入新的取消边界也不会把强杀点挪走。序号契约由
    // `stress_cancel` 的 A0 单独守护。
    write_work_file(&fixture.work, 72 * 1024, 32);
    let outcome = fixture
        .commit_command()
        .arg("note", "killed inside the commit transaction")
        .gate()
        .start()
        .kill_at(|_index, stage| stage.contains("commit.uncommitted"));
    outcome.expect_killed();
    assert!(
        outcome.target_stage() == "commit.uncommitted",
        "强杀应落在事务写入之后、提交之前：\n{}",
        outcome.describe()
    );

    // 未提交事务被整体丢弃：head 不前进，且事务里的释放语句同样没有生效。
    assert_eq!(fixture.healthy(), 1, "未提交事务必须被丢弃，head 不得前进");
    let cleanup = fixture.command("cleanup").finish();
    cleanup.expect_ok();
    assert_eq!(
        cleanup.data_u64("pendingCount"),
        0,
        "事务内的入队必须随回滚一并消失：\n{}",
        cleanup.describe()
    );
    assert_eq!(
        cleanup.data_u64("cleanedCount"),
        0,
        "{}",
        cleanup.describe()
    );

    let after = assert_no_stray(&fixture.repository);
    assert!(
        after.snapshots.contains(&parent_snapshot),
        "父节点 snapshot 不得被释放（释放与提交同事务，必须一并丢弃）：{:?}",
        after.snapshots
    );
    // 已发布的文件仍是磁盘孤儿：与 B1 一致，崩溃发生在入队之前，不会被自动回收。
    assert_eq!(
        after.snapshots.len(),
        before.snapshots.len() + 1,
        "应多出一个孤儿 snapshot：{:?}",
        after.snapshots
    );
    assert_eq!(
        after.deltas.len(),
        before.deltas.len() + 1,
        "应多出一个孤儿 delta：{:?}",
        after.deltas
    );

    record_crash(
        "B4 commit killed inside transaction",
        "B",
        "small",
        &outcome,
        json!({ "retainedParentSnapshot": parent_snapshot }),
    );

    // 正向对照：同一仓库上重跑提交成功，节点前进一格、链路完好。
    fixture.commit(72 * 1024, 32, "retry after crash");
    assert_eq!(fixture.healthy(), 2);
}
