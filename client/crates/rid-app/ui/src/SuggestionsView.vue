<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { report } from "./actions";
import { type App, type Suggestion, type SuggestionGroup, api, appIcon, formatSize, localMessage, targetText } from "./api";
import CategoryBar from "./CategoryBar.vue";
import type { ColumnDef } from "./columns";
import { type MsgKey, t } from "./i18n";
import PickBar from "./PickBar.vue";
import PickTable from "./PickTable.vue";
import { prefs } from "./prefs";
import RatingReasons from "./RatingReasons.vue";
import { byId, filter, job, lastUsed, refresh, refreshSuggestions, suggestionChecked, suggestionKb, suggestions } from "./store";
import { aboutText, contentsText, formatDate } from "./tableText";
import { agoText, isStale, lastUsedText } from "./when";

const GROUPS: SuggestionGroup[] = [
  "apps_and_games",
  "developer_tools",
  "caches_and_temp",
  "leftovers",
  "broken",
  "empty_folders",
  "game_saves",
  "drive_folders",
  "your_files",
  "app_data",
  "registry",
  "startup",
];
/** Enough paths to show what a row that stands for many things will remove. */
const SHOWN_TARGETS = 200;

/** The row being looked at, whose details are in the side panel. */
const selectedId = ref<string | null>(null);
const removing = ref(false);
const failures = ref<string[]>([]);
/** Rows whose program icon could not be read. */
const brokenIcons = ref(new Set<string>());
const confirmDialog = ref<HTMLDialogElement>();

const groupName = (group: SuggestionGroup) => t(`sg.${group}` as MsgKey);

function reasonText(item: Suggestion): string {
  switch (item.why) {
    case "not_opened":
    case "recently_opened":
      return t("why.not_opened", agoText(item.idle_days ?? 0));
    case "no_usage_record":
      return t("why.no_usage_record", agoText(item.installed_days ?? 0));
    case "starts_unopened":
      return item.idle_days == null ? t("why.starts_no_record") : t("why.starts_unopened", agoText(item.idle_days));
    case "leftover":
      return item.leftover ? t(`or.${item.leftover.reason}` as MsgKey) : t("why.leftover");
    default:
      return t(`why.${item.why}` as MsgKey);
  }
}

/** The "why" column: why it is listed, and whose it may be. */
const summary = (item: Suggestion) => (item.owner ? `${reasonText(item)} · ${t("sug.owner", item.owner)}` : reasonText(item));

/** The installed program behind a row, when the row is one. */
const programOf = (item: Suggestion): App | undefined => (item.action.kind === "uninstall" ? byId.value.get(item.action.app_id) : undefined);
const lastUsedSeconds = (item: Suggestion) => {
  const program = programOf(item);
  return program ? (lastUsed.value[program.id] ?? 0) : 0;
};

const columns = computed<ColumnDef[]>(() => [
  { key: "name", label: t("col.name"), width: 0, sortable: true },
  { key: "about", label: t("col.about"), width: 340, sortable: true },
  { key: "size", label: t("col.size"), width: 92, sortable: true, hidden: !prefs.columns.size },
  { key: "date", label: t("col.date"), width: 140, sortable: true, hidden: !prefs.columns.date },
  { key: "lastUsed", label: t("col.lastUsed"), width: 130, sortable: true, hidden: !prefs.columns.lastUsed },
  { key: "changed", label: t("col.changed"), width: 130, sortable: true },
  { key: "reason", label: t("sug.why"), width: 240, sortable: true },
  { key: "type", label: t("sug.type"), width: 150, sortable: true },
  { key: "publisher", label: t("col.publisher"), width: 190, sortable: true, hidden: !prefs.columns.publisher },
]);

/** A startup row's age is how long since its program was opened; a program's is in the usage records. */
const startupIdleDays = (item: Suggestion) => (item.group === "startup" ? item.idle_days : null);

function sortValue(item: Suggestion, column: string): string | number {
  switch (column) {
    case "about":
      return aboutText(item.about);
    case "size":
      return suggestionKb(item);
    case "date":
      return programOf(item)?.install_date ?? "";
    case "lastUsed":
      return lastUsedSeconds(item);
    case "changed":
      return item.last_changed ?? "";
    case "reason":
      return summary(item);
    case "type":
      return GROUPS.indexOf(item.group);
    case "publisher":
      return programOf(item)?.publisher ?? "";
    default:
      return item.name;
  }
}

