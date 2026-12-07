interface ToggleSwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label?: string;
}

export function ToggleSwitch({ checked, onChange, label }: ToggleSwitchProps) {
  return (
    <button
      type="button"
      data-cds="Switch"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className="cds-btn-squish inline-flex min-h-[28px] py-0.5 px-1 -mx-1 rounded-lg items-center gap-2 cursor-pointer select-none group"
    >
      <span
        className={`relative inline-flex h-[20px] w-9 shrink-0 items-center rounded-full p-[2px] transition-colors duration-150 ${
          checked
            ? "bg-[var(--cds-fill-accent)]"
            : "bg-[var(--cds-alpha-2)] group-hover:bg-[var(--cds-alpha-3)]"
        }`}
      >
        <span
          className={`h-4 w-4 rounded-full bg-white shadow-xs transition-transform duration-150 ${
            checked ? "translate-x-4" : "translate-x-0"
          }`}
          style={{ transitionTimingFunction: "var(--cds-ease-snap)" }}
        />
      </span>
      {label && (
        <span className="text-[13px] text-[var(--cds-text-secondary)] group-hover:text-[var(--cds-text-primary)] transition-colors whitespace-nowrap">
          {label}
        </span>
      )}
    </button>
  );
}
