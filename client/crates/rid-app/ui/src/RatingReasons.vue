<script setup lang="ts">
import { computed } from "vue";
import type { Confidence } from "./api";
import { type MsgKey, t } from "./i18n";
import RatingBadge from "./RatingBadge.vue";

/** The rating, with what speaks for removing it and what speaks for keeping it. */
const props = defineProps<{ confidence: Confidence }>();
const sides = computed(() =>
  [
    { heading: t("rate.for"), against: false, clues: props.confidence.clues.filter((clue) => clue.points > 0) },
    { heading: t("rate.against"), against: true, clues: props.confidence.clues.filter((clue) => clue.points < 0) },
  ].filter((side) => side.clues.length > 0),
);
</script>

<template>
  <div class="rating-reasons">
    <p class="rating-head">
      <span>{{ t("rate.title") }}</span>
      <RatingBadge :confidence="confidence" />
    </p>
    <template v-for="side in sides" :key="side.heading">
      <p class="rating-side" :class="{ against: side.against }">{{ side.heading }}</p>
      <ul>
        <li v-for="clue in side.clues" :key="clue.signal">{{ t(`clue.${clue.signal}` as MsgKey) }}</li>
      </ul>
    </template>
  </div>
</template>
