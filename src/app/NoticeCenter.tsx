import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from "lucide-react";
import type { NoticeTone } from "../shared/notice";
import { NoticeContext, type NoticeContextValue } from "./noticeContext";
import { useT } from "../shared/i18n/index";

const NOTICE_DURATION_MS = 7_000;

interface NoticeState {
  message: string;
  tone: NoticeTone;
}

const NOTICE_ICONS: Record<NoticeTone, typeof AlertCircle> = {
  success: CheckCircle2,
  warning: AlertTriangle,
  error: AlertCircle,
  info: Info,
};

/**
 * 应用级提示的唯一出口。控制器只调用 `notify`，不各自维护 message state；
 * 提示条本身固定渲染一次，避免多个页面复制同一段 DOM。
 */
export function NoticeCenter({ children }: { children: ReactNode }) {
  const t = useT();
  const [notice, setNotice] = useState<NoticeState | null>(null);

  useEffect(() => {
    if (!notice) return undefined;
    const timer = window.setTimeout(() => setNotice(null), NOTICE_DURATION_MS);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const notify = useCallback((message: string | null, tone: NoticeTone = "error") => {
    setNotice(message ? { message, tone } : null);
  }, []);

  const value = useMemo<NoticeContextValue>(() => ({ notify }), [notify]);
  const NoticeIcon = notice ? NOTICE_ICONS[notice.tone] : AlertCircle;

  return (
    <NoticeContext.Provider value={value}>
      {children}
      {notice && (
        <div
          className={`notice is-${notice.tone}`}
          role={notice.tone === "error" || notice.tone === "warning" ? "alert" : "status"}
        >
          <NoticeIcon aria-hidden="true" size={20} />
          <div><strong>{t("app.notice.title")}</strong><span>{notice.message}</span></div>
          <button type="button" title={t("app.notice.close")} onClick={() => setNotice(null)}>
            <X aria-hidden="true" size={16} />
          </button>
          <i aria-hidden="true" />
        </div>
      )}
    </NoticeContext.Provider>
  );
}
