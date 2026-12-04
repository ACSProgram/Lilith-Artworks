//! 调度基础：并发档位、任务种类与 `TaskBudget`。
//!
//! 0.4 批 7 的调度契约只在这里定义数值与映射，锁与执行器在
//! `repository_lock`、`AppState` 与 `backup::runtime` 里落地：
//!
//! - **并发档位**（`settings.concurrencyLevel`）只调资源用量，不改数据格式或
//!   校验口径；
//! - **任务种类**映射到固定档位（微任务 / 交互任务 / 长任务），长任务必须显式
//!   登记，未登记的种类按交互任务处理；
//! - 档位影响的全部参数集中在 [`TaskBudget`]，不散落在调用点。

use std::time::Duration;

use serde::Serialize;

/// 仓库级并发档位。它只由 [`ConcurrencyLevel::parse`] 从设置里的字符串读入，
/// 不直接出现在任何 DTO 里，因此不加 serde 派生。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ConcurrencyLevel {
    Low,
    #[default]
    Medium,
    High,
}

impl ConcurrencyLevel {
    /// 解析设置值；无法识别时回落到默认的 `medium`。
    pub(crate) fn parse(value: &str) -> Self {
        match value.trim() {
            "low" => Self::Low,
            "high" => Self::High,
            _ => Self::Medium,
        }
    }

    /// 长任务并发上限。取自 [`Self::budget`]，数值只在档位预算里出现一次。
    pub(crate) fn long_task_limit(self) -> usize {
        self.budget().long_task_concurrency
    }

    pub(crate) fn budget(self) -> TaskBudget {
        match self {
            Self::Low => TaskBudget {
                long_task_concurrency: 1,
                outbox_batch_rows: 100,
                idle_verify_batch_nodes: 4,
                idle_verify_time_budget: Duration::from_secs(15),
                backup_copy_buffer: 128 * 1024,
            },
            Self::Medium => TaskBudget {
                long_task_concurrency: 2,
                outbox_batch_rows: 200,
                idle_verify_batch_nodes: 8,
                idle_verify_time_budget: Duration::from_secs(30),
                backup_copy_buffer: 256 * 1024,
            },
            Self::High => TaskBudget {
                long_task_concurrency: 4,
                outbox_batch_rows: 500,
                idle_verify_batch_nodes: 16,
                idle_verify_time_budget: Duration::from_secs(60),
                backup_copy_buffer: 1024 * 1024,
            },
        }
    }
}

/// 任务档位。成本判定只看种类，不看运行时耗时。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // 微任务档位由后续命令登记使用；当前保留完整三档。
pub(crate) enum TaskTier {
    /// 直通：不入长任务池、不占配额。
    Micro,
    /// 按作品排队；不占长任务配额。
    Interactive,
    /// 进入有界长任务池，受并发档位与每作品一个活动长任务约束。
    Long,
}

/// 命令/用例登记的任务种类。长任务必须显式出现在 [`TaskKind::tier`] 的长任务
/// 分支里；其余按交互任务处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // 登记表覆盖全部已知种类；部分种类尚未被命令使用。
pub(crate) enum TaskKind {
    /// 未登记种类的默认值。
    Generic,
    ManualCommit,
    AutomaticBackup,
    IdleVerify,
    Restore,
    Compact,
    Checkpoint,
    BranchBackup,
    RepositoryBackup,
    RepositoryScan,
    PublicationSign,
    Upgrade,
    IndexRebuild,
}

impl TaskKind {
    /// 整仓维护类任务：运行状态用它决定是否标记 `repositoryMaintenance`，协调器
    /// 用它决定命令边界是否发维护事件。两处共用这一份清单，新增维护种类只改这里。
    pub(crate) fn is_repository_maintenance(self) -> bool {
        matches!(
            self,
            Self::RepositoryBackup
                | Self::RepositoryScan
                | Self::IndexRebuild
                | Self::IdleVerify
                | Self::AutomaticBackup
        )
    }

