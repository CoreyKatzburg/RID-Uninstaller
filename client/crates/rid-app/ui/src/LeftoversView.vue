<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { report } from "./actions";
import { type Orphan, type OrphanCategory, type Report, api, formatSize, localMessage, targetText } from "./api";
import CategoryBar from "./CategoryBar.vue";
import type { ColumnDef } from "./columns";
import { type MsgKey, t } from "./i18n";
import PickBar from "./PickBar.vue";
import PickTable from "./PickTable.vue";
import { prefs } from "./prefs";
import RatingBadge from "./RatingBadge.vue";
import RatingReasons from "./RatingReasons.vue";
import { filter, leftovers, orphanCategories, orphanChecked, refresh, refreshOrphans, spotlight } from "./store";
import { aboutText, contentsText, formatDate } from "./tableText";
import { confirmBox, showMenu, showHistory, showToast } from "./ui";

const selectedKey = ref<string | null>(null);
const table = ref<{ reveal: (id: string) => void; scrollToTop: () => void }>();
const spotted = ref<string | null>(null);
// Locating a leftover selects its row; its tick, which decides what is removed, is left alone.
watch(
  spotlight,
  async (spot) => {
    if (spot?.kind !== "leftover") return;
    spotlight.value = null;
    selectedKey.value = spot.id;
    await nextTick();
    table.value?.reveal(spot.id);
    spotted.value = spot.id;
    setTimeout(() => spotted.value === spot.id && (spotted.value = null), 1600);
  },
  { immediate: true },
);
const removing = ref(false);
const resultReport = ref<Report | null>(null);
const resultDialog = ref<HTMLDialogElement>();

const textOf = (o: Orphan) => targetText(o.target);
const reasonText = (o: Orphan) => t(`or.${o.reason}` as MsgKey);
const categoryText = (c: OrphanCategory) => t(`oc.${c}` as MsgKey);

const matches = (o: Orphan, q: string) =>
  !q ||
  o.label.toLowerCase().includes(q) ||
  textOf(o).toLowerCase().includes(q) ||
  (o.related ?? "").toLowerCase().includes(q) ||
  reasonText(o).toLowerCase().includes(q) ||
  categoryText(o.category).toLowerCase().includes(q);

const shownGroup = computed({
  get: () => (leftovers.group === "all" ? "" : leftovers.group),
  set: (key: string) => (leftovers.group = (key || "all") as OrphanCategory | "all"),
});
const kinds = computed(() =>
  orphanCategories
    .map((category) => ({ key: category, name: categoryText(category), count: leftovers.items.filter((o) => o.category === category).length }))
    .filter((kind) => kind.count > 0),
);
watch(kinds, (now) => {
  if (shownGroup.value && !leftovers.scanning && !now.some((kind) => kind.key === shownGroup.value)) shownGroup.value = "";
});
watch(shownGroup, () => table.value?.scrollToTop());

const rows = computed(() => {
  const q = filter.value.trim().toLowerCase();
  return leftovers.items.filter((o) => (leftovers.group === "all" || leftovers.group === o.category) && matches(o, q));
});
const groupName = computed(() => (leftovers.group === "all" ? t("nav.leftovers") : t(`oc.${leftovers.group}` as MsgKey)));
const current = computed(() => rows.value.find((o) => o.id === selectedKey.value) ?? null);
// Only rows the current search/group shows are removed, so a hidden tick can never be deleted by accident.
const checkedItems = computed(() => rows.value.filter((o) => orphanChecked.has(o.id)));
const checkedKb = computed(() => checkedItems.value.reduce((sum, o) => sum + o.size_kb, 0));
const barShown = computed(() => checkedItems.value.length > 0 && !removing.value);

// One click must never take a whole lot of guesses: where some rows are doubtful the button ticks only the sure ones,
// and a doubtful one is ticked on its own.
const sureRows = computed(() => rows.value.filter((o) => o.certain));
const allSure = computed(() => sureRows.value.length === rows.value.length);
const allTicked = computed(() => sureRows.value.length > 0 && sureRows.value.every((o) => orphanChecked.has(o.id)));
const tickButton = computed(() => t(allTicked.value ? "pick.none" : allSure.value ? "upd.chooseAll" : "or.chooseSure"));

