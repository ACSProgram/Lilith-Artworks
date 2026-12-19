import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it } from "vitest";
import { RuntimeProgressContext, IDLE_BACKUP_RUNTIME } from "./runtimeProgressContext";
import { useWriteGuard } from "./repositoryWriteState";
import type { BackupRuntimeStatus } from "../shared/backupRuntime";

function wrapperFor(runtime: BackupRuntimeStatus) {
  return function RuntimeWrapper({ children }: { children: ReactNode }) {
    return <RuntimeProgressContext.Provider value={{
      runtime,
      cancelPending: false,
      refresh: async () => runtime,
      setPolling: () => undefined,
      cancel: async () => true,
    }}>{children}</RuntimeProgressContext.Provider>;
  };
}

describe("useWriteGuard", () => {
  it("allows writes when no global operation is active", () => {
    const { result } = renderHook(() => useWriteGuard({ artworkId: "a", action: "提交" }), {
      wrapper: wrapperFor(IDLE_BACKUP_RUNTIME),
    });
    expect(result.current.disabled).toBe(false);
  });

  it("blocks every artwork during a repository-wide task", () => {
    const runtime: BackupRuntimeStatus = {
      ...IDLE_BACKUP_RUNTIME,
      tasks: [{
        operationId: "backup-1", scope: "global", artworkId: null, taskKind: "userOperation",
        kind: "repositoryBackup", repositoryMaintenance: true, tier: "long", operation: "maintenance", progressLabel: "verifying",
        progressCurrent: 40, progressTotal: 100, startedMs: 0,
      }],
    };
    const { result } = renderHook(() => useWriteGuard({ artworkId: "a", action: "提交" }), {
      wrapper: wrapperFor(runtime),
    });
    expect(result.current.disabled).toBe(true);
    expect(result.current.title).toContain("verifying");
  });

  it("does not treat an ordinary global write as repository maintenance", () => {
    const runtime: BackupRuntimeStatus = {
      ...IDLE_BACKUP_RUNTIME,
      tasks: [{
        operationId: "write-1", scope: "global", artworkId: null, taskKind: "userOperation",
        kind: "generic", repositoryMaintenance: false, tier: "interactive", operation: "library", progressLabel: "正在重命名",
        progressCurrent: 0, progressTotal: 0, startedMs: 0,
      }],
    };
    const { result } = renderHook(() => useWriteGuard({ artworkId: "a", action: "新建作品" }), {
      wrapper: wrapperFor(runtime),
    });
    expect(result.current.disabled).toBe(false);
  });

  it("blocks only the artwork named by an artwork-scoped task", () => {
    const runtime: BackupRuntimeStatus = {
      ...IDLE_BACKUP_RUNTIME,
      tasks: [{
        operationId: "backup-1", scope: "artwork", artworkId: "a", taskKind: "automaticBackup",
        kind: "branchBackup", repositoryMaintenance: false, tier: "long", operation: "background", progressLabel: null,
        progressCurrent: 0, progressTotal: 0, startedMs: 0,
      }],
    };
    const { result: blocked } = renderHook(() => useWriteGuard({ artworkId: "a", action: "提交" }), {
      wrapper: wrapperFor(runtime),
    });
    const { result: available } = renderHook(() => useWriteGuard({ artworkId: "b", action: "提交" }), {
      wrapper: wrapperFor(runtime),
    });
    expect(blocked.current.disabled).toBe(true);
    expect(available.current.disabled).toBe(false);
  });

  it("does not disable global writes for an artwork-scoped maintenance task", () => {
    // 仓库维护屏障只属于全仓任务：作品作用域任务即使带了标记，也只锁住它自己。
    const runtime: BackupRuntimeStatus = {
      ...IDLE_BACKUP_RUNTIME,
      tasks: [{
        operationId: "verify-1", scope: "artwork", artworkId: "a", taskKind: "idleVerify",
        kind: "idleVerify", repositoryMaintenance: true, tier: "long", operation: "maintenance", progressLabel: "verifying",
        progressCurrent: 1, progressTotal: 4, startedMs: 0,
      }],
    };
    const { result: sameArtwork } = renderHook(
      () => useWriteGuard({ artworkId: "a", action: "提交" }),
      { wrapper: wrapperFor(runtime) },
    );
    const { result: otherArtwork } = renderHook(
      () => useWriteGuard({ artworkId: "b", action: "提交" }),
      { wrapper: wrapperFor(runtime) },
    );
    const { result: global } = renderHook(() => useWriteGuard({ action: "新建作品" }), {
      wrapper: wrapperFor(runtime),
    });

    // 同一个作品仍被它自己的任务锁住；其它作品与全局写入不受影响。
    expect(sameArtwork.current.disabled).toBe(true);
    expect(otherArtwork.current.disabled).toBe(false);
    expect(global.current.disabled).toBe(false);
  });
});
