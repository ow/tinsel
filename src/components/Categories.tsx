import type { ReactNode } from "react";
import type { ScriptInfo } from "../api";
import { cx } from "./ui";

export const CATEGORIES = [
  "Basics",
  "Gradients & patterns",
  "Plasma & flow",
  "Nature",
  "Particles & physics",
  "Simulations & games",
  "Fractals",
  "Seasonal",
  "Images",
  "Other",
];

export function categoryOf(s: ScriptInfo) {
  const c = s.meta.category?.trim();
  if (c && CATEGORIES.includes(c)) return c;
  return s.builtin ? "Other" : "Mine";
}

/** Scripts grouped by category, in a fixed order; user scripts without one go under "Mine". */
export function groupByCategory(scripts: ScriptInfo[]) {
  const groups = new Map<string, ScriptInfo[]>();
  for (const s of scripts) {
    const c = categoryOf(s);
    groups.set(c, [...(groups.get(c) ?? []), s]);
  }
  const order = ["Mine", ...CATEGORIES];
  return [...groups.entries()].sort(
    ([a], [b]) => (order.indexOf(a) + 1 || 99) - (order.indexOf(b) + 1 || 99),
  );
}

/** Seasons and holidays with the (month, day) their window ends. */
const SEASONS: [string, number, number][] = [
  ["Winter", 2, 28],
  ["Valentine's", 2, 14],
  ["Spring", 5, 31],
  ["Easter", 4, 10],
  ["Vappu", 5, 1],
  ["Summer", 8, 31],
  ["Juhannus", 6, 24],
  ["Autumn", 11, 30],
  ["Halloween", 11, 1],
  ["Independence Day", 12, 6],
  ["Christmas", 12, 27],
  ["New Year", 1, 2],
];

/**
 * Seasonal effects by season, the one in season (or coming up) first; ones
 * without a known season come last, under "Other".
 */
export function seasonGroups(scripts: ScriptInfo[], today = new Date()) {
  const day = (m: number, d: number) => Date.UTC(2001, m - 1, d) / 86_400_000;
  const now = day(today.getMonth() + 1, today.getDate());
  const ahead = (name: string) => {
    const s = SEASONS.find(([n]) => n === name);
    return s ? (((day(s[1], s[2]) - now) % 365) + 365) % 365 : 999;
  };
  const groups = new Map<string, ScriptInfo[]>();
  for (const s of scripts) {
    const season = s.meta.season?.trim() || "Other";
    groups.set(season, [...(groups.get(season) ?? []), s]);
  }
  return [...groups.entries()].sort(
    ([a], [b]) => ahead(a) - ahead(b) || a.localeCompare(b),
  );
}

/**
 * A category's effects through `grid`; seasonal ones under a heading per
 * season.
 */
export function CategoryGrid({
  category,
  scripts,
  grid,
}: {
  category: string;
  scripts: ScriptInfo[];
  grid: (scripts: ScriptInfo[]) => ReactNode;
}) {
  const groups = category === "Seasonal" ? seasonGroups(scripts) : [];
  if (groups.length < 2) return <>{grid(scripts)}</>;
  return (
    <div className="space-y-5">
      {groups.map(([season, list]) => (
        <div key={season} className="space-y-2">
          <h3 className="text-[13px] font-medium text-soft">
            {season} <span className="text-muted">{list.length}</span>
          </h3>
          {grid(list)}
        </div>
      ))}
    </div>
  );
}

export function CategoryChips({
  groups,
  facets = [],
  value,
  onChange,
  all = true,
}: {
  groups: (readonly [string, readonly unknown[]])[];
  facets?: readonly (readonly [string, number])[];
  value: string;
  onChange: (c: string) => void;
  all?: boolean;
}) {
  const options = [
    ...(all
      ? [["All", groups.reduce((n, [, s]) => n + s.length, 0)] as const]
      : []),
    ...facets,
    ...groups.map(([c, s]) => [c, s.length] as const),
  ];
  return (
    <div className="-mx-4 flex gap-2 overflow-x-auto px-4 py-1 [scrollbar-width:none]">
      {options.map(([c, n]) => (
        <button
          key={c}
          aria-pressed={value === c}
          onClick={() => onChange(c)}
          className={cx(
            "shrink-0 rounded-full px-3.5 py-1.5 text-[13px] font-medium ring-1 transition",
            value === c
              ? "bg-glow/15 text-glow ring-glow/50"
              : "text-muted ring-line hover:text-white",
          )}
        >
          {c} <span className="opacity-60">{n}</span>
        </button>
      ))}
    </div>
  );
}
