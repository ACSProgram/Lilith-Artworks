import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { NoticeCenter } from "./NoticeCenter";
import { useNotice } from "./noticeContext";

function Trigger() {
  const { notify } = useNotice();
  return <>
    <button type="button" onClick={() => notify("success notice", "success")}>ok</button>
    <button type="button" onClick={() => notify("error notice")}>error</button>
    <button type="button" onClick={() => notify("warning notice", "warning")}>warning</button>
    <button type="button" onClick={() => notify("info notice", "info")}>info</button>
  </>;
}

describe("NoticeCenter", () => {
  afterEach(cleanup);

  it("renders success notices in the success tone", () => {
    const { container } = render(<NoticeCenter><Trigger /></NoticeCenter>);

    fireEvent.click(screen.getByRole("button", { name: "ok" }));

    const notice = container.querySelector(".notice");
    expect(notice?.className).toContain("is-success");
    expect(notice?.getAttribute("role")).toBe("status");
    expect(screen.getByText("success notice")).toBeTruthy();
  });

  it("keeps errors as alerts and marks warning and info tones", () => {
    const { container } = render(<NoticeCenter><Trigger /></NoticeCenter>);

    fireEvent.click(screen.getByRole("button", { name: "error" }));
    expect(container.querySelector(".notice")?.className).toContain("is-error");
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "warning" }));
    expect(container.querySelector(".notice")?.className).toContain("is-warning");
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "info" }));
    expect(container.querySelector(".notice")?.className).toContain("is-info");
    expect(screen.getByRole("status")).toBeTruthy();
  });
});
