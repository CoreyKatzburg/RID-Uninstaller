<script setup lang="ts" generic="Row">
/**
 * The table of things that can be ticked for removal, used by the Suggestions and Leftovers pages. It looks and works
 * like the program list: columns that can be sorted, moved and resized, and an icon that turns into a tick box.
 */
import { computed, ref, watch } from "vue";
import { type ColumnDef, useColumns } from "./columns";
import PickIcon from "./PickIcon.vue";
import { prefs } from "./prefs";
import { byText } from "./store";
import TableHead from "./TableHead.vue";
import { nameParts } from "./tableText";
import { useVirtual } from "./virtual";

const props = defineProps<{
  /** The name under which this table's column order and widths are remembered. */
  table: string;
  label: string;
  columns: ColumnDef[];
  rows: Row[];
  rowId: (row: Row) => string;
  rowName: (row: Row) => string;
  /** Shown when the pointer rests on the name. */
  rowTitle: (row: Row) => string;
  /** What a column is sorted by. */
  sortValue: (row: Row, column: string) => string | number;
  ticked: Set<string>;
  search: string;
  /** Whether the bar with what is ticked covers the end of the list. */
  barShown: boolean;
  /** A row to mark briefly, such as one the search for everything led to. */
  spotted?: string | null;
}>();
/** The row being looked at, whose details are in the side panel. */
const activeId = defineModel<string | null>("activeId", { required: true });
const emit = defineEmits<{ toggle: [row: Row]; tickAll: []; open: [row: Row]; context: [row: Row, event: MouseEvent] }>();

const cols = useColumns(props.table, () => props.columns);
const columnSpan = computed(() => cols.columns.length + (cols.filler ? 1 : 0));

/** An empty key keeps the order the scan gave. */
const sort = ref({ key: "", desc: false });
function sortBy(key: string) {
  sort.value = { key, desc: sort.value.key === key && !sort.value.desc };
}
const sorted = computed(() => {
  const { key, desc } = sort.value;
  if (!key) return props.rows;
  const list = [...props.rows].sort((first, second) => {
    const one = props.sortValue(first, key);
    const other = props.sortValue(second, key);
    return typeof one === "number" && typeof other === "number" ? one - other : byText(String(one), String(other));
  });
  return desc ? list.reverse() : list;
});

const listElement = ref<HTMLElement>();
const rowHeight = computed(() => (prefs.compact ? 30 : 40));
const HEADING_HEIGHT = 33;
const virtual = useVirtual(listElement, () => sorted.value.length, () => rowHeight.value, HEADING_HEIGHT, () => (props.barShown ? 64 : 0));
const visibleRows = computed(() => sorted.value.slice(virtual.first, virtual.last));
watch(
  () => props.search,
  () => listElement.value?.scrollTo(0, 0),
);

function onKey(event: KeyboardEvent) {
  const list = sorted.value;
  if (!list.length || event.target !== listElement.value) return;
  const at = list.findIndex((row) => props.rowId(row) === activeId.value);
  const pageLength = Math.max(1, Math.floor((listElement.value.clientHeight - HEADING_HEIGHT) / rowHeight.value) - 1);
  const to = { ArrowDown: at + 1, ArrowUp: at < 0 ? 0 : at - 1, PageDown: at + pageLength, PageUp: at - pageLength, Home: 0, End: list.length - 1 }[event.key];
  if (to !== undefined) {
    const next = Math.max(0, Math.min(to, list.length - 1));
    activeId.value = props.rowId(list[next]);
    virtual.reveal(next);
  } else if (event.key === " " && at >= 0) emit("toggle", list[at]);
  else if (event.key.toLowerCase() === "a" && event.ctrlKey) emit("tickAll");
  else return;
  event.preventDefault();
}

function toggle(row: Row) {
  activeId.value = props.rowId(row);
  emit("toggle", row);
}

defineExpose({
  /** Brings a row into the middle of the list and gives the list the keyboard. */
  reveal(id: string) {
    virtual.reveal(sorted.value.findIndex((row) => props.rowId(row) === id), true);
    listElement.value?.focus({ preventScroll: true });
  },
  scrollToTop: () => listElement.value?.scrollTo(0, 0),
});
</script>

<template>
  <section ref="listElement" class="list" :class="{ picking: barShown }" tabindex="0" :aria-label="label" @keydown="onKey" @scroll.passive="virtual.onScroll">
    <table v-if="sorted.length" role="grid" aria-multiselectable="true" :aria-rowcount="sorted.length" :style="{ '--row-h': `${rowHeight}px`, minWidth: `${cols.minWidth}px` }">
      <TableHead :cols="cols" :sort="sort.key ? sort : undefined" @sort="sortBy" />
      <tbody>
        <tr v-if="virtual.first" class="spacer" aria-hidden="true" :style="{ height: `${virtual.first * rowHeight}px` }"><td :colspan="columnSpan"></td></tr>
        <tr
          v-for="(row, position) in visibleRows"
          :key="rowId(row)"
          :aria-rowindex="virtual.first + position + 1"
          :aria-selected="activeId === rowId(row)"
          :class="{ picked: ticked.has(rowId(row)), spot: spotted === rowId(row) }"
          @click="activeId = rowId(row)"
          @dblclick="emit('open', row)"
          @contextmenu="emit('context', row, $event)"
        >
          <td v-for="column in cols.columns" :key="column.key" :class="`col-${column.key}`">
            <div v-if="column.key === 'name'" class="name-cell">
              <PickIcon :on="ticked.has(rowId(row))" @pick="toggle(row)">
                <slot name="icon" :row="row"><span class="app-icon placeholder" aria-hidden="true"></span></slot>
              </PickIcon>
              <span class="text" :title="rowTitle(row)">
                {{ nameParts(rowName(row), search)[0] }}<mark>{{ nameParts(rowName(row), search)[1] }}</mark
                >{{ nameParts(rowName(row), search)[2] }}
              </span>
            </div>
            <slot v-else name="cell" :row="row" :column="column.key" />
          </td>
          <td v-if="cols.filler"></td>
        </tr>
        <tr v-if="virtual.last < sorted.length" class="spacer" aria-hidden="true" :style="{ height: `${(sorted.length - virtual.last) * rowHeight}px` }"><td :colspan="columnSpan"></td></tr>
      </tbody>
    </table>
    <slot v-else name="empty" />
  </section>
</template>
