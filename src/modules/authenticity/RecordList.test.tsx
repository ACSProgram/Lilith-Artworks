import { t } from "../../shared/i18n";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { RecordList } from "./RecordList";
import type { CertificationRecordSummary } from "./types";

const record: CertificationRecordSummary = {
  id: "record-1",
  artworkId: "artwork-1",
  artworkTitle: "草图作品",
  artworkTrashed: false,
  branchId: "branch-1",
  branchTitle: "Main",
  watermarkId: null,
  trustmarkEnabled: false,
  outputPath: "C:/published/output.jpg",
  outputBytes: 8,
  title: "导出成品",
  creator: "",
  createdMs: 0,
};

describe("RecordList", () => {
  afterEach(cleanup);

  it("marks a search hit whose artwork is in the trash", () => {
    render(
      <RecordList
        records={[{ ...record, artworkTrashed: true }]}
        onNavigate={() => {}}
        compact
      />,
    );

    expect(screen.getByText(t("authenticity.record-list.artwork-trashed"))).toBeTruthy();
  });

  it("does not mark records from an active artwork", () => {
    render(
      <RecordList
        records={[{ ...record, artworkTrashed: false }]}
        onNavigate={() => {}}
        compact
      />,
    );

    expect(screen.queryByText(t("authenticity.record-list.artwork-trashed"))).toBeNull();
  });
});
