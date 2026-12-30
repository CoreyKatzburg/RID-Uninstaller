<script setup lang="ts">
/** The row of kinds above a table: all of them, or one. The button at the end ticks what is shown. */
import { t } from "./i18n";

defineProps<{
  label: string;
  total: number;
  kinds: { key: string; name: string; count: number }[];
  button: string;
  buttonDisabled: boolean;
}>();
/** The kind being shown; empty shows every kind. */
const shown = defineModel<string>({ required: true });
defineEmits<{ press: [] }>();
</script>

<template>
  <div class="upd-bar category-bar">
    <div class="pills" role="group" :aria-label="label">
      <button type="button" class="pill" :aria-pressed="!shown" @click="shown = ''">{{ t("cat.all") }}<b>{{ total }}</b></button>
      <button v-for="kind in kinds" :key="kind.key" type="button" class="pill" :aria-pressed="shown === kind.key" @click="shown = shown === kind.key ? '' : kind.key">
        {{ kind.name }}<b>{{ kind.count }}</b>
      </button>
    </div>
    <button type="button" class="btn ghost" :disabled="buttonDisabled" @click="$emit('press')">{{ button }}</button>
  </div>
</template>
