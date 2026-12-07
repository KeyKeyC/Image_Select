import { useEffect, type ReactNode } from "react";
import { X } from "lucide-react";
import { CdsButton } from "./CdsButton";

export type CdsDialogSize = "sm" | "md" | "lg";

const DIALOG_MAX_W: Record<CdsDialogSize, string> = {
  sm: "max-w-[500px]",
  md: "max-w-[600px]",
  lg: "max-w-[780px]",
};

interface CdsDialogProps {
  onClose: () => void;
  title: string;
  subtitle?: string;
  icon?: ReactNode;
  headerRight?: ReactNode;
  footer?: ReactNode;
  children: ReactNode;
  size?: CdsDialogSize;
  preventClose?: boolean;
  titleId: string;
  closeLabel?: string;
  tone?: "default" | "brand" | "danger";
  bodyClassName?: string;
}

export function CdsDialog({
  onClose,
  title,
  subtitle,
  icon,
  headerRight,
  footer,
  children,
  size = "md",
  preventClose = false,
  titleId,
  closeLabel = "关闭弹窗",
  tone = "default",
  bodyClassName = "",
}: CdsDialogProps) {
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !preventClose) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [preventClose, onClose]);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/45 backdrop-blur-[2px]"
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      onClick={() => {
        if (!preventClose) onClose();
      }}
    >
      <div
        data-cds="Dialog"
        onClick={(e) => e.stopPropagation()}
        className={`cds-dialog-surface cds-dialog-enter bg-surface-2 relative w-full ${DIALOG_MAX_W[size]} max-h-[88vh] rounded-2xl flex flex-col overflow-hidden ${
          tone === "danger" ? "ring-1 ring-rose-500/30" : ""
        }`}
      >
        <div
          className="px-6 py-4 border-b border-[var(--cds-border)] flex items-center justify-between gap-3 shrink-0 sticky-edge-start"
          style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
        >
          <div className="flex items-center gap-3 min-w-0">
            {icon && (
              <div
                className={`w-9 h-9 rounded-xl flex items-center justify-center shrink-0 ${
                  tone === "danger"
                    ? "bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)]"
                    : tone === "brand"
                    ? "bg-[var(--cds-fill-brand-subtle)] text-[var(--cds-text-brand)]"
                    : "bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)]"
                }`}
              >
                {icon}
              </div>
            )}
            <div className="min-w-0">
              <h2
                id={titleId}
                className="font-voice text-[20px] font-semibold text-[var(--cds-text-primary)] leading-snug truncate"
              >
                {title}
              </h2>
              {subtitle && (
                <p className="text-[12.5px] text-[var(--cds-text-muted)] truncate mt-0.5">
                  {subtitle}
                </p>
              )}
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            {headerRight}
            <CdsButton
              variant="ghost"
              size="iconSm"
              pill
              disabled={preventClose}
              onClick={onClose}
              aria-label={closeLabel}
              icon={<X className="w-4 h-4" />}
            />
          </div>
        </div>

        <div
          className={`cds-scroll-fade-y flex-1 overflow-y-auto p-6 text-[14px] ${bodyClassName}`}
        >
          {children}
        </div>

        {footer && (
          <div
            className="px-6 py-4 border-t border-[var(--cds-border)] bg-surface-1 flex items-center justify-between gap-2.5 shrink-0"
            style={{ borderTopWidth: "var(--cds-ring-hairline)" }}
          >
            {footer}
          </div>
        )}
      </div>
    </div>
  );
}
