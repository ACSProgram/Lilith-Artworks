import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { invokeCommand, invokeCommandWithBody, type CommandErrorFields } from "./tauri";

beforeEach(() => {
  invoke.mockReset();
});

describe("invokeCommand error normalization", () => {
  it("copies code, kind, retryable, operationId and text onto the Error", async () => {
    invoke.mockRejectedValue({
      message: "发生了未知错误",
      code: "io_failed",
      kind: "io",
      retryable: true,
      operationId: "op-1",
      text: { key: "errors.common.unknown", params: { detail: "磁盘错误" } },
    });

    const error = (await invokeCommand("demo").catch((value: unknown) => value)) as Error &
      CommandErrorFields;

    expect(error).toBeInstanceOf(Error);
    expect(error.message).toBe("发生了未知错误");
    expect(error.code).toBe("io_failed");
    expect(error.kind).toBe("io");
    expect(error.retryable).toBe(true);
    expect(error.operationId).toBe("op-1");
    expect(error.text).toEqual({
      key: "errors.common.unknown",
      params: { detail: "磁盘错误" },
    });
  });

  it("keeps legacy string errors unchanged", async () => {
    invoke.mockRejectedValue("旧命令错误");

    const error = await invokeCommand("demo").catch((value: unknown) => value);

    expect(error).toBe("旧命令错误");
  });

  it("normalizes errors from raw-body commands the same way", async () => {
    invoke.mockRejectedValue({
      message: "仓库正忙",
      code: "repository_busy",
      retryable: true,
      text: "仓库正忙",
    });

    const error = (await invokeCommandWithBody("demo", new Uint8Array([1]), {
      x: "0",
    }).catch((value: unknown) => value)) as Error & CommandErrorFields;

    expect(error.code).toBe("repository_busy");
    expect(error.retryable).toBe(true);
    expect(error.text).toBe("仓库正忙");
  });
});
