import { t } from "../shared/i18n";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ErrorBoundary } from "./ErrorBoundary";

const diagnosticsLog = vi.hoisted(() => vi.fn());
vi.mock("../shared/diagnostics", () => ({ diagnosticsLog }));

function Fallback({ error, retry }: { error: Error; retry: () => void }) {
  return <div>
    <p>fallback: {error.message}</p>
    <button type="button" onClick={retry}>{t("app.action.retry")}</button>
  </div>;
}

/** React 会把捕获到的异常再打一份到 console.error；测试里不需要这层噪声。 */
function muteReactErrorLog() {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
}

function Boom(): never {
  throw new Error("render failed");
}

afterEach(() => {
  cleanup();
  diagnosticsLog.mockClear();
});

describe("ErrorBoundary", () => {
  it("捕获渲染期异常，写诊断日志并渲染兜底", () => {
    muteReactErrorLog();
    render(<ErrorBoundary label="test" fallback={(state) => <Fallback {...state} />}><Boom /></ErrorBoundary>);

    expect(screen.getByText("fallback: render failed")).toBeTruthy();
    expect(diagnosticsLog).toHaveBeenCalledWith(
      "error",
      expect.stringContaining("[boundary] test caught: render failed"),
    );
  });

  it("重试会重挂子树，错误消失后恢复内容", () => {
    muteReactErrorLog();
    let failing = true;
    function Flaky() {
      if (failing) throw new Error("flake");
      return <p>recovered</p>;
    }

    render(<ErrorBoundary label="retry" fallback={(state) => <Fallback {...state} />}><Flaky /></ErrorBoundary>);
    expect(screen.getByText("fallback: flake")).toBeTruthy();

    failing = false;
    fireEvent.click(screen.getByText(t("app.action.retry")));
    expect(screen.getByText("recovered")).toBeTruthy();
  });

  it("resetKeys 变化时自动清除错误，不需要手动重试", () => {
    muteReactErrorLog();
    const { rerender } = render(
      <ErrorBoundary label="workspace" resetKeys={["artwork-a"]} fallback={(state) => <Fallback {...state} />}>
        <Boom />
      </ErrorBoundary>,
    );
    expect(screen.getByText("fallback: render failed")).toBeTruthy();

    rerender(
      <ErrorBoundary label="workspace" resetKeys={["artwork-b"]} fallback={(state) => <Fallback {...state} />}>
        <p>new artwork</p>
      </ErrorBoundary>,
    );
    expect(screen.getByText("new artwork")).toBeTruthy();
  });

  it("没有异常时原样渲染子节点且不写日志", () => {
    render(<ErrorBoundary label="normal" fallback={(state) => <Fallback {...state} />}><p>normal content</p></ErrorBoundary>);

    expect(screen.getByText("normal content")).toBeTruthy();
    expect(diagnosticsLog).not.toHaveBeenCalled();
  });
});
