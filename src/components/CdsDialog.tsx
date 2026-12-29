import { useEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";
import { CdsButton } from "./CdsButton";

export type CdsDialogSize = "sm" | "md" | "lg" | "stage";

const DIALOG_MAX_W: Record<CdsDialogSize, string> = {
  sm: "max-w-[500px]",
  md: "max-w-[600px]",
  lg: "max-w-[780px]",
  stage: "h-[calc(100vh-32px)]",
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
  const backdropMouseDownRef = useRef<boolean>(false);
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const previous = document.activeElement;
    if (!dialog.contains(previous)) dialog.focus({ preventScroll: true });
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const dialog = dialogRef.current;
      if (!dialog || e.isComposing || e.defaultPrevented) return;
      const dialogs = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
      if (dialogs[dialogs.length - 1] !== dialog) return;
      if (e.key === "Tab") {
        const stops = Array.from(dialog.querySelectorAll<HTMLElement>(
          'button, input, select, textarea, a[href], [tabindex]'
        )).filter(el => el.tabIndex >= 0 && !el.matches(":disabled") && el.getClientRects().length > 0);
        const current = stops.indexOf(document.activeElement as HTMLElement);
        const next = e.shiftKey ? current - 1 : current + 1;
        e.preventDefault();
        e.stopPropagation();
        (stops[next] ?? stops[e.shiftKey ? stops.length - 1 : 0] ?? dialog).focus();
        return;
      }
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      if (!preventClose) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [preventClose, onClose]);

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/45 backdrop-blur-[2px]"
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      onMouseDownCapture={(e) => {
        backdropMouseDownRef.current =
          e.button === 0 && e.target === e.currentTarget;
      }}
      onClick={(e) => {
        const startedOnBackdrop = backdropMouseDownRef.current;
        backdropMouseDownRef.current = false;
        if (!preventClose && startedOnBackdrop && e.target === e.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        data-cds="Dialog"
        onClick={(e) => e.stopPropagation()}
        className={`cds-dialog-surface cds-dialog-enter bg-surface-2 relative w-full ${DIALOG_MAX_W[size]} ${size === "stage" ? "" : "max-h-[88vh]"} rounded-2xl flex flex-col overflow-hidden ${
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