function untickShown() {
  for (const item of rows.value) orphanChecked.delete(item.id);
}
function tickOrUntick() {
  if (allTicked.value) return untickShown();
  for (const item of sureRows.value) orphanChecked.add(item.id);
}

const columns = computed<ColumnDef[]>(() => [
  { key: "name", label: t("col.name"), width: 0, sortable: true },
  { key: "about", label: t("col.about"), width: 340, sortable: true },
  { key: "size", label: t("col.size"), width: 92, sortable: true, hidden: !prefs.columns.size },
  { key: "changed", label: t("col.changed"), width: 130, sortable: true },
  { key: "safe", label: t("rate.title"), width: 130, sortable: true },
  { key: "reason", label: t("sug.why"), width: 260, sortable: true },
  { key: "location", label: t("col.location"), width: 320, sortable: true },
  { key: "type", label: t("sug.type"), width: 130, sortable: true },
]);

function sortValue(o: Orphan, column: string): string | number {
  switch (column) {
    case "about":
      return aboutText(o.about);
    case "size":
      return o.size_kb;
    case "changed":
      return o.last_modified ?? "";
    case "safe":
      return o.confidence.points;
    case "reason":
      return reasonText(o);
    case "location":
      return textOf(o);
    case "type":
      return categoryText(o.category);
    default:
      return o.label;
  }
}
const failures = computed(() => resultReport.value?.log.filter((l) => !l.ok) ?? []);
const okCount = computed(() => (resultReport.value ? resultReport.value.log.length - failures.value.length : 0));

const cutoff = () => new Date(Date.now() - 30 * 864e5).toISOString().slice(0, 10);
const isRecent = (o: Orphan) => !!o.last_modified && o.last_modified >= cutoff();

function toggle(o: Orphan) {
  if (orphanChecked.has(o.id)) orphanChecked.delete(o.id);
  else orphanChecked.add(o.id);
}

function registryPath(key: string) {
  if (key.startsWith("HKLM\\")) return "HKEY_LOCAL_MACHINE" + key.slice(4);
  if (key.startsWith("HKCU\\")) return "HKEY_CURRENT_USER" + key.slice(4);
  return key;
}

function locationOf(o: Orphan): string {
  const target = o.target;
  if (target.kind === "dir") return target.path;
  if (target.kind === "file") return target.path.replace(/\\[^\\]*$/, "");
  if (target.kind === "reg_key" || target.kind === "reg_value") return registryPath(target.key);
  return "";
}

function openLocation(o: Orphan) {
  const target = o.target;
  if (target.kind === "dir") return api.openFolder(target.path).catch(report);
  if (target.kind === "file") return api.openFolder(locationOf(o)).catch(report);
  if (target.kind === "reg_key" || target.kind === "reg_value") return api.openRegistry(registryPath(target.key)).catch(report);
}

function openContext(o: Orphan, e: MouseEvent) {
  e.preventDefault();
  e.stopPropagation();
  selectedKey.value = o.id;
  showMenu(e, [
    { label: t("or.copyPath"), run: () => navigator.clipboard.writeText(textOf(o)).catch(report) },
    { label: t("st.openLocation"), disabled: !locationOf(o), run: () => openLocation(o) },
  ]);
}

async function rescan() {
  await refreshOrphans().catch(report);
  if (selectedKey.value && !leftovers.items.some((o) => o.id === selectedKey.value)) selectedKey.value = null;
}

