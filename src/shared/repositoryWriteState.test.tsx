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
        kind: "repositoryBackup", repositoryMaintenance: true, tier: "long", operation: "maintenance", progressLabel: "正在校验",
        progressCurrent: 40, progressTotal: 100, startedMs: 0,
      }],
    };
    const { result } = renderHook(() => useWriteGuard({ artworkId: "a", action: "提交" }), {
      wrapper: wrapperFor(runtime),
    });
    expect(result.current.disabled).toBe(true);
    expect(result.current.title).toContain("正在校验");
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
});
