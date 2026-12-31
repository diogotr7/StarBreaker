import { useEffect, useState } from "react";

interface Props {
  label: string;
  unit: string;
  value: number | null;
  /** What an empty field means. Without it, an empty field goes back to the last value. */
  placeholder?: string;
  min: number;
  max: number;
  onChange: (value: number | null) => void;
}

/** A number that counts when the user leaves the field or presses Enter, not while they type. */
export function NumberField({ label, unit, value, placeholder, min, max, onChange }: Props) {
  const shown = value === null ? "" : String(Number(value.toFixed(5)));
  const [text, setText] = useState(shown);
  useEffect(() => setText(shown), [shown]);

  const commit = () => {
    const typed = Number(text);
    if (text.trim() === "" && placeholder !== undefined) {
      if (value !== null) onChange(null);
    } else if (text.trim() === "" || !Number.isFinite(typed)) {
      setText(shown);
    } else {
      const inside = Math.min(max, Math.max(min, typed));
      setText(String(inside));
      if (String(inside) !== shown) onChange(inside);
    }
  };

  return (
    <label className="flex items-center gap-2 text-xs text-text-sub">
      <span className="flex-1">{label}</span>
      <input
        type="text"
        inputMode="decimal"
        value={text}
        placeholder={placeholder}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => e.key === "Enter" && commit()}
        className="w-28 bg-surface rounded-md px-2 py-1 text-xs text-text text-right tabular-nums placeholder:text-text-faint outline-none focus:ring-1 focus:ring-ring"
      />
      <span className="w-4 text-text-dim">{unit}</span>
    </label>
  );
}