/** The one kind of suggestion being shown; empty shows every kind. */
const shownGroup = ref("");
const kinds = computed(() =>
  GROUPS.map((group) => ({ key: group, name: groupName(group), count: suggestions.items.filter((item) => item.group === group).length })).filter(
    (kind) => kind.count > 0,
  ),
);
watch(kinds, (now) => {
  if (shownGroup.value && !suggestions.scanning && !now.some((kind) => kind.key === shownGroup.value)) shownGroup.value = "";
});

const rows = computed(() => {
  const query = filter.value.trim().toLowerCase();
  return suggestions.items.filter(
    (item) =>
      (!shownGroup.value || item.group === shownGroup.value) &&
      (!query ||
        item.name.toLowerCase().includes(query) ||
        item.location.toLowerCase().includes(query) ||
        !!programOf(item)?.publisher.toLowerCase().includes(query)),
  );
});
const current = computed(() => rows.value.find((item) => item.id === selectedId.value) ?? null);
// Only what is shown is removed, so a tick hidden by the search or a filter can never remove anything unseen.
const chosen = computed(() => rows.value.filter((item) => suggestionChecked.has(item.id)));
const chosenKb = computed(() => chosen.value.reduce((sum, item) => sum + suggestionKb(item), 0));
const currentTargets = computed(() => (current.value?.action.kind === "delete" ? current.value.action.targets : []));
const totalKb = computed(() => suggestions.items.reduce((sum, item) => sum + suggestionKb(item), 0));
const barShown = computed(() => chosen.value.length > 0 && !removing.value);

// Within one kind the button ticks everything. With every kind shown that would take in personal files and saves,
// so there it only ticks what is suggested.
const allTicked = computed(() => {
  const wanted = shownGroup.value ? rows.value : rows.value.filter((item) => item.ticked);
  return wanted.length > 0 && wanted.every((item) => suggestionChecked.has(item.id));
});
const tickButton = computed(() => t(allTicked.value ? "pick.none" : shownGroup.value ? "upd.chooseAll" : "sug.chooseSuggested"));

function toggle(item: Suggestion) {
  if (suggestionChecked.has(item.id)) suggestionChecked.delete(item.id);
  else suggestionChecked.add(item.id);
}

function untickShown() {
  for (const item of rows.value) suggestionChecked.delete(item.id);
}

function tickOrUntick() {
  if (allTicked.value) return untickShown();
  for (const item of rows.value) if (shownGroup.value || item.ticked) suggestionChecked.add(item.id);
}

const table = ref<{ scrollToTop: () => void }>();
watch(shownGroup, () => table.value?.scrollToTop());

const rescan = () => refreshSuggestions().catch(report);

/** The one folder a row stands for, if it is a folder that can be opened. */
function folderOf(item: Suggestion): string | null {
  if (item.action.kind === "uninstall") return item.location || null;
  if (item.action.kind !== "delete") return null;
  const [first] = item.action.targets;
  if (item.action.targets.length === 1) return first.kind === "dir" ? first.path : null;
  // A row for many files is located by the folder they are in.
  return item.action.targets.every((target) => target.kind === "dir" || target.kind === "file") ? item.location : null;
}

function openLocation(item: Suggestion) {
  const folder = folderOf(item);
  if (folder) api.openFolder(folder).catch(report);
}

function askToRemove() {
  if (chosen.value.length && !removing.value) confirmDialog.value?.showModal();
}

/**
 * Each kind is removed as on its own page: files and registry entries through the leftover removal,
 * startup entries are only switched off, and programs go to the uninstall window, which shows what each
 * one left behind before that is touched.
 */
async function removeChosen() {
  const items = chosen.value;
  confirmDialog.value?.close();
  if (!items.length || removing.value) return;
  removing.value = true;
  failures.value = [];
  try {
    const targets = items.flatMap((item) => (item.action.kind === "delete" ? item.action.targets : []));
    if (targets.length) {
      const done = await api.removeOrphans(targets, prefs.permanentDelete);
      failures.value.push(...done.log.filter((line) => !line.ok).map((line) => `${targetText(line.target)}: ${localMessage(line.message)}`));
    }
    for (const item of items) {
      if (item.action.kind !== "turn_off_startup") continue;
      await api
        .startupSetEnabled(item.action.source, item.action.name, false)
        .catch((error) => failures.value.push(`${item.name}: ${localMessage(String(error))}`));
    }
    const programs = items.flatMap((item) => (item.action.kind === "uninstall" ? (byId.value.get(item.action.app_id) ?? []) : []));
    if (programs.length) job.value = { mode: "uninstall", apps: programs, itemized: true };
    else {
      await refresh();
      await refreshSuggestions();
    }
  } catch (error) {
    report(error);
  } finally {
    removing.value = false;
  }
}

