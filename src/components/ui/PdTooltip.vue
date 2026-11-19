<script setup lang="ts">
import {
  TooltipContent,
  TooltipPortal,
  TooltipProvider,
  TooltipRoot,
  TooltipTrigger,
} from "reka-ui";

withDefaults(
  defineProps<{
    text: string;
    delayDuration?: number;
    skipDelayDuration?: number;
  }>(),
  {
    delayDuration: 500,
    skipDelayDuration: 300,
  },
);

defineEmits<{
  escape: [event: KeyboardEvent];
}>();
</script>

<template>
  <!-- Skip-delay scope is intentionally per wrapper; sharing a provider across feature windows requires a separately approved refactor. -->
  <TooltipProvider
    :delay-duration="delayDuration"
    :skip-delay-duration="skipDelayDuration"
  >
    <TooltipRoot>
      <TooltipTrigger as-child>
        <slot />
      </TooltipTrigger>
      <TooltipPortal>
        <TooltipContent
          class="pd-tooltip-content"
          :side-offset="6"
          :collision-padding="12"
          @escape-key-down="$emit('escape', $event)"
        >
          {{ text }}
        </TooltipContent>
      </TooltipPortal>
    </TooltipRoot>
  </TooltipProvider>
</template>