    pub(crate) fn tier(self) -> TaskTier {
        match self {
            Self::Restore
            | Self::Compact
            | Self::Checkpoint
            | Self::BranchBackup
            | Self::RepositoryBackup
            | Self::RepositoryScan
            | Self::PublicationSign
            | Self::Upgrade
            | Self::IndexRebuild
            | Self::IdleVerify
            | Self::AutomaticBackup => TaskTier::Long,
            Self::Generic | Self::ManualCommit => TaskTier::Interactive,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::ManualCommit => "manualCommit",
            Self::AutomaticBackup => "automaticBackup",
            Self::IdleVerify => "idleVerify",
            Self::Restore => "restore",
            Self::Compact => "compact",
            Self::Checkpoint => "checkpoint",
            Self::BranchBackup => "branchBackup",
            Self::RepositoryBackup => "repositoryBackup",
            Self::RepositoryScan => "repositoryScan",
            Self::PublicationSign => "publicationSign",
            Self::Upgrade => "upgrade",
            Self::IndexRebuild => "indexRebuild",
        }
    }
}

/// 并发档位影响的全部参数。改档位只改这里，不在调用点散落数值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TaskBudget {
    pub(crate) long_task_concurrency: usize,
    pub(crate) outbox_batch_rows: usize,
    pub(crate) idle_verify_batch_nodes: usize,
    pub(crate) idle_verify_time_budget: Duration,
    /// 整仓备份复制缓冲（单次读写的大小）。
    pub(crate) backup_copy_buffer: usize,
}

impl Default for TaskBudget {
    fn default() -> Self {
        ConcurrencyLevel::default().budget()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrency_levels_map_to_the_documented_limits_and_budgets() {
        assert_eq!(ConcurrencyLevel::parse("low").long_task_limit(), 1);
        assert_eq!(ConcurrencyLevel::parse("medium").long_task_limit(), 2);
        assert_eq!(ConcurrencyLevel::parse("high").long_task_limit(), 4);
        assert_eq!(ConcurrencyLevel::parse("unknown"), ConcurrencyLevel::Medium);
        assert_eq!(ConcurrencyLevel::default(), ConcurrencyLevel::Medium);

        let low = ConcurrencyLevel::Low.budget();
        let medium = ConcurrencyLevel::Medium.budget();
        let high = ConcurrencyLevel::High.budget();
        assert_eq!(low.outbox_batch_rows, 100);
        assert_eq!(medium.outbox_batch_rows, 200);
        assert_eq!(high.outbox_batch_rows, 500);
        assert_eq!(low.idle_verify_batch_nodes, 4);
        assert_eq!(medium.idle_verify_batch_nodes, 8);
        assert_eq!(high.idle_verify_batch_nodes, 16);
        assert_eq!(low.idle_verify_time_budget, Duration::from_secs(15));
        assert_eq!(medium.idle_verify_time_budget, Duration::from_secs(30));
        assert_eq!(high.idle_verify_time_budget, Duration::from_secs(60));
        assert_eq!(low.backup_copy_buffer, 128 * 1024);
        assert_eq!(medium.backup_copy_buffer, 256 * 1024);
        assert_eq!(high.backup_copy_buffer, 1024 * 1024);
    }

    #[test]
    fn repository_maintenance_kinds_are_one_list() {
        for kind in [
            TaskKind::RepositoryBackup,
            TaskKind::RepositoryScan,
            TaskKind::IndexRebuild,
            TaskKind::IdleVerify,
            TaskKind::AutomaticBackup,
        ] {
            assert!(kind.is_repository_maintenance(), "{kind:?}");
        }
        for kind in [
            TaskKind::Generic,
            TaskKind::ManualCommit,
            TaskKind::Restore,
            TaskKind::Compact,
            TaskKind::Checkpoint,
            TaskKind::BranchBackup,
            TaskKind::PublicationSign,
            TaskKind::Upgrade,
        ] {
            assert!(!kind.is_repository_maintenance(), "{kind:?}");
        }
    }

    #[test]
    fn long_tasks_are_registered_explicitly_and_the_rest_default_to_interactive() {
        for kind in [
            TaskKind::Restore,
            TaskKind::Compact,
            TaskKind::Checkpoint,
            TaskKind::BranchBackup,
            TaskKind::RepositoryBackup,
            TaskKind::RepositoryScan,
            TaskKind::PublicationSign,
            TaskKind::Upgrade,
            TaskKind::IndexRebuild,
            TaskKind::IdleVerify,
            TaskKind::AutomaticBackup,
        ] {
            assert_eq!(kind.tier(), TaskTier::Long, "{kind:?}");
        }
        assert_eq!(TaskKind::Generic.tier(), TaskTier::Interactive);
        assert_eq!(TaskKind::ManualCommit.tier(), TaskTier::Interactive);
    }
}
