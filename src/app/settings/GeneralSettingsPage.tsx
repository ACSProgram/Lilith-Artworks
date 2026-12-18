import {
  FolderOpen, Info, MonitorCog, Palette, PanelLeftClose, Settings,
} from "lucide-react";
import packageInfo from "../../../package.json";
import type { AppSettings, SettingsSnapshot } from "../types";
import type { OpenSettingsFolder, SettingsUpdate } from "./shared";
import { UI_LOCALES, useT, type MessageKey, type UiLocale } from "../../shared/i18n/index";

/**
 * 语言下拉的自称文案：每个受支持语言一条 key。`Record<UiLocale, MessageKey>` 是有意为之的
 * 编译期约束——往 `UI_LOCALES` 加一门语言而忘了登记自称，这里立刻编译失败，不会静默少一个选项。
 */
const LANGUAGE_LABEL_KEYS: Record<UiLocale, MessageKey> = {
  "zh-CN": "settings.general.language-zh-cn",
  "en-US": "settings.general.language-en-us",
  "ja-JP": "settings.general.language-ja-jp",
};

interface GeneralSettingsPageProps {
  draft: AppSettings;
  snapshot: SettingsSnapshot | null;
  update: SettingsUpdate;
  openFolder: OpenSettingsFolder;
}

export function GeneralSettingsPage({
  draft,
  snapshot,
  update,
  openFolder,
}: GeneralSettingsPageProps) {
  const t = useT();
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><Palette aria-hidden="true" size={17} /><h3>{t("settings.general.appearance")}</h3></div>
      <div className="settings-select-grid">
        <label>
          <span>{t("settings.general.theme")}</span>
          <select value={draft.theme} onChange={(event) => update({ theme: event.target.value as AppSettings["theme"] })}>
            <option value="system">{t("settings.general.theme-system")}</option>
            <option value="light">{t("settings.general.theme-light")}</option>
            <option value="dark">{t("settings.general.theme-dark")}</option>
          </select>
        </label>
        <label>
          <span>{t("settings.general.content-density")}</span>
          <select value={draft.content.density} onChange={(event) => update({ content: { ...draft.content, density: event.target.value as AppSettings["content"]["density"] } })}>
            <option value="comfortable">{t("settings.general.density-comfortable")}</option>
            <option value="compact">{t("settings.general.density-compact")}</option>
          </select>
        </label>
        <label>
          <span>{t("settings.general.language")}</span>
          <select value={draft.language} onChange={(event) => update({ language: event.target.value as AppSettings["language"] })}>
            <option value="system">{t("settings.general.language-system")}</option>
            {UI_LOCALES.map((locale) => (
              <option key={locale} value={locale}>{t(LANGUAGE_LABEL_KEYS[locale])}</option>
            ))}
          </select>
        </label>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><MonitorCog aria-hidden="true" size={17} /><h3>{t("settings.general.app-behavior")}</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><PanelLeftClose aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>{t("settings.general.close-to-tray")}</strong><small>{draft.closeToTray ? t("settings.general.enabled") : t("settings.general.disabled")}</small></span>
          <input className="switch-input" type="checkbox" checked={draft.closeToTray} onChange={(event) => update({ closeToTray: event.target.checked })} />
        </label>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Settings aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>{t("settings.general.config-folder")}</strong><small title={snapshot?.settingsPath}>{snapshot?.settingsPath ?? t("settings.general.settings-dir-not-ready")}</small></span>
          <button className="secondary-button" type="button" onClick={() => void openFolder("openSettingsDirectory")}><FolderOpen aria-hidden="true" size={15} />{t("settings.action.open")}</button>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><Info aria-hidden="true" size={17} /><h3>{t("settings.general.about-and-legal")}</h3></div>
      <div className="settings-preference-list">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Info aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>Lilith Artworks {packageInfo.version}</strong><small>Copyright 2026 ACSProgram · GPL-3.0-only</small></span>
          <button className="secondary-button" type="button" onClick={() => void openFolder("openLegalDirectory")}><FolderOpen aria-hidden="true" size={15} />{t("settings.general.view-license")}</button>
        </div>
      </div>
    </div>
  </>;
}