async function removeSelected() {
  const items = checkedItems.value;
  if (!items.length || removing.value) return;
  const kb = formatSize(checkedKb.value) || "0 KB";
  const question = prefs.permanentDelete
    ? t("or.confirmRemovePermanent", items.length, kb)
    : t("or.confirmRemove", items.length, kb);
  if (!(await confirmBox(question))) return;
  removing.value = true;
  try {
    const done = await api.removeOrphans(items.map((o) => o.target), prefs.permanentDelete);
    // What could not be removed stays ticked for another try.
    const kept = new Set(done.log.filter((l) => !l.ok).map((l) => `${l.target.kind} ${targetText(l.target)}`));
    for (const o of items) if (!kept.has(`${o.target.kind} ${textOf(o)}`)) orphanChecked.delete(o.id);
    if (kept.size || done.pending_reboot.length) {
      resultReport.value = done;
      resultDialog.value?.showModal();
    } else {
      const open = done.batch ? [{ label: t("wiz.openQuarantine"), run: () => void (showHistory.value = true) }] : [];
      showToast(t("or.resultTitle"), t(done.batch ? "wiz.doneUndo" : "wiz.done", done.log.length), open);
    }
    // The installed list may have lost a broken entry; the leftover scan is stale either way.
    await Promise.all([refresh().catch(console.error), refreshOrphans().catch(console.error)]);
    if (selectedKey.value && !leftovers.items.some((o) => o.id === selectedKey.value)) selectedKey.value = null;
  } catch (e) {
    report(e);
  } finally {
    removing.value = false;
  }
}

// Scanned on every visit, so that things uninstalled from another page do not stay listed. Ticks are kept.
onMounted(() => {
  if (!leftovers.scanning) refreshOrphans().catch(report);
});
</script>

