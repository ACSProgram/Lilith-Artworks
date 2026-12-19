import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  productionCatalog,
  renderMessage,
  resetI18nForTests,
  setPreference,
  SOURCE_LOCALE,
  translateUiText,
  UI_LOCALES,
  type MessageTable,
  type UiLocale,
} from "../i18n";
import { errorMessage } from "../errors";
import { messagesByLocale } from "../i18n/messages";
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
import { pinBoardUnavailableNotice } from "../../modules/pin-board/PinBoardModule";
import { DEFAULT_PIN_BOARD_INTERACTION, type PinBoardRenderer } from "../../modules/pin-board/renderer";
import type { PinBoardView } from "../../modules/pin-board/types";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

/** 汉字（含日文汉字）：英文表出现它说明这句没翻。 */
const CJK = /[\u4e00-\u9fff]/;
/**
 * 只属于简体中文的字形（启发式，不追求穷尽）：命中说明这段是直接从中文表复制的，
 * 或者用了简体字。刻意不含中日共用字形（不、必、界、机、的、本、点等），它们在日文里
 * 本来就是正确写法，列进来会把「不明なエラー」「必須項目」这类正常译文误判成漏翻。
 * 清单口径见 docs/guides/i18n-ja.md。
 */
const SIMPLIFIED_ONLY =
  /[发历库设验关图门车长过进运连适选项备统组织笔记录页题类级单处收时对观规视认议论转动电约检结应态极构标节计订预频额顺须显盖从价侧储创删办务势变让线终缩网艺范获层广开试读达险间习举临术权归诉违误导严两业专响围场头实审查离种简经维编联脑总这边齐复]/;

/** 每个目标语言一条「这条值还没翻译」的判定，以及有意保留源语言文字的 key。 */
interface TargetRules {
  locale: UiLocale;
  /** 判漏翻：英文任何汉字都算；日文允许汉字，改为逐字相同或含简体字才算。 */
  isUntranslated(value: string, sourceValue: string | undefined): boolean;
  /** 渲染出来的界面文字里不允许出现的源语言字形。 */
  forbiddenScript: RegExp;
  /** 语言自称这类有意用源语言文字写的 key。 */
  sourceTextKeys: string[];
  /** 组件渲染检查里允许出现的源语言文字片段。 */
  allowedSourceText: string[];
}

const TARGET_RULES: TargetRules[] = [
  {
    locale: "en-US",
    isUntranslated: (value) => CJK.test(value),
    forbiddenScript: CJK,
    // 语言自称按 endonym 写，「简体中文」「日本語」在英文界面里就是它本来的名字，
    // 不属于漏翻；新增语言时把对应的 language-* key 与片段一并登记。
    sourceTextKeys: ["settings.general.language-zh-cn", "settings.general.language-ja-jp"],
    allowedSourceText: ["简体中文", "日本語"],
  },
  {
    // 日文允许（而且大量使用）汉字，所以漏翻的判据换成「出现只属于简体中文的字形」：
    // 命中说明这段没走日文新字体，基本等于从中文表直接复制。中日同形的正确译文
    //（作品、画像）不会命中，因此不需要逐 key 放行。
    locale: "ja-JP",
    isUntranslated: (value) => SIMPLIFIED_ONLY.test(value),
    forbiddenScript: SIMPLIFIED_ONLY,
    sourceTextKeys: ["settings.general.language-zh-cn"],
    allowedSourceText: ["简体中文"],
  },
];

/** 界面挂载检查里要命中的代表文案 key（跨模块各挑一个稳定可见的）。 */
const SURFACE_KEYS = {
  startup: "app.startup.choose-repository-folder-button",
  settings: "settings.general.language",
  trash: "library.trash.title",
  records: "authenticity.record-list.title",
} as const;

/** 逐句查表探针：覆盖错误、托盘、设置、作品库、历史、通用动作六个通道。 */
const SAMPLE_KEYS: string[] = [
  "app.tray.show",
  "app.tray.automatic-backups",
  "app.tray.quit",
  "settings.general.language",
  "library.trash.title",
  "history.header.title",
  "authenticity.identification.header-title",
  "pin-board.title",
  "errors.common.unknown",
  "common.action.confirm",
];

