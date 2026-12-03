import { describe, expect, it } from "vitest";
import type { ExternalArtworkDetail, ExternalArtworkState } from "../types";
import { groupRelocationTargets, parentDirectory } from "./externalArtworkGroups";

function work(
  artworkId: string,
  storageRoot: string,
  state: ExternalArtworkState = "offline",
): ExternalArtworkDetail {
  return {
    artworkId,
    title: artworkId,
    storageRoot,
    trashed: false,
    state,
    detail: null,
    schemaVersion: null,
    managedBytes: null,
    managedFiles: null,
    otherEntries: null,
  };
}

describe("parentDirectory", () => {
  it("keeps the drive root of a work stored directly on it", () => {
    expect(parentDirectory("D:\\Piece")).toBe("D:\\");
    expect(parentDirectory("D:/Piece")).toBe("D:/");
  });

  it("ignores a trailing separator", () => {
    expect(parentDirectory("E:\\Art\\Piece\\")).toBe("E:\\Art");
  });
});

describe("groupRelocationTargets", () => {
  it("groups offline works by their original parent directory", () => {
    const groups = groupRelocationTargets([
      work("a", "E:\\Art\\A"),
      work("b", "E:\\Art\\B"),
      work("c", "F:\\Other\\C"),
    ]);

    expect(groups.map((group) => [group.directory, group.works.length])).toEqual([
      ["E:\\Art", 2],
      ["F:\\Other", 1],
    ]);
  });

  it("leaves works the batch entry cannot relocate out of the groups", () => {
    // 批量重新定位在后端只处理作品库不在的离线作品：其余状态列进分组会被静默忽略。
    const groups = groupRelocationTargets([
      work("ready", "E:\\Art\\Ready", "ready"),
      work("migrating", "E:\\Art\\Migrating", "notMigrated"),
      work("foreign", "E:\\Art\\Foreign", "foreignDatabase"),
      work("corrupt", "E:\\Art\\Corrupt", "corrupt"),
      work("unavailable", "E:\\Art\\Unavailable", "unavailable"),
      work("version", "E:\\Art\\Version", "versionMismatch"),
    ]);

    expect(groups).toEqual([]);
  });

  it("sorts bigger groups first so the disk needing the most attention is on top", () => {
    const groups = groupRelocationTargets([
      work("a", "F:\\One\\A"),
      work("b", "E:\\Art\\B"),
      work("c", "E:\\Art\\C"),
      work("d", "E:\\Art\\D"),
    ]);

    expect(groups.map((group) => group.directory)).toEqual(["E:\\Art", "F:\\One"]);
  });
});
