import type { ReactNode } from "react";

export interface SegmentedTabItem<T extends string> {
  id: T;
  label: string;
  count?: number;
  icon?: ReactNode;
}

interface SegmentedControlProps<T extends string> {
  tabs: SegmentedTabItem<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel: string;
  size?: "sm" | "md";
  className?: string;
}

export function SegmentedControl<T extends string>({
  tabs,
  value,
  onChange,
  ariaLabel,
  size = "md",
  className = "",
}: SegmentedControlProps<T>) {
  const activeIndex = Math.max(
    0,
    tabs.findIndex((t) => t.id === value)
  );

  return (
    <div
      data-cds="SegmentedControl"
      data-segmented=""
      data-pills={tabs.length}
      role="tablist"
      aria-label={ariaLabel}
      style={{
        gridTemplateColumns: `repeat(${tabs.length}, minmax(0, 1fr))`,
        boxShadow: "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border)",
      }}
      className={`relative rounded-full grid items-stretch p-[2px] overflow-hidden select-none bg-[var(--cds-alpha-1)] ${
        size === "sm" ? "h-8 text-[12.5px]" : "h-9 text-[13px]"
      } ${className}`}
    >
      <div
        aria-hidden="true"
        data-cds-part="thumb"
        className="absolute top-[2px] bottom-[2px] rounded-full pointer-events-none bg-[var(--cds-surface-2)]"
        style={{
          left: `calc(2px + ${activeIndex} * (100% - 4px) / ${tabs.length})`,
          width: `calc((100% - 4px) / ${tabs.length})`,
          boxShadow:
            "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border), 0 1px 2px rgba(0, 0, 0, 0.08)",
          transition:
            "left var(--cds-dur-snap) var(--cds-ease-snap), width var(--cds-dur-snap) var(--cds-ease-snap)",
        }}
      />

      {tabs.map((tab) => {
        const isActive = tab.id === value;
        return (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={isActive}
            onClick={() => onChange(tab.id)}
            className={`relative z-10 min-w-0 h-full flex items-center justify-center gap-1.5 ${
              size === "sm" ? "px-2" : "px-2.5"
            } rounded-full overflow-hidden whitespace-nowrap cursor-pointer transition-colors duration-150 ${
              isActive
                ? "text-[var(--cds-text-primary)] font-medium"
                : "text-[var(--cds-text-muted)] hover:text-[var(--cds-text-secondary)] font-normal"
            }`}
          >
            {tab.icon && (
              <span className="cds-icon-optical shrink-0 flex items-center justify-center">
                {tab.icon}
              </span>
            )}
            <span className="truncate">{tab.label}</span>
            {tab.count !== undefined && (
              <span className="font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)]">
                {tab.count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}
