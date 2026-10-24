<script setup lang="ts">
import {
  Check,
  Clipboard,
  FolderOpen,
  PackageSearch,
  RefreshCw,
} from "lucide-vue-next";

import PdButton from "@/components/ui/PdButton.vue";
import type { SkillLibrary } from "../types";

defineProps<{
  library: SkillLibrary;
  configuring: boolean;
  scanning: boolean;
  importing: boolean;
  copyState: "idle" | "copied" | "error";
}>();

const emit = defineEmits<{
  choose: [];
  copy: [];
  import: [trigger: HTMLElement | null];
  scan: [];
}>();

function requestImport(event: MouseEvent): void {
  emit(
    "import",
    event.currentTarget instanceof HTMLElement ? event.currentTarget : null,
  );
}

function formatTime(value: number | null): string {
  if (value === null) return "尚未扫描";
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(value));
}
</script>

<template>
  <section class="skill-path-bar" aria-label="中央 Skill 库路径">
    <div class="skill-path-copy">
      <label for="skill-library-path">已验证中央库</label>
      <input
        id="skill-library-path"
        data-test="skill-library-path"
        :value="library.displayPath"
        readonly
        spellcheck="false"
        title="可选中完整路径手工复制"
        @focus="($event.target as HTMLInputElement).select()"
      />
      <small>
        验证 {{ formatTime(library.validatedAt) }} · 最后扫描
        {{ formatTime(library.lastSuccessfulScanAt) }}
      </small>
    </div>
    <div class="skill-path-actions">
      <PdButton
        size="sm"
        data-test="skill-change-library"
        :disabled="configuring || scanning || importing"
        @click="$emit('choose')"
      >
        <template #leading><FolderOpen aria-hidden="true" /></template>
        更改目录
      </PdButton>
      <PdButton
        size="sm"
        data-test="skill-copy-path"
        :disabled="configuring || importing"
        @click="$emit('copy')"
      >
        <template #leading>
          <Check v-if="copyState === 'copied'" aria-hidden="true" />
          <Clipboard v-else aria-hidden="true" />
        </template>
        {{ copyState === "copied" ? "已复制" : "复制路径" }}
      </PdButton>
      <PdButton
        size="sm"
        data-test="skill-import-local"
        :loading="importing"
        :disabled="configuring || scanning"
        @click="requestImport"
      >
        <template #leading><PackageSearch aria-hidden="true" /></template>
        {{ importing ? "正在预览" : "导入本地 Skill" }}
      </PdButton>
      <PdButton
        variant="primary"
        size="sm"
        data-test="skill-manual-scan"
        :loading="scanning"
        :disabled="configuring || importing"
        @click="$emit('scan')"
      >
        <template #leading><RefreshCw aria-hidden="true" /></template>
        {{ scanning ? "正在扫描" : "手工扫描" }}
      </PdButton>
    </div>
  </section>
</template>
