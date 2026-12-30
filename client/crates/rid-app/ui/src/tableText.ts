/** How values are written in the program tables, shared so that every table shows them alike. */
import { lang, locales } from "./i18n";

/** "Mar 05, 2026" for a "2026-03-05" install date; empty when the date is unknown. */
export function formatDate(day: string | null | undefined): string {
  if (!day) return "";
  return new Date(`${day}T00:00:00`).toLocaleDateString(locales[lang.value], {
    year: "numeric",
    month: "short",
    day: "2-digit",
  });
}

/** Splits a name around the search hit so that the hit can be emphasised. */
export function nameParts(name: string, search: string): [string, string, string] {
  const wanted = search.trim();
  const start = wanted ? name.toLowerCase().indexOf(wanted.toLowerCase()) : -1;
  return start < 0 ? [name, "", ""] : [name.slice(0, start), name.slice(start, start + wanted.length), name.slice(start + wanted.length)];
}
