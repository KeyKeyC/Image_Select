interface ToggleSwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label?: string;
}

export function ToggleSwitch({ checked, onChange, label }: ToggleSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className="inline-flex items-center gap-2 cursor-pointer select-none group"
    >
      <span
        className={`relative inline-flex h-[18px] w-8 shrink-0 items-center rounded-full p-[2px] transition-colors duration-150 ${
          checked
            ? "bg-[#c6613f]"
            : "bg-[var(--cds-alpha-2)] group-hover:bg-[var(--cds-alpha-3)]"
        }`}
      >
        <span
          className={`h-3.5 w-3.5 rounded-full bg-white shadow-sm transition-transform duration-150 ${
            checked ? "translate-x-3.5" : "translate-x-0"
          }`}
          style={{ transitionTimingFunction: "var(--cds-ease-snap)" }}
        />
      </span>
      {label && (
        <span className="text-xs text-[var(--cds-text-secondary)] group-hover:text-[var(--cds-text-primary)] transition-colors">
          {label}
        </span>
      )}
    </button>
  );
}
