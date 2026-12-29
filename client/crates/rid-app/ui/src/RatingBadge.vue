<script setup lang="ts">
import type { Confidence } from "./api";
import { t } from "./i18n";

/** How sure RID is that something really is a leftover, as one coloured word. */
defineProps<{ confidence: Confidence }>();
</script>

<template>
  <span class="rating" :class="`rating-${confidence.rating}`">{{ t(`rate.${confidence.rating}`) }}</span>
</template>
