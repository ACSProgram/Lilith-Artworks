import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { NoticeCenter } from "./NoticeCenter";
import { useNotice } from "./noticeContext";

function Trigger() {
  const { notify } = useNotice();
  return <>
    <button type="button" onClick={() => notify("已完成", "success")}>成功</button>
    <button type="button" onClick={() => notify("失败了")}>错误</button>
    <button type="button" onClick={() => notify("注意", "warning")}>警告</button>
    <button type="button" onClick={() => notify("已取消", "info")}>信息</button>
  </>;
}

describe("NoticeCenter", () => {
  afterEach(cleanup);

  it("renders success notices in the success tone", () => {
    const { container } = render(<NoticeCenter><Trigger /></NoticeCenter>);

    fireEvent.click(screen.getByRole("button", { name: "成功" }));

    const notice = container.querySelector(".notice");
    expect(notice?.className).toContain("is-success");
    expect(notice?.getAttribute("role")).toBe("status");
    expect(screen.getByText("已完成")).toBeTruthy();
  });

  it("keeps errors as alerts and marks warning and info tones", () => {
    const { container } = render(<NoticeCenter><Trigger /></NoticeCenter>);

    fireEvent.click(screen.getByRole("button", { name: "错误" }));
    expect(container.querySelector(".notice")?.className).toContain("is-error");
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "警告" }));
    expect(container.querySelector(".notice")?.className).toContain("is-warning");
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "信息" }));
    expect(container.querySelector(".notice")?.className).toContain("is-info");
    expect(screen.getByRole("status")).toBeTruthy();
  });
});
