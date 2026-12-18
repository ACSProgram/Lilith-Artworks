//! A 组：取消边界。
//!
//! 每个长操作都有多条清理分支，但既有单元测试完全没有在中途取消并断言收尾状态。
//! 本文件是**独立进程**调用真实可执行文件，通过 `--marker` + `--cancel-on-stdin`
//! 的逐检查点闸门确定性命中每一个取消检查点，再断言：
//!
//! - 仓库无残留（snapshot/delta 未发布、临时文件已回收、待清理队列为空）；
//! - 历史图与 head 未被推进；
//! - 重开可用（`verify` 完整性与语义校验 + `scrub` 逐块摘要链校验）；
//! - 同一仓库上重跑同一命令必须成功。
//!
//! 覆盖压力测试计划 `docs/planning/archive/plans/2026-10-04-stress-test.md` §11.1
//! 的「各处理阶段的取消边界」。
//!
//! 运行：`cargo test --features headless --test stress_cancel`

// 只在启用 `headless` feature 时编译。理由见 `tests/stress_support/mod.rs` 顶部说明。
#![cfg(feature = "headless")]

mod stress_support;

use std::{fs, path::PathBuf};

use serde_json::json;
use stress_support::*;

/// 给一个已装配好专有参数的命令套上闸门并按策略驱动。
fn gated(spawn: Spawn<'_>, policy: &Policy) -> Outcome {
    spawn
        .gate()
        .drive(|index, stage| policy.decide(index, stage))
}

/// 在给定策略下运行一次带闸门的命令。
fn gated_command(fixture: &ArtworkFixture, command: &str, policy: &Policy) -> Outcome {
    gated(fixture.command(command), policy)
}

/// A0 提交检查点清单：给后面所有按序号定位的用例当契约。
///
/// 一次内容有变化的提交必须恰好发出 `COMMIT_CHECKPOINTS` 枚交互检查点，最后一枚的阶段名
/// 是稳定阶段 id `commit.uncommitted`。`run_backup` 里新增或删除一处取消边界会整体移动序号，
/// B1/B4/B5、A1 与 J1 的定位随之错位；这枚测试先失败，把「改常量」
/// 这件事顶到眼前，而不是让几个强杀用例杀在错误位置再靠磁盘事实猜原因。
#[test]
fn a0_commit_checkpoint_sequence_matches_the_documented_boundaries() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 1, "baseline");
    write_work_file(&fixture.work, 80 * 1024, 2);
    let outcome = fixture
        .commit_command()
        .arg("note", "boundary probe")
        .gate()
        .finish();
    outcome.expect_ok();

    let indexes = outcome
        .checkpoints
        .iter()
        .map(|checkpoint| checkpoint.index)
        .collect::<Vec<_>>();
    assert_eq!(
        indexes,
        (1..=COMMIT_CHECKPOINTS).collect::<Vec<_>>(),
        "提交路径的取消边界数量变了：核对 `run_backup` 的 ensure_not_cancelled，\
         同步 stress_support 的 COMMIT_* 常量与 B1/B4/B5、A1、J1 的注释。\n{}",
        outcome.describe()
    );
    let last_stage = outcome
        .checkpoints
        .last()
        .map(|checkpoint| checkpoint.stage.as_str())
        .unwrap_or_default();
    assert!(
        last_stage == "commit.uncommitted",
        "最后一枚检查点应是事务内标记点：\n{}",
        outcome.describe()
    );
    assert_eq!(fixture.healthy(), 2, "契约探针本身必须是一次成功的提交");
}

