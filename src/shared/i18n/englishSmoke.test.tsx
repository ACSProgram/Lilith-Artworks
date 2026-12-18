import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderMessage, resetI18nForTests, setPreference, translateUiText } from "../i18n";
import { errorMessage } from "../errors";
import { enMessages, zhMessages } from "../i18n/messages";
import type { MessageTable } from "../i18n";
import { GeneralSettingsPage } from "../../app/settings/GeneralSettingsPage";
import { StartupScreen } from "../../app/startup/StartupScreen";
import type { StartupController } from "../../app/startup/useStartupController";
import { RuntimeProgressProvider } from "../../app/RuntimeProgressProvider";
import { settings as settingsFixture } from "../../app/repositoryTestSupport";
import { TrashDialog } from "../../modules/library/LibraryDialogs";
import type { LibraryTrashEntry } from "../../modules/library/types";
import { ConfirmDialog as HistoryConfirmDialog } from "../../modules/history/HistoryControls";
import { RecordList } from "../../modules/authenticity/RecordList";
import type { CertificationRecordSummary } from "../../modules/authenticity/types";
import { PinBoardToolbar, type PinBoardToolbarProps } from "../../modules/pin-board/PinBoardToolbar";
import { DEFAULT_PIN_BOARD_INTERACTION, type PinBoardRenderer } from "../../modules/pin-board/renderer";
import type { PinBoardView } from "../../modules/pin-board/types";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const CJK = /[\u4e00-\u9fff]/;
/** 语言自称在英文界面里本来就用中文写，属于有意保留。 */
const INTENTIONAL_CHINESE = ["简体中文"];

/**
 * 英文界面冒烟：不逐句比对译文，而是确认
 * 1) 英文表里没有漏翻的中文（语言标识名这类有意保留的除外）；
 * 2) 各模块的代表性文案在英文下都能拿到英文句子；
 * 3) 错误与进度这类由 key 驱动的通道在英文下输出英文；
 * 4) 关键界面挂载到英文后渲染出来的文字里没有中文（component 内联的硬编码文案会在这里露出来）。
 */
describe("English UI smoke", () => {
  it("keeps the English catalog free of Chinese", () => {
    const allowed = new Set(["settings.general.language-zh-cn"]);
    const offenders: string[] = [];
    for (const [key, value] of Object.entries(enMessages as MessageTable)) {
      if (allowed.has(key)) continue;
      if (CJK.test(value ?? "")) offenders.push(`${key} => ${value ?? ""}`);
    }
    expect(offenders).toEqual([]);
  });

  it("renders representative module text in English", () => {
    const samples: Array<[string, string]> = [
      ["app.tray.show", "Show window"],
      ["app.tray.automatic-backups", "Automatic backups"],
      ["app.tray.quit", "Quit"],
      ["settings.general.language", "Interface language"],
      ["library.trash.title", "Trash"],
      ["history.header.title", "Artwork history"],
      ["authenticity.identification.header-title", "Verify a published image"],
      ["pin-board.title", "Pin board"],
    ];
    for (const [key, expected] of samples) {
      const english = renderMessage(zhMessages, enMessages, "en-US", key);
      expect(english, key).toBe(expected);
      expect(CJK.test(english), key).toBe(false);
    }
  });

  it("renders errors and progress callbacks in English", () => {
    resetI18nForTests();
    act(() => setPreference("en-US"));
    const error = { code: "invalid_input", text: { key: "errors.common.unknown" }, detail: null };
    expect(errorMessage(error)).toBe("An unknown error occurred");
    expect(translateUiText({ key: "progress.backup.copying-files" })).toBe(
      "Copying repository files",
    );
    // 参数值是后端子文本时也要按英文展开。
    expect(
      translateUiText({
        key: "common.write-guard.action-unavailable",
        params: { action: 'i18n:v1:{"key":"common.label.pin-board"}' },
      }),
    ).toContain("pin board");
  });
});

