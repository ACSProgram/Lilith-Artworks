import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { RuntimeProgressProvider } from "./RuntimeProgressProvider";
import { useRuntimeProgress } from "../shared/runtimeProgressContext";

const appApi = vi.hoisted(() => ({
  cancelBackupOperation: vi.fn(async () => true),
  getBackupRuntimeStatus: vi.fn(async () => ({
    busy: true,
    activeBranchId: null,
    taskKind: "userOperation",
    operation: null,
    progressLabel: null,
    progressCurrent: 0,
    progressTotal: 0,
    automaticScheduling: false,
    completionRevision: 0,
    tasks: [{ operationId: "unrelated-operation" }],
  })),
}));

vi.mock("./api", () => ({ appApi }));
vi.mock("../shared/useRuntimeSubscription", () => ({
  useRuntimeSubscription: () => undefined,
}));

function CancelWithoutTarget() {
  const { cancel, refresh, runtime } = useRuntimeProgress();
  return <>
    <span>{runtime.tasks?.[0]?.operationId}</span>
    <button type="button" onClick={() => void refresh()}>刷新</button>
    <button type="button" onClick={() => void cancel(null)}>取消空目标</button>
    <button type="button" onClick={() => void cancel()}>取消未指定目标</button>
  </>;
}

describe("RuntimeProgressProvider cancellation routing", () => {
  it("does not cancel another task when the caller has no operation ID", async () => {
    render(
      <RuntimeProgressProvider>
        <CancelWithoutTarget />
      </RuntimeProgressProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => expect(screen.getByText("unrelated-operation")).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "取消空目标" }));
    fireEvent.click(screen.getByRole("button", { name: "取消未指定目标" }));

    expect(appApi.cancelBackupOperation).not.toHaveBeenCalled();
  });
});