/// A1 提交取消：在提交的每一个取消检查点各取消一次。
///
/// `run_backup` 的检查点依次是：载入分支后、snapshot 建成后、缩略图提取后、发布前、
/// 发布后（回滚分支）；第 6 个落在 `history::commit` 的事务内部（headless-only 标记点，
/// 见 B4）。第 5、6 个是仅有的两个会走到「已发布文件回滚」代码的取消点——第 5 个走
/// `run_backup` 的回滚分支，第 6 个走 `history::commit` 的错误分支——因此逐个覆盖是必要的。
#[test]
fn a1_commit_cancellation_is_clean_at_every_checkpoint() {
    let fixture = ArtworkFixture::new();
    let mut expected_nodes = 0_u64;
    for target in 1..=COMMIT_CHECKPOINTS {
        let len = 96 * 1024 + target * 16;
        let seed = 100 + target as u64;
        write_work_file(&fixture.work, len, seed);
        let policy = Policy::at_index(target);
        let outcome = gated(
            fixture.commit_command().arg("note", "cancel probe"),
            &policy,
        );

        outcome.expect_cancelled();
        assert_eq!(
            outcome.checkpoints.len(),
            target,
            "检查点数量与取消位置不符：\n{}",
            outcome.describe()
        );
        fixture.assert_repository_clean();
        assert_eq!(fixture.healthy(), expected_nodes, "head 不应被推进");

        record(
            "A1 commit cancel",
            "A",
            "small",
            &outcome,
            json!({ "checkpoint": target }),
        );

        // 同一仓库上重跑同一命令必须成功，且只前进一格。
        fixture.commit(len, seed, "retry after cancel");
        expected_nodes += 1;
        assert_eq!(fixture.healthy(), expected_nodes);
    }
}

/// A2 恢复取消：链解析中 / 导出前 / 发布前。
///
/// 恢复的输出必须满足「不覆盖」语义：取消后输出文件不存在，且输出目录不残留
/// 临时文件。正向对照再确认同一节点仍能完整恢复出逐位一致的原始字节。
#[test]
fn a2_restore_cancellation_never_publishes_output() {
    let fixture = ArtworkFixture::new();
    let first = fixture.commit(96 * 1024, 11, "first");
    fixture.commit(80 * 1024, 12, "second");
    fixture.commit(64 * 1024, 13, "head");
    let expected = pattern_bytes(96 * 1024, 11);

    // 目标节点是最早的提交，恢复链为 [head, second, first]：入口 1 个、链解析 2 个、
    // 导出前 1 个、发布前 1 个，加上链解析入口共 6 个检查点。
    for target in 1..=6 {
        let output = fixture.workspace.out(&format!("restore-{target}.bin"));
        let policy = Policy::at_index(target);
        let outcome = fixture
            .artwork_command("restore")
            .arg("history", &first)
            .arg("output", output.to_string_lossy())
            .gate()
            .drive(|index, stage| policy.decide(index, stage));

        outcome.expect_cancelled();
        assert_eq!(
            outcome.checkpoints.len(),
            target,
            "检查点数量与取消位置不符：\n{}",
            outcome.describe()
        );
        assert!(
            !output.exists(),
            "取消后不应存在恢复输出：{}",
            output.display()
        );
        fixture.assert_repository_clean();
        assert_eq!(fixture.healthy(), 3);
        record(
            "A2 restore cancel",
            "A",
            "small",
            &outcome,
            json!({ "checkpoint": target }),
        );
    }

    let leftovers = directory_names(&fixture.workspace.out_directory());
    assert!(
        leftovers.is_empty(),
        "恢复输出目录残留临时文件：{leftovers:?}"
    );

    // 正向对照：同一节点仍能完整恢复，且字节逐位一致。
    let output = fixture.workspace.out("restore-verified.bin");
    fixture
        .artwork_command("restore")
        .arg("history", &first)
        .arg("output", output.to_string_lossy())
        .finish()
        .expect_ok();
    assert_eq!(fs::read(&output).expect("无法读取恢复输出"), expected);
}

