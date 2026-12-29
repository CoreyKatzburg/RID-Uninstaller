<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { report } from "./actions";
import { type Suggestion, type SuggestionGroup, api, formatSize, localMessage, targetText } from "./api";
import { type MsgKey, t } from "./i18n";
import { prefs } from "./prefs";
import RatingReasons from "./RatingReasons.vue";
import { byId, filter, job, refresh, refreshSuggestions, suggestionChecked, suggestions } from "./store";
import { agoText } from "./when";

const GROUPS: SuggestionGroup[] = ["apps_and_games", "developer_tools", "big_folders_and_caches", "leftovers", "startup"];

const selectedId = ref<string | null>(null);
const removing = ref(false);
const failures = ref<string[]>([]);
const confirmDialog = ref<HTMLDialogElement>();

const groupName = (group: SuggestionGroup) => t(`sg.${group}` as MsgKey);

function reasonText(item: Suggestion): string {
  switch (item.why) {
    case "not_opened":
      return t("why.not_opened", agoText(item.idle_days ?? 0));
    case "no_usage_record":
      return t("why.no_usage_record", agoText(item.installed_days ?? 0));
    case "not_changed":
      return t("why.not_changed", agoText(item.idle_days ?? 0));
    case "starts_unopened":
      return item.idle_days == null ? t("why.starts_no_record") : t("why.starts_unopened", agoText(item.idle_days));
    case "cache":
      return t("why.cache");
    default:
      return item.leftover ? t(`or.${item.leftover.reason}` as MsgKey) : t("why.leftover");
  }
}

const matches = (item: Suggestion, query: string) =>
  !query || item.name.toLowerCase().includes(query) || item.location.toLowerCase().includes(query);

const groups = computed(() => {
  const query = filter.value.trim().toLowerCase();
  return GROUPS.map((group) => {
    const items = suggestions.items.filter((item) => item.group === group && matches(item, query));
    const ticked = items.filter((item) => suggestionChecked.has(item.id)).length;
    return { group, items, all: items.length > 0 && ticked === items.length, some: ticked > 0 };
  }).filter((entry) => entry.items.length > 0);
});

const rows = computed(() => groups.value.flatMap((entry) => entry.items));
const current = computed(() => rows.value.find((item) => item.id === selectedId.value) ?? null);
// Only what is shown is removed, so a tick hidden by the search can never remove anything unseen.
const chosen = computed(() => rows.value.filter((item) => suggestionChecked.has(item.id)));
const chosenKb = computed(() => chosen.value.reduce((sum, item) => sum + item.size_kb, 0));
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

function openLocation(item: Suggestion) {
  if (item.action.kind === "delete" && item.action.target.kind === "dir") return api.openFolder(item.action.target.path).catch(report);
  if (item.action.kind === "uninstall" && item.location) return api.openFolder(item.location).catch(report);
}

const canOpen = (item: Suggestion) =>
  (item.action.kind === "delete" && item.action.target.kind === "dir") || (item.action.kind === "uninstall" && !!item.location);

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
    const targets = items.flatMap((item) => (item.action.kind === "delete" ? [item.action.target] : []));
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
          <span class="count">{{ entry.items.length }}</span>
        </label>
        <div
          v-for="item in entry.items"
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
            <div class="orphan-path" :title="item.location">{{ reasonText(item) }}</div>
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
            <dd>{{ reasonText(current) }}</dd>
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
          <button v-if="canOpen(current)" type="button" class="link" @click="openLocation(current)">{{ current.location }}</button>
          <p v-else class="command">{{ current.location }}</p>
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
