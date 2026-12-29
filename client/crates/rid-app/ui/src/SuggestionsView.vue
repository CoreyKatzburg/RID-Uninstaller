<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from "vue";
import { report } from "./actions";
import { type Suggestion, type SuggestionGroup, api, formatSize, localMessage, targetText } from "./api";
import { type MsgKey, t } from "./i18n";
import { prefs } from "./prefs";
import RatingReasons from "./RatingReasons.vue";
import { byId, filter, job, refresh, refreshSuggestions, suggestionChecked, suggestions } from "./store";
import { agoText } from "./when";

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

const selectedId = ref<string | null>(null);
const removing = ref(false);
const failures = ref<string[]>([]);
const confirmDialog = ref<HTMLDialogElement>();
const collapsed = reactive(new Set<SuggestionGroup>());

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

/** The line under a name: why it is listed, and whose it may be. */
const summary = (item: Suggestion) => (item.owner ? `${reasonText(item)} · ${t("sug.owner", item.owner)}` : reasonText(item));

const matches = (item: Suggestion, query: string) =>
  !query || item.name.toLowerCase().includes(query) || item.location.toLowerCase().includes(query);

const groups = computed(() => {
  const query = filter.value.trim().toLowerCase();
  return GROUPS.map((group) => {
    const items = suggestions.items.filter((item) => item.group === group && matches(item, query));
    const ticked = items.filter((item) => suggestionChecked.has(item.id)).length;
    const sizeKb = items.reduce((sum, item) => sum + item.size_kb, 0);
    return { group, items, sizeKb, all: items.length > 0 && ticked === items.length, some: ticked > 0 };
  }).filter((entry) => entry.items.length > 0);
});

const rows = computed(() => groups.value.flatMap((entry) => entry.items));
const current = computed(() => rows.value.find((item) => item.id === selectedId.value) ?? null);
// Only what is shown is removed, so a tick hidden by the search can never remove anything unseen.
const chosen = computed(() => rows.value.filter((item) => suggestionChecked.has(item.id)));
const chosenKb = computed(() => chosen.value.reduce((sum, item) => sum + item.size_kb, 0));
const currentTargets = computed(() => (current.value?.action.kind === "delete" ? current.value.action.targets : []));
const totalKb = computed(() => suggestions.items.reduce((sum, item) => sum + item.size_kb, 0));

function toggle(item: Suggestion) {
  if (suggestionChecked.has(item.id)) suggestionChecked.delete(item.id);
  else suggestionChecked.add(item.id);
}

function toggleGroup(items: Suggestion[], checked: boolean) {
  for (const item of items) {
    if (checked) suggestionChecked.add(item.id);
    else suggestionChecked.delete(item.id);
  }
}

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

function toggleCollapsed(group: SuggestionGroup) {
  if (collapsed.has(group)) collapsed.delete(group);
  else collapsed.add(group);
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

onMounted(() => {
  if (!suggestions.scanned && !suggestions.scanning) rescan();
});
</script>

<template>
  <div class="body">
    <section class="list orphan-list" tabindex="0">
      <div v-if="suggestions.scanning && !suggestions.items.length" class="empty orphan-empty">
        <p>{{ t("sug.scanning") }}</p>
        <div class="progress" role="progressbar"><i></i></div>
      </div>
      <p v-else-if="!groups.length && filter" class="empty">{{ t("sug.noMatch", filter) }}</p>
      <p v-else-if="!groups.length" class="empty">{{ t("sug.none") }}</p>
      <div v-for="entry in groups" v-else :key="entry.group" class="orphan-group">
        <label class="check orphan-group-head">
          <input
            type="checkbox"
            :checked="entry.all"
            :indeterminate="entry.some && !entry.all"
            @change="toggleGroup(entry.items, ($event.target as HTMLInputElement).checked)"
          />
          <span class="orphan-group-title">{{ groupName(entry.group) }}</span>
          <span class="trace-size">{{ formatSize(entry.sizeKb) }}</span>
          <span class="count">{{ entry.items.length }}</span>
          <button type="button" class="link" :aria-expanded="!collapsed.has(entry.group)" @click.prevent="toggleCollapsed(entry.group)">
            {{ collapsed.has(entry.group) ? t("sug.show") : t("sug.hide") }}
          </button>
        </label>
        <div
          v-for="item in collapsed.has(entry.group) ? [] : entry.items"
          :key="item.id"
          class="orphan-row"
          :class="{ active: item.id === selectedId, ticked: suggestionChecked.has(item.id) }"
          @click="selectedId = item.id"
        >
          <label class="orphan-check" @click.stop>
            <input type="checkbox" :checked="suggestionChecked.has(item.id)" :aria-label="item.name" @change="toggle(item)" />
          </label>
          <div class="orphan-main">
            <div class="orphan-title">
              <span class="orphan-name" :title="item.name">{{ item.name }}</span>
              <span v-if="item.leftover?.documents" class="chip warn">{{ t("wiz.documents", item.leftover.documents) }}</span>
              <span class="trace-size">{{ formatSize(item.size_kb) }}</span>
            </div>
            <div class="orphan-path" :title="item.location">{{ summary(item) }}</div>
          </div>
        </div>
      </div>
    </section>

    <aside class="panel" :class="{ closed: !prefs.details }" :inert="!prefs.details" aria-live="polite">
      <div class="panel-inner">
        <div class="orphan-actions">
          <button type="button" class="btn" :disabled="suggestions.scanning || removing" @click="rescan">
            {{ suggestions.scanning ? t("sug.scanning") : t("or.rescan") }}
          </button>
          <button type="button" class="btn danger" :disabled="!chosen.length || removing || suggestions.scanning" @click="askToRemove">
            {{ t("or.remove", chosen.length) }}
          </button>
        </div>
        <p v-if="suggestions.scanned" class="note">{{ t("sug.total", suggestions.items.length, formatSize(totalKb) || "0 KB") }}</p>
        <p v-if="chosen.length" class="note">{{ t("sug.selected", chosen.length, formatSize(chosenKb) || "0 KB") }}</p>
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
          <dl class="props">
            <dt>{{ t("sug.why") }}</dt>
            <dd>{{ summary(current) }}</dd>
            <template v-if="current.installed_days != null">
              <dt>{{ t("col.date") }}</dt>
              <dd>{{ agoText(current.installed_days) }}</dd>
            </template>
            <template v-if="current.size_kb">
              <dt>{{ t("or.size") }}</dt>
              <dd>{{ formatSize(current.size_kb) }}</dd>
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
