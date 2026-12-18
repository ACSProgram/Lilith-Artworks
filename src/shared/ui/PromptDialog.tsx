import { useEffect, useRef, useState } from "react";
import { Modal } from "./Modal";
import { useT } from "../i18n/index";

interface PromptDialogProps {
  title: string;
  eyebrow?: string;
  label?: string;
  initialValue?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  busy?: boolean;
  onConfirm: (value: string) => void;
  onCancel: () => void;
}

/**
 * 统一的文本输入对话框，替代 `window.prompt`。确认后把当前输入值交给
 * `onConfirm`；输入为空时确认按钮不生效。
 *
 * 注意：Modal 根元素本身是 `<form>`，本组件内容不能再嵌套 form（HTML
 * 不允许嵌套 form，且 footer 的 submit 按钮会提交外层 Modal form、触发
 * 未提供的 onSubmit）。因此确认按钮使用显式 onClick 提交，Enter 由输入框
 * 的 keydown 处理，两者走同一条确认路径。
 */
export function PromptDialog({
  title,
  eyebrow,
  label,
  initialValue = "",
  confirmLabel,
  cancelLabel,
  busy = false,
  onConfirm,
  onCancel,
}: PromptDialogProps) {
  const t = useT();
  const confirmText = confirmLabel ?? t("common.action.confirm");
  const cancelText = cancelLabel ?? t("common.action.cancel");
  const [value, setValue] = useState(initialValue);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  const confirm = () => {
    const trimmed = value.trim();
    if (trimmed && !busy) onConfirm(trimmed);
  };

  return (
    <Modal
      title={title}
      eyebrow={eyebrow}
      onClose={onCancel}
      footer={(
        <>
          <button className="secondary-button" type="button" onClick={onCancel}>
            {cancelText}
          </button>
          <button className="primary-button" type="button" disabled={busy || !value.trim()} onClick={confirm}>
            {confirmText}
          </button>
        </>
      )}
    >
      <div className="prompt-dialog-form">
        {label && <label className="prompt-dialog-label" htmlFor="prompt-dialog-input">{label}</label>}
        <input
          id="prompt-dialog-input"
          ref={inputRef}
          className="prompt-dialog-input"
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              confirm();
            }
          }}
        />
      </div>
    </Modal>
  );
}
