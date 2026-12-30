/** How values are written in the program tables, shared so that every table shows them alike. */
import type { About } from "./api";
import { type MsgKey, lang, locales, t } from "./i18n";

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

/** The kinds of things in a file or folder, such as "Saved games, settings". */
export const contentsText = (about: About) => about.contents.map((content) => t(`in.${content}` as MsgKey)).join(", ");

/** One line saying what something is: the name it is known by or what is inside, then the kinds of things. */
export function aboutText(about: About | null | undefined): string {
  if (!about) return "";
  return [about.known_as ?? about.inside.slice(0, 2).join(", "), contentsText(about)].filter(Boolean).join(" · ");
}
