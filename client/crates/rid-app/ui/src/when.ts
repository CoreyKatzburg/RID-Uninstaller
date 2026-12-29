/** "3 days ago", "11 months ago": how long since something was last used, in the user's language. */
import { lang, locales, t } from "./i18n";
import { lastUsed } from "./store";

/** Not opened for this many days counts as long unused; the backend's suggestions use the same figure. */
export const UNUSED_DAYS = 180;

const DAY_SECONDS = 86_400;

export const daysSince = (seconds: number) => Math.max(0, Math.floor((Date.now() / 1000 - seconds) / DAY_SECONDS));

export function agoText(days: number): string {
  if (days < 1) return t("used.today");
  const relative = new Intl.RelativeTimeFormat(locales[lang.value], { numeric: "always" });
  if (days < 14) return relative.format(-days, "day");
  if (days < 60) return relative.format(-Math.floor(days / 7), "week");
  if (days < 730) return relative.format(-Math.floor(days / 30), "month");
  return relative.format(-Math.floor(days / 365), "year");
}

export const lastUsedText = (seconds: number | undefined) => (seconds ? agoText(daysSince(seconds)) : t("used.never"));

export const isStale = (id: string) => {
  const seconds = lastUsed.value[id];
  return !!seconds && daysSince(seconds) >= UNUSED_DAYS;
};