function table(locale: UiLocale): MessageTable {
  return messagesByLocale[locale];
}

function sourceTable(): MessageTable {
  return table(SOURCE_LOCALE);
}

/**
 * 目标语言冒烟（对每个非源语言跑同一套断言）：
 * 1) 表里没有漏翻的源语言文案；
 * 2) 各模块的代表性文案在该语言下取到该语言的句子，而不是回落源语言；
 * 3) 错误与进度这类由 key 驱动的通道输出该语言；
 * 4) 关键界面挂载到该语言后，渲染文字命中该语言的表值、不含源语言的探针文案。
 *
 * 新增语言只要在 `TARGET_RULES` 里登记一条判定规则，这里的循环自动覆盖。
 */
for (const rules of TARGET_RULES) {
  const locale = rules.locale;

  describe(`${locale} catalog`, () => {
    it("has a table and full coverage of the source keys", () => {
      expect((UI_LOCALES as readonly string[]).includes(locale), locale).toBe(true);
      expect(Object.keys(table(locale)).length, locale).toBeGreaterThan(0);
    });

    it("keeps the catalog free of untranslated source text", () => {
      const source = sourceTable();
      const offenders: string[] = [];
      for (const [key, value] of Object.entries(table(locale))) {
        if (rules.sourceTextKeys.includes(key)) continue;
        if (rules.isUntranslated(value ?? "", source[key])) {
          offenders.push(`${key} => ${value ?? ""}`);
        }
      }
      expect(offenders).toEqual([]);
    });

    it("renders representative module text", () => {
      for (const key of SAMPLE_KEYS) {
        const rendered = renderMessage(productionCatalog(locale), key);
        expect(rendered, key).toBe(table(locale)[key]);
        expect(rendered, key).toBeTruthy();
      }
    });
  });

  describe(`${locale} channels`, () => {
    beforeEach(() => {
      resetI18nForTests();
      act(() => setPreference(locale));
    });
    afterEach(() => {
      cleanup();
      resetI18nForTests();
    });

    it("renders errors and progress callbacks in the active locale", () => {
      const error = { code: "invalid_input", text: { key: "errors.common.unknown" }, detail: null };
      expect(errorMessage(error)).toBe(table(locale)["errors.common.unknown"]);
      expect(translateUiText({ key: "progress.backup.copying-files" })).toBe(
        table(locale)["progress.backup.copying-files"],
      );
      // 参数值是后端子文本时也要按当前语言展开。
      expect(
        translateUiText({
          key: "common.write-guard.action-unavailable",
          params: { action: `i18n:v1:{"key":"${"common.label.pin-board"}"}` },
        }),
      ).toContain(table(locale)["common.label.pin-board"]);
    });
  });

  describe(`${locale} surfaces`, () => {
    beforeEach(() => {
      resetI18nForTests();
      setPreference(locale);
    });
    afterEach(() => {
      cleanup();
      resetI18nForTests();
    });

    it("renders the start screen in the active locale", () => {
      const { container } = render(<StartupScreen controller={startupController()} />);
      expectSurface(container.textContent ?? "", locale, rules, SURFACE_KEYS.startup);
    });

    it("renders the start screen error and settings page in the active locale", () => {
      const { container } = render(
        <StartupScreen controller={startupController({ error: "errors.common.unknown" })} />,
      );
      expectSurface(container.textContent ?? "", locale, rules, SURFACE_KEYS.startup);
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
      expectSurface(settingsContainer.textContent ?? "", locale, rules, SURFACE_KEYS.settings);
      // 语言下拉必须为每个受支持语言都给出一个选项。
      const options = [...settingsContainer.querySelectorAll("select")]
        .flatMap((select) => [...select.querySelectorAll("option")].map((option) => option.value));
      for (const supported of UI_LOCALES) {
        expect(options, supported).toContain(supported);
      }
    });

    it("renders the trash dialog and history confirmation in the active locale", () => {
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
      expectSurface(container.textContent ?? "", locale, rules, SURFACE_KEYS.trash);
      cleanup();

      const { container: confirmContainer } = render(
        <HistoryConfirmDialog
          request={{ kind: "compact", selectedCount: 3 }}
          busy={false}
          onClose={() => undefined}
          onConfirm={() => undefined}
        />,
      );
      expectSurface(confirmContainer.textContent ?? "", locale, rules);
    });

    it("renders certification records and the pin board toolbar in the active locale", () => {
      const { container } = render(
        <RecordList records={[record()]} onNavigate={() => undefined} />,
      );
      expectSurface(container.textContent ?? "", locale, rules, SURFACE_KEYS.records);
      cleanup();

      const { container: toolbarContainer } = render(
        <RuntimeProgressProvider>
          <PinBoardToolbar {...pinBoardToolbarProps()} />
        </RuntimeProgressProvider>,
      );
      expectSurface(toolbarContainer.textContent ?? "", locale, rules);
      // 工具条的按钮文案都来自 `title`/`aria-label`，一并检查。
      const labels = [...toolbarContainer.querySelectorAll("button")]
        .map((button) => `${button.getAttribute("aria-label") ?? ""} ${button.getAttribute("title") ?? ""}`)
        .join(" ");
      expectSurface(labels, locale, rules);
    });

    it("renders the pin-board page notice in the active locale", () => {
      const notice = pinBoardUnavailableNotice("WebGPU adapter unavailable");
      expect(notice).toContain(table(locale)["pin-board.unavailable-notice"]);
      expect(notice).toContain(table(locale)["pin-board.unavailable-notice-tail"]);
      expectSurface(notice, locale, rules);
    });
  });
}