// The uninstall window has closed: what is left to suggest has changed.
watch(job, (now, before) => {
  if (!now && before) refreshSuggestions().catch(report);
});

// Scanned on every visit: things may have been uninstalled from another page, or outside this app, since the last one.
// What is already listed stays up meanwhile, with the ticks as they were left.
onMounted(rescan);
</script>

<template>
  <div class="body">
    <div class="upd-main">
      <CategoryBar
        v-if="suggestions.items.length"
        v-model="shownGroup"
        :label="t('sug.type')"
        :total="suggestions.items.length"
        :kinds="kinds"
        :button="tickButton"
        :button-disabled="!rows.length"
        @press="tickOrUntick"
      />
      <div class="list-box">
        <PickTable
          ref="table"
          v-model:active-id="selectedId"
          table="suggestions"
          :label="t('nav.suggestions')"
          :columns="columns"
          :rows="rows"
          :row-id="(item) => item.id"
          :row-name="(item) => item.name"
          :row-title="(item) => `${item.name}\n${item.location}`"
          :sort-value="sortValue"
          :ticked="suggestionChecked"
          :search="filter"
          :bar-shown="barShown"
          @toggle="toggle"
          @tick-all="tickOrUntick"
          @open="openLocation"
        >
          <template #icon="{ row: item }">
            <img v-if="programOf(item) && !brokenIcons.has(item.id)" class="app-icon" :src="appIcon(programOf(item)!)" alt="" @error="brokenIcons.add(item.id)" />
            <span v-else class="app-icon placeholder" aria-hidden="true"></span>
          </template>
          <template #cell="{ row: item, column }">
            <span v-if="column === 'about'" :title="aboutText(item.about)">{{ aboutText(item.about) }}</span>
            <template v-else-if="column === 'size'">{{ formatSize(suggestionKb(item)) }}</template>
            <template v-else-if="column === 'date'">{{ formatDate(programOf(item)?.install_date) }}</template>
            <template v-else-if="column === 'lastUsed'">
              <span v-if="programOf(item)" :class="{ stale: isStale(programOf(item)!.id), unknown: !lastUsed[programOf(item)!.id] }">{{ lastUsedText(lastUsed[programOf(item)!.id]) }}</span>
              <template v-else-if="startupIdleDays(item) != null">{{ agoText(startupIdleDays(item)!) }}</template>
            </template>
            <template v-else-if="column === 'changed'">{{ formatDate(item.last_changed) }}</template>
            <span v-else-if="column === 'reason'" :title="summary(item)"><span v-if="item.leftover?.documents" class="chip warn">{{ t("wiz.documents", item.leftover.documents) }}</span> {{ summary(item) }}</span>
            <template v-else-if="column === 'type'">{{ groupName(item.group) }}</template>
            <template v-else-if="column === 'publisher'">{{ programOf(item)?.publisher }}</template>
          </template>
          <template #empty>
            <div v-if="suggestions.scanning" class="upd-empty" role="status">
              <div class="progress"><i></i></div>
              <p>{{ t("sug.scanning") }}</p>
            </div>
            <p v-else-if="filter" class="empty">{{ t("sug.noMatch", filter) }}</p>
            <p v-else class="empty">{{ t("sug.none") }}</p>
          </template>
        </PickTable>
        <PickBar :show="barShown" :text="t('sug.selected', chosen.length, formatSize(chosenKb) || '0 KB')" @clear="untickShown">
          <button type="button" class="pick-go" :disabled="suggestions.scanning" @click="askToRemove">{{ suggestions.scanning ? t("sug.scanning") : t("or.remove", chosen.length) }}</button>
        </PickBar>
      </div>
    </div>

    <aside class="panel" :class="{ closed: !prefs.details }" :inert="!prefs.details" aria-live="polite">
      <div class="panel-inner">
        <div class="orphan-actions">
          <button type="button" class="btn" :disabled="suggestions.scanning || removing" @click="rescan">
            {{ suggestions.scanning ? t("sug.scanning") : t("or.rescan") }}
          </button>
        </div>
        <p v-if="suggestions.scanned" class="note">{{ t("sug.total", suggestions.items.length, formatSize(totalKb) || "0 KB") }}</p>
        <p v-if="chosen.length && !prefs.permanentDelete" class="note">{{ t("sug.spaceNote") }}</p>
        <p v-if="suggestions.warnings.length" class="notice" :title="suggestions.warnings.join('\n')">
          {{ t("status.warnings", suggestions.warnings.length) }}
        </p>
        <div v-if="failures.length" class="notice" role="alert">
          <p>{{ t("wiz.doneFailed", failures.length) }}</p>
          <ul>
            <li v-for="(failure, index) in failures" :key="index">{{ failure }}</li>
          </ul>
        </div>

        <template v-if="current">
          <div class="panel-head">
            <h2>{{ current.name }}</h2>
          </div>
          <dl v-if="current.about" class="props">
            <template v-if="current.about.known_as">
              <dt>{{ t("col.about") }}</dt>
              <dd>{{ current.about.known_as }}</dd>
            </template>
            <template v-if="current.about.contents.length">
              <dt>{{ t("about.contains") }}</dt>
              <dd>{{ contentsText(current.about) }}</dd>
            </template>
            <template v-if="current.about.inside.length">
              <dt>{{ t("about.inside") }}</dt>
              <dd class="command">{{ current.about.inside.join("\n") }}</dd>
            </template>
          </dl>
          <p v-if="current.about?.contents.includes('browser_extension')" class="notice">{{ t("about.extensionWarning") }}</p>
          <dl class="props">
            <dt>{{ t("sug.why") }}</dt>
            <dd>{{ summary(current) }}</dd>
            <template v-if="current.installed_days != null">
              <dt>{{ t("col.date") }}</dt>
              <dd>{{ formatDate(programOf(current)?.install_date) }}</dd>
            </template>
            <template v-if="current.last_changed">
              <dt>{{ t("col.changed") }}</dt>
              <dd>{{ formatDate(current.last_changed) }}</dd>
            </template>
            <template v-if="suggestionKb(current)">
              <dt>{{ t("col.size") }}</dt>
              <dd>{{ formatSize(suggestionKb(current)) }}</dd>
            </template>
          </dl>
          <p v-if="current.why === 'not_opened'" class="note">{{ t("sug.recordNote") }}</p>
          <p v-else-if="current.why === 'no_usage_record'" class="note">{{ t("sug.noRecordNote") }}</p>
          <p v-else-if="current.why === 'cache'" class="note">{{ t("or.cacheNote") }}</p>
          <p v-else-if="current.why === 'starts_unopened'" class="note">{{ t("sug.startupNote") }}</p>
          <RatingReasons v-if="current.leftover" :confidence="current.leftover.confidence" />
          <button v-if="folderOf(current)" type="button" class="link" @click="openLocation(current)">{{ current.location }}</button>
          <p v-else class="command">{{ current.location }}</p>
          <template v-if="currentTargets.length > 1">
            <p class="note">{{ t("sug.contains", currentTargets.length) }}</p>
            <ul class="confirm-list">
              <li v-for="target in currentTargets.slice(0, SHOWN_TARGETS)" :key="targetText(target)">{{ targetText(target) }}</li>
            </ul>
          </template>
        </template>
        <p v-else class="empty">{{ t("panel.none") }}</p>
      </div>
    </aside>

    <dialog ref="confirmDialog" class="dialog wizard" aria-labelledby="suggestions-confirm-title">
      <h2 id="suggestions-confirm-title">{{ t("sug.confirm", chosen.length, formatSize(chosenKb) || "0 KB") }}</h2>
      <p class="note">{{ t(prefs.permanentDelete ? "sug.confirmPermanent" : "sug.confirmNote") }}</p>
      <ul class="confirm-list">
        <li v-for="item in chosen" :key="item.id">
          <strong>{{ item.name }}</strong>
          <span>{{ groupName(item.group) }} · {{ item.location }}</span>
        </li>
      </ul>
      <form method="dialog" class="dialog-buttons">
        <span class="spacer"></span>
        <button class="btn" autofocus>{{ t("btn.cancel") }}</button>
        <button type="button" class="btn danger" @click="removeChosen">{{ t("or.remove", chosen.length) }}</button>
      </form>
    </dialog>
  </div>
</template>