describe("English surfaces", () => {
  beforeEach(() => {
    resetI18nForTests();
    setPreference("en-US");
  });
  afterEach(() => {
    cleanup();
    resetI18nForTests();
  });

  it("renders the start screen without Chinese", () => {
    const { container } = render(<StartupScreen controller={startupController()} />);
    expectBecauseEnglish(container.textContent ?? "");
    expect(container.textContent).toContain("Choose repository folder");
  });

  it("renders the start screen error and settings page without Chinese", () => {
    const { container } = render(
      <StartupScreen controller={startupController({ error: "errors.common.unknown" })} />,
    );
    expectBecauseEnglish(container.textContent ?? "");
    cleanup();

    const snapshot = settingsFixture("F:\\Artworks");
    const { container: settingsContainer } = render(
      <GeneralSettingsPage
        draft={snapshot.settings}
        snapshot={snapshot}
        update={() => undefined}
        openFolder={async () => undefined}
      />,
    );
    expectBecauseEnglish(settingsContainer.textContent ?? "");
    expect(settingsContainer.textContent).toContain("Interface language");
  });

  it("renders the trash dialog and history confirmation without Chinese", () => {
    const { container } = render(
      <TrashDialog
        entries={[trashEntry()]}
        externalArtworks={[]}
        busy={false}
        cleanupFailures={[]}
        onClose={() => undefined}
        onRestore={async () => undefined}
        onDelete={async () => undefined}
        onEmpty={async () => undefined}
        onRetryCleanup={async () => undefined}
      />,
    );
    expectBecauseEnglish(container.textContent ?? "");
    expect(container.textContent).toContain("Trash");
    cleanup();

    const { container: confirmContainer } = render(
      <HistoryConfirmDialog
        request={{ kind: "compact", selectedCount: 3 }}
        busy={false}
        onClose={() => undefined}
        onConfirm={() => undefined}
      />,
    );
    expectBecauseEnglish(confirmContainer.textContent ?? "");
  });

  it("renders certification records and the pin board toolbar without Chinese", () => {
    const { container } = render(<RecordList records={[record()]} onNavigate={() => undefined} />);
    expectBecauseEnglish(container.textContent ?? "");
    expect(container.textContent).toContain("Branch export records");
    cleanup();

    const { container: toolbarContainer } = render(
      <RuntimeProgressProvider>
        <PinBoardToolbar {...pinBoardToolbarProps()} />
      </RuntimeProgressProvider>,
    );
    expectBecauseEnglish(toolbarContainer.textContent ?? "");
    // 工具条的按钮文案都来自 `title`/`aria-label`，一并检查。
    const labels = [...toolbarContainer.querySelectorAll("button")]
      .map((button) => `${button.getAttribute("aria-label") ?? ""} ${button.getAttribute("title") ?? ""}`)
      .join(" ");
    expectBecauseEnglish(labels);
  });
});

function expectBecauseEnglish(text: string) {
  const stripped = INTENTIONAL_CHINESE.reduce((rest, allowed) => rest.split(allowed).join(""), text);
  expect(CJK.test(stripped), stripped).toBe(false);
}

function startupController(overrides: Partial<StartupController> = {}): StartupController {
  return {
    phase: "state",
    startup: { status: "noAddress", path: "", targetVersion: 7, oldRootKept: false },
    selfCheck: null,
    progress: null,
    error: null,
    backupReport: null,
    backupBusy: false,
    backupCanCancel: false,
    ready: false,
    repositoryRevision: 0,
    hasPendingDecision: false,
    chooseRepository: async () => undefined,
    retryProbe: async () => undefined,
    createRepository: async () => undefined,
    runUpgrade: async () => undefined,
    cancelUpgrade: async () => undefined,
    runSelfCheck: async () => undefined,
    clearStaleMaintenance: async () => undefined,
    backupRepository: async () => undefined,
    cancelBackup: async () => undefined,
    quit: async () => undefined,
    ...overrides,
  };
}

function trashEntry(): LibraryTrashEntry {
  return {
    id: "entry-1",
    kind: "artwork",
    title: "Sketch",
    deletedMs: 1_700_000_000_000,
    descendantCount: 0,
    artworkCount: 1,
    originalParentTitle: null,
  };
}

function record(): CertificationRecordSummary {
  return {
    id: "record-1",
    artworkId: "artwork-a",
    artworkTitle: "Sketch",
    branchId: "branch-1",
    branchTitle: "Main",
    watermarkId: null,
    trustmarkEnabled: false,
    outputPath: "F:\\Artworks\\artwork-a\\published\\record-1.jpg",
    outputBytes: 2_048,
    title: "Published image",
    creator: "Artist",
    createdMs: 1_700_000_000_000,
  };
}

function pinBoardToolbarProps(): PinBoardToolbarProps {
  const view: PinBoardView = {
    boardId: 1,
    name: "Board",
    items: [],
    missingTextures: 0,
    revision: "r1",
    nowStep: 0,
  };
  const noop = () => undefined;
  return {
    artworkId: "artwork-a",
    sidebar: true,
    title: "Board",
    view,
    renderer: {} as unknown as PinBoardRenderer,
    interaction: { ...DEFAULT_PIN_BOARD_INTERACTION, locked: false },
    clipboardCount: 0,
    transferBusy: false,
    fullscreen: false,
    drawbarVisible: true,
    settings: {
      arrangementGapRatio: 0.06,
      textureCacheLevel: "medium",
      autosave: false,
      lockShortcut: "CommandOrControl+R",
      fullscreenShortcut: "F11",
    },
    run: (action) => action(),
    onToggleSidebar: noop,
    onToggleDrawbar: noop,
    onCopy: noop,
    onCopyClipboard: noop,
    onPaste: noop,
    onImport: noop,
    onAddText: noop,
    onExport: noop,
    onExportCanvas: noop,
    onToggleLock: noop,
    onToggleFullscreen: noop,
    onSave: noop,
  };
}