/// A3 精简取消：父链回溯中 / 子链回溯中 / delta 发布前。
///
/// 精简会改接历史图并替换 delta，任何中途取消都必须让图保持原样：最早的节点仍能
/// 恢复出原始字节，节点数不变，临时文件已回收。
#[test]
fn a3_compact_cancellation_keeps_the_history_graph() {
    let fixture = ArtworkFixture::new();
    let first = fixture.commit(96 * 1024, 21, "first");
    let middle = fixture.commit(80 * 1024, 22, "middle");
    fixture.commit(64 * 1024, 23, "head");
    let expected = pattern_bytes(96 * 1024, 21);

    // 检查点：父链回溯入口 + 2 跳、子链回溯入口、delta 发布前两处，共 6 个。
    for target in 1..=6 {
        let policy = Policy::at_index(target);
        let outcome = fixture
            .artwork_command("compact")
            .arg("history", &middle)
            .gate()
            .drive(|index, stage| policy.decide(index, stage));

        outcome.expect_cancelled();
        assert_eq!(
            outcome.checkpoints.len(),
            target,
            "检查点数量与取消位置不符：\n{}",
            outcome.describe()
        );
        fixture.assert_repository_clean();
        assert_eq!(fixture.healthy(), 3, "历史图不应被改接");

        let output = fixture.workspace.out(&format!("compact-{target}.bin"));
        fixture
            .artwork_command("restore")
            .arg("history", &first)
            .arg("output", output.to_string_lossy())
            .finish()
            .expect_ok();
        assert_eq!(
            fs::read(&output).expect("无法读取恢复输出"),
            expected,
            "取消精简后最早的节点仍必须能完整恢复"
        );
        fs::remove_file(&output).expect("无法清理恢复输出");
        record(
            "A3 compact cancel",
            "A",
            "small",
            &outcome,
            json!({ "checkpoint": target }),
        );
    }

    // 正向对照：取消之后精简仍能完成，节点数减一且链路完好。
    fixture
        .artwork_command("compact")
        .arg("history", &middle)
        .finish()
        .expect_ok();
    assert_eq!(fixture.healthy(), 2);
}

/// A4 检查点取消：链解析中 / snapshot 发布前。
///
/// 取消后节点不得被登记为检查点，也不得留下孤儿 snapshot。
#[test]
fn a4_checkpoint_cancellation_publishes_nothing() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 31, "first");
    let middle = fixture.commit(80 * 1024, 32, "middle");
    fixture.commit(64 * 1024, 33, "head");

    let before = assert_no_stray(&fixture.repository);
    assert_eq!(
        before.snapshots.len(),
        1,
        "只有 head 持有 snapshot：{:?}",
        before.snapshots
    );

    // 检查点：入口、链解析入口、1 跳、发布前，共 4 个。
    for target in 1..=4 {
        let policy = Policy::at_index(target);
        let outcome = fixture
            .artwork_command("checkpoint")
            .arg("history", &middle)
            .gate()
            .drive(|index, stage| policy.decide(index, stage));

        outcome.expect_cancelled();
        assert_eq!(
            outcome.checkpoints.len(),
            target,
            "检查点数量与取消位置不符：\n{}",
            outcome.describe()
        );
        let after = assert_no_stray(&fixture.repository);
        assert_eq!(after.snapshots, before.snapshots, "不应留下孤儿 snapshot");
        assert_eq!(after.deltas, before.deltas);
        assert_eq!(fixture.healthy(), 3);
        record(
            "A4 checkpoint cancel",
            "A",
            "small",
            &outcome,
            json!({ "checkpoint": target }),
        );
    }

    // 正向对照：正式生成检查点，只新增一个 snapshot，节点数不变。
    fixture
        .artwork_command("checkpoint")
        .arg("history", &middle)
        .finish()
        .expect_ok();
    let after = assert_no_stray(&fixture.repository);
    assert_eq!(after.snapshots.len(), 2, "{:?}", after.snapshots);
    assert_eq!(fixture.healthy(), 3);
}

