<script setup lang="ts">
import type { Confidence } from "./api";
import { type MsgKey, t } from "./i18n";
import RatingBadge from "./RatingBadge.vue";

/** The rating with each reason for it and what that reason was worth. */
defineProps<{ confidence: Confidence }>();
const signed = (points: number) => (points > 0 ? `+${points}` : String(points));
</script>

<template>
  <div class="rating-reasons">
    <p class="rating-head">
      <span>{{ t("rate.title") }}</span>
      <RatingBadge :confidence="confidence" />
    </p>
    <ul>
      <li v-for="clue in confidence.clues" :key="clue.signal">
        <span>{{ t(`clue.${clue.signal}` as MsgKey) }}</span>
        <span class="points" :class="{ against: clue.points < 0 }">{{ signed(clue.points) }}</span>
      </li>
    </ul>
  </div>
</template>
