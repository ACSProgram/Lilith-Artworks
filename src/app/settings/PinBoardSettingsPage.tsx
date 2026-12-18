import { Fragment } from "react";
import {
  BookOpen, Eye, FolderOpen, Images, Keyboard, Layers, LogOut,
  MousePointer2, MoveHorizontal, Pencil, Save, X,
  type LucideIcon,
} from "lucide-react";
import { PIN_BOARD_ARRANGEMENT_GAP_RATIO_MAX } from "../../modules/pin-board/PinBoardModule";
import { shortcutFromEvent, shortcutLabel } from "../settingsShortcuts";
import type { AppSettings } from "../types";
import type { SettingsUpdate } from "./shared";
import { type MessageKey, useT } from "../../shared/i18n/index";

/**
 * 素材板操作手册内容。与 `renderer.ts` 的交互实现一一对应：改动交互时同步更新此处，
 * 保证设置页展示的操作说明与实际行为一致。`keys` 中的每一项渲染为一个按键胶囊。
 */
const PIN_BOARD_MANUAL: Array<{
  title: MessageKey;
  icon: LucideIcon;
  items: Array<{ label: MessageKey; detail: MessageKey; keys?: MessageKey[] }>;
}> = [
  {
    title: "settings.pin-board.manual-group.view",
    icon: Eye,
    items: [
      { label: "settings.pin-board.manual.zoom.label", detail: "settings.pin-board.manual.zoom.detail", keys: ["settings.pin-board.manual.key.wheel"] },
      { label: "settings.pin-board.manual.pan.label", detail: "settings.pin-board.manual.pan.detail", keys: ["settings.pin-board.manual.key.middle-drag"] },
      { label: "settings.pin-board.manual.reset.label", detail: "settings.pin-board.manual.reset.detail" },
    ],
  },
  {
    title: "settings.pin-board.manual-group.select",
    icon: MousePointer2,
    items: [
      { label: "settings.pin-board.manual.single.label", detail: "settings.pin-board.manual.single.detail", keys: ["settings.pin-board.manual.key.left-click"] },
      { label: "settings.pin-board.manual.toggle.label", detail: "settings.pin-board.manual.toggle.detail", keys: ["settings.pin-board.manual.key.ctrl-shift", "settings.pin-board.manual.key.click"] },
      { label: "settings.pin-board.manual.marquee.label", detail: "settings.pin-board.manual.marquee.detail", keys: ["settings.pin-board.manual.key.blank-drag"] },
      { label: "settings.pin-board.manual.add-marquee.label", detail: "settings.pin-board.manual.add-marquee.detail", keys: ["settings.pin-board.manual.key.ctrl-shift", "settings.pin-board.manual.key.drag"] },
      { label: "settings.pin-board.manual.select-all.label", detail: "settings.pin-board.manual.select-all.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.a"] },
      { label: "settings.pin-board.manual.clear-select.label", detail: "settings.pin-board.manual.clear-select.detail", keys: ["settings.pin-board.manual.key.blank-click"] },
    ],
  },
  {
    title: "settings.pin-board.manual-group.edit",
    icon: Pencil,
    items: [
      { label: "settings.pin-board.manual.move.label", detail: "settings.pin-board.manual.move.detail", keys: ["settings.pin-board.manual.key.drag-image"] },
      { label: "settings.pin-board.manual.rotate.label", detail: "settings.pin-board.manual.rotate.detail", keys: ["settings.pin-board.manual.key.drag-handle"] },
      { label: "settings.pin-board.manual.scale.label", detail: "settings.pin-board.manual.scale.detail", keys: ["settings.pin-board.manual.key.drag-handle"] },
      { label: "settings.pin-board.manual.arrange.label", detail: "settings.pin-board.manual.arrange.detail" },
      { label: "settings.pin-board.manual.delete.label", detail: "settings.pin-board.manual.delete.detail", keys: ["settings.pin-board.manual.key.delete"] },
      { label: "settings.pin-board.manual.undo.label", detail: "settings.pin-board.manual.undo.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.z"] },
      { label: "settings.pin-board.manual.redo.label", detail: "settings.pin-board.manual.redo.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.y"] },
      { label: "settings.pin-board.manual.copy.label", detail: "settings.pin-board.manual.copy.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.c"] },
      { label: "settings.pin-board.manual.paste.label", detail: "settings.pin-board.manual.paste.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.v"] },
    ],
  },
  {
    title: "settings.pin-board.manual-group.files",
    icon: FolderOpen,
    items: [
      { label: "settings.pin-board.manual.import.label", detail: "settings.pin-board.manual.import.detail", keys: ["settings.pin-board.manual.key.drop-file"] },
      { label: "settings.pin-board.manual.add-text.label", detail: "settings.pin-board.manual.add-text.detail" },
      { label: "settings.pin-board.manual.export.label", detail: "settings.pin-board.manual.export.detail" },
      { label: "settings.pin-board.manual.copy-clipboard.label", detail: "settings.pin-board.manual.copy-clipboard.detail" },
      { label: "settings.pin-board.manual.save.label", detail: "settings.pin-board.manual.save.detail", keys: ["settings.pin-board.manual.key.ctrl", "settings.pin-board.manual.key.s"] },
      { label: "settings.pin-board.manual.lock-fullscreen.label", detail: "settings.pin-board.manual.lock-fullscreen.detail" },
    ],
  },
];

