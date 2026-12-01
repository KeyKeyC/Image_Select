export interface SegmentedTabItem<T extends string> {
  id: T;
  label: string;
  count?: number;
}

interface SegmentedControlProps<T extends string> {
  tabs: SegmentedTabItem<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel: string;
  className?: string;
}

export function SegmentedControl<T extends string>({
  tabs,
  value,
  onChange,
  ariaLabel,
  className = "",
}: SegmentedControlProps<T>) {
  const activeIndex = Math.max(
    0,
    tabs.findIndex((t) => t.id === value)
  );

  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      className={`relative rounded-full flex items-stretch p-[1px] h-8 text-xs select-none ${className}`}
      style={{
        backgroundColor: "var(--cds-segmented-track)",
        border: "1px solid var(--cds-alpha-2)",
      }}
    >
      <div
        aria-hidden="true"
        className="absolute top-[1px] bottom-[1px] rounded-full pointer-events-none"
        style={{
          left: `calc(1px + ${activeIndex} * (100% - 2px) / ${tabs.length})`,
          width: `calc((100% - 2px) / ${tabs.length})`,
          backgroundColor: "var(--cds-segmented-thumb)",
          boxShadow:
            "inset 0 0 0 0.5px var(--cds-alpha-2), 0 1px 2px rgba(0, 0, 0, 0.12), 0 2px 6px -1px rgba(0, 0, 0, 0.08)",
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
            className={`relative z-10 flex-1 h-full flex items-center justify-center gap-1 px-2.5 rounded-full whitespace-nowrap cursor-pointer transition-colors duration-150 ${
              isActive
                ? "text-[var(--cds-text-primary)] font-medium"
                : "text-[var(--cds-text-muted)] hover:text-[var(--cds-text-secondary)] font-normal"
            }`}
          >
            <span>{tab.label}</span>
            {tab.count !== undefined && (
              <span className="text-[10px] tabular-nums opacity-75">
                {tab.count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}