/// A5 整仓灾备取消：扫描 / 复制 / 校验 / 发布各阶段。
///
/// 未发布的临时 bundle 必须被清理，返回错误要附带清理结果；源仓库不受影响。
#[test]
fn a5_repository_backup_cancellation_cleans_the_staging_bundle() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 41, "first");
    fixture.commit(80 * 1024, 42, "second");
    let destination = fixture.workspace.backup_directory();

    // 扫描阶段存在两个取消窗口：建临时目录之前（此时没有 bundle 可清理）与之后。
    // 「临时备份已清理」只在后者出现，因此分开断言，不把「无 bundle」当成清理成功。
    let cases = vec![
        ("scan-before-staging", Policy::at_index(1), false),
        (
            "copy",
            Policy::at_stage("progress.backup.copying-files"),
            true,
        ),
        (
            "verify",
            Policy::at_stage("progress.verify.history-chain"),
            true,
        ),
        (
            "publish",
            Policy::at_stage("progress.backup.writing-manifest"),
            true,
        ),
    ];
    for (label, policy, staged) in cases {
        let outcome = fixture
            .command("repository-backup")
            .arg("destination", destination.to_string_lossy())
            .gate()
            .drive(|index, stage| policy.decide(index, stage));

        outcome.expect_cancelled();
        assert!(
            outcome.error().contains("已取消"),
            "取消必须如实回报：\n{}",
            outcome.describe()
        );
        if staged {
            assert!(
                outcome.error().contains("临时备份已清理"),
                "已建 stage 目录时错误必须附带清理结果：\n{}",
                outcome.describe()
            );
        }
        assert_eq!(
            directory_names(&destination),
            Vec::<String>::new(),
            "灾备目标目录必须被清空，不能留下未发布的 bundle"
        );
        fixture.assert_repository_clean();
        assert_eq!(fixture.healthy(), 2, "源仓库不受影响");
        record(
            "A5 repository backup cancel",
            "A",
            "small",
            &outcome,
            json!({ "stage": label, "staged": staged }),
        );
    }

    // 正向对照：灾备发布成功，副本可独立打开并通过完整性与链路校验。
    let outcome = fixture
        .command("repository-backup")
        .arg("destination", destination.to_string_lossy())
        .finish();
    outcome.expect_ok();
    let copy = PathBuf::from(outcome.data_str("repositoryPath"));
    assert!(copy.is_dir(), "{}", outcome.describe());
    headless(&fixture.workspace, "verify")
        .repository(&copy)
        .finish()
        .expect_ok();
    let scrub = headless(&fixture.workspace, "scrub")
        .repository(&copy)
        .finish();
    scrub.expect_ok();
    assert_eq!(scrub.data_u64("historyNodes"), 2);
}

/// A6 全库扫描取消：逐节点之间。
///
/// 扫描是纯只读操作，取消后仓库状态必须逐项不变。
#[test]
fn a6_repository_scrub_cancellation_leaves_the_repository_unchanged() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 51, "first");
    fixture.commit(80 * 1024, 52, "second");
    fixture.commit(64 * 1024, 53, "head");
    let before = assert_no_stray(&fixture.repository);

    let policies = vec![
        ("entry", Policy::at_index(1)),
        ("between-nodes", Policy::at_index(5)),
        (
            "late-node",
            Policy::at_stage("progress.backup.full-scan 2/3"),
        ),
    ];
    for (label, policy) in policies {
        let outcome = gated_command(&fixture, "scrub", &policy);

        outcome.expect_cancelled();
        let after = assert_no_stray(&fixture.repository);
        assert_eq!(after, before, "只读扫描不应改动任何实体文件");
        assert_eq!(fixture.healthy(), 3);
        record(
            "A6 repository scrub cancel",
            "A",
            "small",
            &outcome,
            json!({ "position": label }),
        );
    }
}