<template>
  <div class="body">
    <div class="upd-main">
      <CategoryBar
        v-if="leftovers.items.length"
        v-model="shownGroup"
        :label="t('sug.type')"
        :total="leftovers.items.length"
        :kinds="kinds"
        :button="tickButton"
        :button-disabled="!sureRows.length"
        @press="tickOrUntick"
      />
      <div class="list-box">
        <PickTable
          ref="table"
          v-model:active-id="selectedKey"
          table="leftovers"
          :label="t('nav.leftovers')"
          :columns="columns"
          :rows="rows"
          :row-id="(o) => o.id"
          :row-name="(o) => o.label"
          :row-title="(o) => `${o.label}\n${textOf(o)}`"
          :sort-value="sortValue"
          :ticked="orphanChecked"
          :search="filter"
          :bar-shown="barShown"
          :spotted="spotted"
          @toggle="toggle"
          @tick-all="tickOrUntick"
          @open="openLocation"
          @context="openContext"
        >
          <template #cell="{ row: o, column }">
            <span v-if="column === 'about'" :title="aboutText(o.about)">{{ aboutText(o.about) }}</span>
            <template v-else-if="column === 'size'">{{ formatSize(o.size_kb) }}</template>
            <template v-else-if="column === 'changed'">{{ formatDate(o.last_modified) }}</template>
            <RatingBadge v-else-if="column === 'safe'" :confidence="o.confidence" />
            <span v-else-if="column === 'reason'" :title="reasonText(o)"><span v-if="o.documents" class="chip warn">{{ t("wiz.documents", o.documents) }}</span> {{ reasonText(o) }}</span>
            <span v-else-if="column === 'location'" :title="textOf(o)">{{ textOf(o) }}</span>
            <template v-else-if="column === 'type'">{{ categoryText(o.category) }}</template>
          </template>
          <template #empty>
            <div v-if="leftovers.scanning" class="upd-empty" role="status">
              <div class="progress"><i></i></div>
              <p>{{ t("or.scanning") }}</p>
            </div>
            <p v-else-if="filter" class="empty">{{ t("list.noMatch", filter, groupName) }}</p>
            <p v-else-if="leftovers.items.length" class="empty">{{ t("or.emptyGroup") }}</p>
            <p v-else class="empty">{{ t("or.none") }}</p>
          </template>
        </PickTable>
        <PickBar :show="barShown" :text="t('sug.selected', checkedItems.length, formatSize(checkedKb) || '0 KB')" @clear="untickShown">
          <button type="button" class="pick-go" :disabled="leftovers.scanning" @click="removeSelected">{{ leftovers.scanning ? t("or.scanning") : t("or.remove", checkedItems.length) }}</button>
        </PickBar>
      </div>
    </div>

    <aside class="panel" :class="{ closed: !prefs.details }" :inert="!prefs.details" aria-live="polite">
      <div class="panel-inner">
        <div class="orphan-actions">
          <button type="button" class="btn" :disabled="leftovers.scanning || removing" @click="rescan">
            {{ leftovers.scanning ? t("or.scanning") : t("or.rescan") }}
          </button>
        </div>
        <p v-if="leftovers.scanned" class="note">{{ t("or.scanned", leftovers.scannedRoots, leftovers.durationMs) }}</p>
        <p v-if="leftovers.warnings.length" class="notice" :title="leftovers.warnings.join('\n')">
          {{ t("status.warnings", leftovers.warnings.length) }}
        </p>

        <template v-if="current">
          <div class="panel-head">
            <h2>{{ current.label }}</h2>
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
            <dt>{{ t("sug.type") }}</dt>
            <dd>{{ categoryText(current.category) }}</dd>
            <dt>{{ t("sug.why") }}</dt>
            <dd>{{ reasonText(current) }}</dd>
            <template v-if="current.related">
              <dt>{{ t("or.related") }}</dt>
              <dd class="command">{{ current.related }}</dd>
            </template>
            <template v-if="current.last_modified">
              <dt>{{ t("col.changed") }}</dt>
              <dd>{{ formatDate(current.last_modified) }}</dd>
            </template>
            <template v-if="current.size_kb">
              <dt>{{ t("col.size") }}</dt>
              <dd>{{ formatSize(current.size_kb) }}</dd>
            </template>
          </dl>
          <RatingReasons :confidence="current.confidence" />
          <p v-if="current.documents" class="notice">{{ t("wiz.documents", current.documents) }}</p>
          <p v-if="current.category === 'dev_cache'" class="note">{{ t("or.cacheNote") }}</p>
          <p v-else-if="!current.certain" class="note">{{ t("or.reviewNote") }}</p>
          <p v-else class="note">{{ t("or.strongNote") }}</p>
          <p v-if="current.contains_executable" class="note">{{ t("or.containsExecutable") }}</p>
          <p v-if="isRecent(current)" class="note">{{ t("or.recentWarning") }}</p>
          <button v-if="locationOf(current)" type="button" class="link" @click="openLocation(current)">{{ textOf(current) }}</button>
          <p v-else class="command">{{ textOf(current) }}</p>
        </template>
        <p v-else class="empty">{{ t("panel.none") }}</p>
      </div>
    </aside>

    <dialog ref="resultDialog" class="dialog wizard" aria-labelledby="leftovers-result-title" @close="resultReport = null">
      <h2 id="leftovers-result-title">{{ t("or.resultTitle") }}</h2>
      <template v-if="resultReport">
        <p role="status">{{ t("wiz.done", okCount) }}</p>
        <div v-if="failures.length" class="notice" role="alert">
          <p>{{ t("wiz.doneFailed", failures.length) }}</p>
          <ul>
            <li v-for="(f, i) in failures" :key="i">{{ targetText(f.target) }}: {{ localMessage(f.message) }}</li>
          </ul>
        </div>
        <div v-if="resultReport.pending_reboot.length" class="notice">
          <p>{{ t(resultReport.batch ? "wiz.pending" : "wiz.pendingDelete") }}</p>
          <ul>
            <li v-for="p in resultReport.pending_reboot" :key="p">{{ p }}</li>
          </ul>
        </div>
        <p v-if="resultReport.batch" class="note">{{ t("wiz.undo") }}</p>
      </template>
      <form method="dialog" class="dialog-buttons">
        <span class="spacer"></span>
        <button class="btn primary" autofocus>{{ t("btn.close") }}</button>
      </form>
    </dialog>
  </div>
</template>
