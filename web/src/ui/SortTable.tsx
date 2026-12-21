// A table whose columns sort. Built on the kit's `.table` styles: a click on a column's name
// sorts by it, a second click reverses it; numbers start from the largest, words from A. The
// sorted column is marked for screen readers with aria-sort. Rows can be links.
import { useMemo, useState, type ReactNode } from "react";
import { navigate } from "../router.ts";
import { Icon } from "./icons/Icon.tsx";
import "./part2.css";

export interface Column<T> {
  key: string;
  label: string;
  /** Right-aligned, and sorted largest first on the first click. */
  num?: boolean;
  /** Takes the room left over; its text truncates. */
  wide?: boolean;
  soft?: boolean;
  /** The value sorted by. A column without one does not sort. */
  sort?: (row: T) => number | string;
  render: (row: T) => ReactNode;
}

export type SortDir = "asc" | "desc";
export interface SortState {
  key: string;
  dir: SortDir;
}

/** Sorts rows by a column, keeping the incoming order among equal values. Exported for tests. */
export function sortRows<T>(rows: T[], columns: Column<T>[], sort: SortState | null): T[] {
  const col = sort ? columns.find((c) => c.key === sort.key) : undefined;
  if (!sort || !col?.sort) {
    return rows;
  }
  const by = col.sort;
  const sign = sort.dir === "asc" ? 1 : -1;
  return rows
    .map((row, i) => ({ row, i, v: by(row) }))
    .sort((a, b) => {
      const c = typeof a.v === "number" && typeof b.v === "number" ? a.v - b.v : String(a.v).localeCompare(String(b.v));
      return c !== 0 ? c * sign : a.i - b.i;
    })
    .map((x) => x.row);
}

export interface SortTableProps<T> {
  label: string;
  columns: Column<T>[];
  rows: T[];
  rowKey: (row: T) => string;
  /** The sort to start with. */
  initial?: SortState;
  /** Makes each row a link. */
  href?: (row: T) => string;
  /** Marks rows that belong to the person looking. */
  mine?: (row: T) => boolean;
}

export function SortTable<T>({ label, columns, rows, rowKey, initial, href, mine }: SortTableProps<T>) {
  const [sort, setSort] = useState<SortState | null>(initial ?? null);
  const sorted = useMemo(() => sortRows(rows, columns, sort), [rows, columns, sort]);
  const toggle = (c: Column<T>) => {
    setSort((s) => (s?.key === c.key ? { key: c.key, dir: s.dir === "asc" ? "desc" : "asc" } : { key: c.key, dir: c.num ? "desc" : "asc" }));
  };
  return (
    <div className="table-scroll">
      <table className="table" aria-label={label}>
        <thead>
          <tr>
            {columns.map((c) => {
              const on = sort?.key === c.key;
              return (
                <th
                  key={c.key}
                  className={`${c.num ? "is-num" : ""} ${on ? "is-sorted" : ""}`}
                  aria-sort={on ? (sort?.dir === "asc" ? "ascending" : "descending") : undefined}
                  scope="col"
                >
                  {c.sort ? (
                    <button type="button" onClick={() => toggle(c)}>
                      {c.label}
                      {on ? <Icon name={sort?.dir === "asc" ? "arrow-narrow-up" : "arrow-narrow-down"} size={12} /> : null}
                    </button>
                  ) : (
                    c.label
                  )}
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody>
          {sorted.map((row) => {
            const to = href?.(row);
            return (
              <tr
                key={rowKey(row)}
                className={`${to ? "is-link" : ""} ${mine?.(row) ? "is-mine" : ""}`}
                onClick={to ? () => navigate(to) : undefined}
                onKeyDown={
                  to
                    ? (e) => {
                        if (e.key === "Enter") {
                          navigate(to);
                        }
                      }
                    : undefined
                }
                tabIndex={to ? 0 : undefined}
              >
                {columns.map((c) => (
                  <td key={c.key} className={`${c.num ? "is-num" : ""} ${c.wide ? "is-wide" : ""} ${c.soft ? "is-soft" : ""}`}>
                    {c.render(row)}
                  </td>
                ))}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