/// A7 投影重放检查点清单：打开 `--projection-checkpoints` 时，一次内容有变化的提交
/// 在 6 枚提交检查点之后多出 2 枚投影检查点，阶段 id 依次是 `projection.after-apply` 与
/// `projection.before-clear`。
///
/// 与 A0 同理：`projection.rs` 的调用点一动，序号就整体移动，B6/B7 与 A8 的定位会
/// 随之错位，这枚测试先失败并指向 `stress_support` 的 `PROJECTION_*` 常量。
#[test]
fn a7_projection_checkpoint_sequence_matches_the_documented_boundaries() {
    let fixture = ArtworkFixture::new();
    fixture.commit(96 * 1024, 1, "baseline");
    write_work_file(&fixture.work, 80 * 1024, 2);
    let outcome = fixture
        .commit_command()
        .arg("note", "projection boundary probe")
        .projection_checkpoints()
        .gate()
        .finish();
    outcome.expect_ok();

    let indexes = outcome
        .checkpoints
        .iter()
        .map(|checkpoint| checkpoint.index)
        .collect::<Vec<_>>();
    assert_eq!(
        indexes,
        (1..=COMMIT_AND_PROJECTION_CHECKPOINTS).collect::<Vec<_>>(),
        "提交 + 投影重放的检查点数量变了：核对 `projection.rs` 的两个强杀标记点，\
         同步 `stress_support` 的 PROJECTION_* 常量与 B6/B7、A8 的注释。\n{}",
        outcome.describe()
    );
    let stages = outcome.checkpoint_stages();
    assert!(
        stages[PROJECTION_AFTER_APPLY_CHECKPOINT - 1].1 == "projection.after-apply",
        "第 7 枚应是根库已应用、待处理行未删除的检查点：\n{}",
        outcome.describe()
    );
    assert!(
        stages[PROJECTION_BEFORE_CLEAR_CHECKPOINT - 1].1 == "projection.before-clear",
        "第 8 枚应是待处理行已删、脏标记未清的检查点：\n{}",
        outcome.describe()
    );
    assert_eq!(fixture.healthy(), 2, "契约探针本身必须是一次成功的提交");
}

/// A8 投影重放取消：在第 7、8 两个投影检查点各取消一次。
///
/// 取消发生在 `history::commit` 已提交之后，`apply_after_write` 只记日志、不回滚，
/// 因此命令以「cancelled 且 ok」结束（退出码 2）——取消只放弃这一次重放，不撤销
/// 已成功的业务写入。断言：
///
/// - head 前进一格，重开 `verify` + `scrub` 全过；
/// - 半应用状态（待处理行未删 / 只剩脏标记）在下一次打开收敛：不再发出投影检查点；
/// - 待清理队列重放一次即排空，仓库无残留临时文件。
#[test]
fn a8_projection_replay_cancellation_converges_on_reopen() {
    let fixture = ArtworkFixture::new();
    let mut expected_nodes = 0_u64;
    for target in [
        PROJECTION_AFTER_APPLY_CHECKPOINT,
        PROJECTION_BEFORE_CLEAR_CHECKPOINT,
    ] {
        let len = 96 * 1024 + target * 16;
        let seed = 500 + target as u64;
        write_work_file(&fixture.work, len, seed);
        let outcome = fixture
            .commit_command()
            .arg("note", "projection cancel probe")
            .projection_checkpoints()
            .gate()
            .drive(|index, _stage| index == target);

        assert!(
            !outcome.timed_out,
            "等待取消结果时超时（闸门可能没有被驱动）：\n{}",
            outcome.describe()
        );
        assert!(
            outcome.cancelled(),
            "取消判定必须如实写到结果里：\n{}",
            outcome.describe()
        );
        assert_eq!(outcome.exit_code, 2, "{}", outcome.describe());
        assert!(
            outcome.ok(),
            "投影重放被取消不应把已提交的业务写入变成失败：\n{}",
            outcome.describe()
        );
        assert_eq!(
            outcome.checkpoints.len(),
            target,
            "取消后不应再产生检查点：\n{}",
            outcome.describe()
        );

        expected_nodes += 1;
        assert_eq!(
            fixture.healthy(),
            expected_nodes,
            "重开后已提交的节点不得丢失：\n{}",
            outcome.describe()
        );

        // 收敛判据：再打开一次不应发出投影检查点（脏标记已清、没有作品库被打开）。
        let probe = headless(&fixture.workspace, "verify")
            .repository(&fixture.repository)
            .projection_checkpoints()
            .finish();
        probe.expect_ok();
        assert!(
            probe.checkpoints.is_empty(),
            "取消留下的半应用状态必须在下一次打开收敛：\n{}",
            probe.describe()
        );

        let cleanup = fixture.command("cleanup").finish();
        cleanup.expect_ok();
        assert_eq!(
            cleanup.data_u64("pendingCount"),
            0,
            "待清理队列重放一次后必须排空：\n{}",
            cleanup.describe()
        );
        assert_no_stray(&fixture.repository);

        record(
            "A8 projection replay cancel",
            "A",
            "small",
            &outcome,
            json!({ "checkpoint": target }),
        );
    }
}
