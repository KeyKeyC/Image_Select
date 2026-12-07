import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";

/**
 * Official CDS Button Role Matrix (open-claude-ui v5 / v18):
 * - brand:   Claude/AI-initiated actions ONLY (Clay #c6613f -> #d97757)
 * - primary: User's single primary non-AI CTA (Neutral-900 ink, white/black on-primary)
 * - accent:  Blue accent emphasis (#2a78d6)
 * - secondary / ghost / danger / onContent / outline: Supporting surface actions
 */
export type CdsButtonVariant =
  | "brand"
  | "primary"
  | "accent"
  | "secondary"
  | "ghost"
  | "danger"
  | "onContent"
  | "outline";

export type CdsButtonSize = "xs" | "sm" | "md" | "lg" | "icon" | "iconSm";

interface CdsButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: CdsButtonVariant;
  size?: CdsButtonSize;
  icon?: ReactNode;
  iconPosition?: "left" | "right";
  isLoading?: boolean;
  indicator?: ReactNode;
  pill?: boolean;
}

const SIZE_CLASSES: Record<CdsButtonSize, string> = {
  xs: "h-7 px-2.5 rounded-md text-[12.5px] gap-1.5",
  sm: "h-8 px-3 rounded-lg text-[13px] gap-1.5",
  md: "h-9 px-3.5 rounded-lg text-[13.5px] gap-2",
  lg: "h-11 px-5 rounded-xl text-[15px] gap-2",
  icon: "w-9 h-9 rounded-lg p-0",
  iconSm: "w-8 h-8 rounded-lg p-0",
};

const VARIANT_CLASSES: Record<CdsButtonVariant, { text: string; paint: string }> = {
  // Strictly reserved for Claude / AI actions
  brand: {
    text: "text-[var(--cds-on-brand)] font-medium",
    paint:
      "bg-[var(--cds-fill-brand)] group-hover/btn:bg-[var(--cds-fill-brand-hover)] shadow-xs",
  },
  // User's primary non-AI action (open-claude-ui neutral-900 fill-primary)
  primary: {
    text: "text-[var(--cds-on-primary)] font-medium",
    paint:
      "bg-[var(--cds-fill-primary)] group-hover/btn:bg-[var(--cds-fill-primary-hover)] shadow-xs",
  },
  // Focus blue accent action
  accent: {
    text: "text-white font-medium",
    paint:
      "bg-[var(--cds-fill-accent)] group-hover/btn:bg-[var(--cds-fill-accent-hover)] shadow-xs",
  },
  // CDS 1-Border Rule: secondary buttons inside panels/dialogs use fill only, no border
  secondary: {
    text: "text-[var(--cds-text-primary)] font-medium",
    paint:
      "bg-[var(--cds-fill-secondary)] group-hover/btn:bg-[var(--cds-fill-secondary-hover)]",
  },
  ghost: {
    text: "text-[var(--cds-text-secondary)] group-hover/btn:text-[var(--cds-text-primary)] font-normal",
    paint: "bg-transparent group-hover/btn:bg-[var(--cds-fill-ghost-hover)]",
  },
  danger: {
    text: "text-white font-medium",
    paint: "bg-[var(--cds-fill-danger)] group-hover/btn:brightness-110 shadow-xs",
  },
  onContent: {
    text: "text-[var(--cds-text-secondary)] group-hover/btn:text-[var(--cds-text-primary)] font-normal",
    paint:
      "bg-[var(--cds-surface-2)] group-hover/btn:bg-[var(--cds-surface-3)] shadow-[inset_0_0_0_var(--cds-ring-hairline)_var(--cds-border)]",
  },
  outline: {
    text: "text-[var(--cds-text-primary)] font-medium",
    paint:
      "bg-transparent group-hover/btn:bg-[var(--cds-fill-ghost-hover)] shadow-[inset_0_0_0_var(--cds-ring-hairline)_var(--cds-border)]",
  },
};

export const CdsButton = forwardRef<HTMLButtonElement, CdsButtonProps>(
  (
    {
      variant = "secondary",
      size = "md",
      icon,
      iconPosition = "left",
      isLoading = false,
      indicator,
      disabled = false,
      pill = false,
      children,
      className = "",
      type = "button",
      ...props
    },
    ref
  ) => {
    const isIconOnly = size === "icon" || size === "iconSm" || (!children && !!icon);
    const v = VARIANT_CLASSES[variant];

    return (
      <button
        ref={ref}
        type={type}
        data-cds="Button"
        data-variant={variant}
        disabled={disabled || isLoading}
        className={`group/btn cds-btn-squish relative isolate inline-flex shrink-0 items-center justify-center select-none cursor-pointer border-0 disabled:opacity-35 disabled:cursor-not-allowed disabled:pointer-events-none whitespace-nowrap ${
          SIZE_CLASSES[size]
        } ${pill ? "!rounded-full" : ""} ${v.text} ${className}`}
        {...props}
      >
        <span
          aria-hidden="true"
          data-cds-part="paint"
          className={`absolute inset-0 -z-10 rounded-[inherit] transition-[background-color,box-shadow] duration-150 ease-out ${v.paint}`}
        />

        {isLoading ? (
          <span className="w-3.5 h-3.5 border-2 border-current border-t-transparent rounded-full animate-spin shrink-0" />
        ) : (
          icon &&
          iconPosition === "left" && (
            <span className="cds-icon-optical shrink-0 flex items-center justify-center leading-none">
              {icon}
            </span>
          )
        )}

        {children && <span className="truncate">{children}</span>}

        {!isLoading && icon && iconPosition === "right" && !isIconOnly && (
          <span className="cds-icon-optical shrink-0 flex items-center justify-center leading-none">
            {icon}
          </span>
        )}

        {indicator && (
          <span data-cds-part="indicator" className="shrink-0 ml-0.5">
            {indicator}
          </span>
        )}
      </button>
    );
  }
);

CdsButton.displayName = "CdsButton";