interface PinBoardSettingsPageProps {
  draft: AppSettings;
  update: SettingsUpdate;
  setPinBoardShortcut: (
    key: "lockShortcut" | "fullscreenShortcut",
    shortcut: string,
  ) => void;
}

export function PinBoardSettingsPage({
  draft,
  update,
  setPinBoardShortcut,
}: PinBoardSettingsPageProps) {
  const t = useT();
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><Images aria-hidden="true" size={17} /><h3>{t("settings.pin-board.title")}</h3></div>
      <div className="settings-preference-list">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Layers aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.pin-board.texture-cache-level")}</strong>
            <small>
              {t("settings.pin-board.texture-cache-description")}</small>
          </span>
          <div
            className="segmented-control pin-board-cache-control"
            role="radiogroup"
            aria-label={t("settings.pin-board.texture-cache-level")}
          >
            {([
              { level: "low", label: t("settings.pin-board.cache-low"), memory: t("settings.pin-board.cache-low-memory") },
              { level: "medium", label: t("settings.pin-board.cache-medium"), memory: t("settings.pin-board.cache-medium-memory") },
              { level: "high", label: t("settings.pin-board.cache-high"), memory: t("settings.pin-board.cache-high-memory") },
            ] as const).map(({ level, label, memory }) => (
              <button
                key={level}
                type="button"
                role="radio"
                aria-checked={draft.pinBoard.textureCacheLevel === level}
                className={draft.pinBoard.textureCacheLevel === level ? "active" : ""}
                onClick={() => update({ pinBoard: { ...draft.pinBoard, textureCacheLevel: level } })}
              >
                <strong>{label}</strong>
                <small>{memory}</small>
              </button>
            ))}
          </div>
        </div>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><MoveHorizontal aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <label htmlFor="pin-board-arrangement-gap"><strong>{t("settings.pin-board.arrangement-gap")}</strong></label>
            <small>{t("settings.pin-board.arrangement-gap-description")}</small>
          </span>
          <input
            id="pin-board-arrangement-gap"
            className="number-control"
            type="number"
            min={0}
            max={Math.round(PIN_BOARD_ARRANGEMENT_GAP_RATIO_MAX * 100)}
            step={1}
            value={Math.round(draft.pinBoard.arrangementGapRatio * 100)}
            onChange={(event) => update({
              pinBoard: {
                ...draft.pinBoard,
                arrangementGapRatio: Math.min(
                  PIN_BOARD_ARRANGEMENT_GAP_RATIO_MAX,
                  Math.max(0, Number(event.target.value) || 0) / 100,
                ),
              },
            })}
          />
        </div>
        <label className="settings-preference-row">
          <span className="settings-row-icon"><Save aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.pin-board.autosave")}</strong>
            <small>{t("settings.pin-board.autosave-description")}</small>
          </span>
          <input className="switch-input" type="checkbox" checked={draft.pinBoard.autosave} onChange={(event) => update({ pinBoard: { ...draft.pinBoard, autosave: event.target.checked } })} />
        </label>
        <label className="settings-preference-row">
          <span className="settings-row-icon"><LogOut aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.pin-board.save-on-exit")}</strong>
            <small>{t("settings.pin-board.save-on-exit-description")}</small>
          </span>
          <input className="switch-input" type="checkbox" checked={draft.pinBoard.saveOnExit} onChange={(event) => update({ pinBoard: { ...draft.pinBoard, saveOnExit: event.target.checked } })} />
        </label>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Keyboard aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <label htmlFor="pin-board-lock-shortcut"><strong>{t("settings.pin-board.lock-shortcut")}</strong></label>
            <small>{t("settings.pin-board.lock-shortcut-description")}</small>
          </span>
          <div className="shortcut-control">
            <Keyboard size={16} aria-hidden="true" />
            <input
              id="pin-board-lock-shortcut"
              className="shortcut-input"
              value={shortcutLabel(draft.pinBoard.lockShortcut)}
              placeholder={t("settings.pin-board.shortcut-unset")}
              readOnly
              spellCheck={false}
              onKeyDown={(event) => {
                if (event.key === "Backspace" || event.key === "Delete") {
                  event.preventDefault();
                  setPinBoardShortcut("lockShortcut", "");
                  return;
                }
                const shortcut = shortcutFromEvent(event, true);
                if (!shortcut) return;
                event.preventDefault();
                setPinBoardShortcut("lockShortcut", shortcut);
              }}
              onFocus={(event) => event.currentTarget.select()}
            />
            {draft.pinBoard.lockShortcut && (
              <button
                className="icon-button"
                type="button"
                title={t("settings.pin-board.clear-lock-shortcut")}
                aria-label={t("settings.pin-board.clear-lock-shortcut")}
                onClick={() => setPinBoardShortcut("lockShortcut", "")}
              >
                <X size={15} />
              </button>
            )}
          </div>
        </div>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Keyboard aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <label htmlFor="pin-board-fullscreen-shortcut"><strong>{t("settings.pin-board.fullscreen-shortcut")}</strong></label>
            <small>{t("settings.pin-board.fullscreen-shortcut-description")}</small>
          </span>
          <div className="shortcut-control">
            <Keyboard size={16} aria-hidden="true" />
            <input
              id="pin-board-fullscreen-shortcut"
              className="shortcut-input"
              value={shortcutLabel(draft.pinBoard.fullscreenShortcut)}
              placeholder={t("settings.pin-board.shortcut-unset")}
              readOnly
              spellCheck={false}
              onKeyDown={(event) => {
                if (event.key === "Backspace" || event.key === "Delete") {
                  event.preventDefault();
                  setPinBoardShortcut("fullscreenShortcut", "");
                  return;
                }
                const shortcut = shortcutFromEvent(event, true);
                if (!shortcut) return;
                event.preventDefault();
                setPinBoardShortcut("fullscreenShortcut", shortcut);
              }}
              onFocus={(event) => event.currentTarget.select()}
            />
            {draft.pinBoard.fullscreenShortcut && (
              <button
                className="icon-button"
                type="button"
                title={t("settings.pin-board.clear-fullscreen-shortcut")}
                aria-label={t("settings.pin-board.clear-fullscreen-shortcut")}
                onClick={() => setPinBoardShortcut("fullscreenShortcut", "")}
              >
                <X size={15} />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
    <div className="settings-section">
      <div className="settings-section-title"><BookOpen aria-hidden="true" size={17} /><h3>{t("settings.pin-board.manual-title")}</h3></div>
      <div className="pin-board-manual">
        {PIN_BOARD_MANUAL.map((group) => {
          const GroupIcon = group.icon;
          return (
            <section className="pin-board-manual-group" key={group.title}>
              <header><GroupIcon aria-hidden="true" size={15} /><h4>{t(group.title)}</h4></header>
              <div className="pin-board-manual-rows">
                {group.items.map((item) => (
                  <div className="pin-board-manual-row" key={item.label}>
                    <span className="pin-board-manual-label">{t(item.label)}</span>
                    <span className="pin-board-manual-detail">{t(item.detail)}</span>
                    <span className="pin-board-manual-keys">
                      {item.keys?.map((key, index) => (
                        <Fragment key={key}>
                          {index > 0 && <span className="pin-board-manual-plus" aria-hidden="true">+</span>}
                          <kbd>{t(key)}</kbd>
                        </Fragment>
                      ))}
                    </span>
                  </div>
                ))}
              </div>
            </section>
          );
        })}
      </div>
    </div>
  </>;
}