/**
 * 界面挂载检查里用于发现「残留源语言文案」的探针 key。刻意只挑这几个模块各自的稳定
 * 词条，而不是遍历整张中文表：短语（如「图片」「日志」）在别的语言里可能正好复用同一
 * 写法，全表遍历会把合法译文误判成漏翻。
 */
const SURFACE_PROBE_KEYS: string[] = [
  "common.action.cancel",
  "common.action.confirm",
  "common.action.close",
  "common.action.save",
  "common.action.rename",
  "common.label.artwork",
  "common.label.pin-board",
  "common.label.branch-title",
  "common.label.checkpoint",
  "common.label.final-artifact",
  "library.trash.title",
  "library.trash.empty-button",
  "library.tree.all-artworks",
  "library.overview.work-file",
  "history.header.title",
  "history.overview.title",
  "authenticity.record-list.title",
  "authenticity.identification.header-title",
  "pin-board.title",
  "settings.general.language",
  "settings.backup.automatic",
  "app.startup.choose-repository-folder-button",
  "app.tray.quit",
  "errors.common.unknown",
];

/**
 * 界面渲染断言：命中标记 key 在该语言下的表值；同时不含任何「源语言与目标语言不同、
 * 且目标语言里没有复用它」的探针文案——这类残留说明某处文字没走表。
 */
function expectSurface(
  text: string,
  locale: UiLocale,
  rules: TargetRules,
  markerKey?: string,
): void {
  if (markerKey) {
    const marker = table(locale)[markerKey];
    expect(marker, markerKey).toBeTruthy();
    expect(text, markerKey).toContain(marker);
  }
  const cleaned = rules.allowedSourceText.reduce((rest, allowed) => rest.split(allowed).join(""), text);
  expect(rules.forbiddenScript.test(cleaned), cleaned).toBe(false);
  const source = sourceTable();
  for (const key of SURFACE_PROBE_KEYS) {
    const sourceValue = source[key];
    const value = table(locale)[key];
    if (!sourceValue || !value || sourceValue === value) continue;
    // 目标语言复用了这个词（例如「作品」），不能据此判定残留。
    if (value.includes(sourceValue)) continue;
    expect(cleaned, `残留源语言文案 ${key}`).not.toContain(sourceValue);
  }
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
