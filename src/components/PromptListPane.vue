<script setup lang="ts">
import {
  Check,
  ChevronDown,
  MoreHorizontal,
  Pencil,
  Trash2,
  TriangleAlert,
  Code2,
  Copy,
  FileText,
  Pin,
  PinOff,
  Plus,
  Settings,
  Star,
} from "lucide-vue-next";
import { computed, useId } from "vue";
import {
  DropdownMenuRoot,
  DropdownMenuTrigger,
  DropdownMenuPortal,
  DropdownMenuContent,
  DropdownMenuItem,
} from "reka-ui";
import PdStatusMessage from "@/components/ui/PdStatusMessage.vue";

import { inspectTemplateVariables } from "@/composables/useTemplateVariables";
import PdBadge from "@/components/ui/PdBadge.vue";
import PdButton from "@/components/ui/PdButton.vue";
import PdIconButton from "@/components/ui/PdIconButton.vue";
import type { Prompt } from "@/types/prompt";

const props = defineProps<{
  prompts: Prompt[];
  selectedId: string | null;
  total: number;
  loading?: boolean;
  error?: string | null;
  copyingId?: string | null;
  copiedId?: string | null;
  deleting?: boolean;
}>();
const emit = defineEmits<{
  select: [prompt: Prompt];
  copy: [prompt: Prompt];
  favorite: [prompt: Prompt];
  pin: [prompt: Prompt];
  "manage-categories": [];
  new: [];
  retry: [];
  edit: [prompt: Prompt];
  delete: [prompt: Prompt];
}>();

const regionId = useId();
const bodyId = (id: string) => `${regionId}-body-${id}`;
const templateError = (prompt: Prompt) =>
  inspectTemplateVariables(prompt.body).error;
const updatedLabel = (prompt: Prompt) =>
  new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium" }).format(
    new Date(prompt.updatedAt),
  );
const countLabel = computed(() => `提示词列表 (${props.total})`);
const hasTemplate = (prompt: Prompt) => {
  const result = inspectTemplateVariables(prompt.body);
  return !result.error && result.variables.length > 0;
};
const copyLabel = (prompt: Prompt) => {
  if (props.copiedId === prompt.id) return "已复制";
  if (props.copyingId === prompt.id) return "正在复制提示词";
  return hasTemplate(prompt) ? "填写变量并复制提示词" : "复制提示词";
};
const selectFromKeyboard = (event: KeyboardEvent, prompt: Prompt) => {
  if (event.key !== "Enter" && event.key !== " ") return;
  event.preventDefault();
  emit("select", prompt);
};
</script>

<template>
  <section class="prompt-list-pane" aria-labelledby="prompt-list-title">
    <header>
      <div>
        <h2 id="prompt-list-title">{{ countLabel }}</h2>
        <span class="prompt-list-hint">点击标题展开全文</span>
      </div>
      <div>
        <PdButton
          variant="ghost"
          size="sm"
          data-test="list-manage-categories"
          @click="$emit('manage-categories')"
        >
          <template #leading><Settings aria-hidden="true" /></template>
          管理分类
        </PdButton>
        <PdButton
          variant="primary"
          size="sm"
          data-test="list-new-prompt"
          @click="$emit('new')"
        >
          <template #leading><Plus aria-hidden="true" /></template>
          新建提示词
        </PdButton>
      </div>
    </header>

    <div v-if="loading && !prompts.length" class="v3-pane-state">
      <span class="spinner" />正在读取本机数据库…
    </div>
    <div v-else-if="error && !prompts.length" class="v3-pane-state error-state">
      <strong>无法读取提示词</strong>
      <p>{{ error }}</p>
      <PdButton variant="primary" @click="$emit('retry')">重试</PdButton>
    </div>
    <div v-else-if="!prompts.length" class="v3-pane-state">
      <strong>没有符合条件的提示词</strong>
      <p>调整筛选条件，或创建一条新的提示词。</p>
    </div>
    <div v-else class="v3-prompt-list-region">
      <div
        v-if="error"
        class="v3-pane-inline-state"
        role="alert"
        data-test="list-refresh-error"
      >
        <span>刷新失败：{{ error }}</span>
        <PdButton
          variant="ghost"
          size="sm"
          data-test="list-refresh-retry"
          @click="$emit('retry')"
        >
          重试
        </PdButton>
      </div>
      <span v-if="loading" class="sr-only" role="status">正在刷新提示词…</span>
      <div
        class="v3-prompt-list"
        role="table"
        aria-labelledby="prompt-list-title"
        :aria-busy="loading || undefined"
      >
        <article
          v-for="prompt in prompts"
          :key="prompt.id"
          data-test="prompt-list-row"
          class="v3-prompt-row"
          :class="{ selected: selectedId === prompt.id }"
          role="row"
          :aria-selected="selectedId === prompt.id"
          @click="$emit('select', prompt)"
        >
          <div class="prompt-kind-cell" role="cell">
            <span class="prompt-kind" aria-hidden="true">
              <Code2 v-if="hasTemplate(prompt)" />
              <FileText v-else />
            </span>
          </div>
          <div class="prompt-row-main" role="cell">
            <button
              type="button"
              class="prompt-row-copy prompt-row-select"
              data-test="prompt-row-select"
              :aria-label="`选择提示词：${prompt.title}`"
              :aria-expanded="selectedId === prompt.id"
              :aria-controls="bodyId(prompt.id)"
              @click.stop="$emit('select', prompt)"
              @keydown="selectFromKeyboard($event, prompt)"
            >
              <span class="prompt-row-title">
                <strong>{{ prompt.title }}</strong
                ><ChevronDown class="prompt-expand-icon" aria-hidden="true" />
              </span>
              <span class="prompt-row-description">
                {{ prompt.description || prompt.body }}
              </span>
              <span class="prompt-row-meta"
                ><span class="prompt-row-tags">
                  <PdBadge v-for="tag in prompt.tags.slice(0, 3)" :key="tag">
                    {{ tag }}
                  </PdBadge>
                  <PdBadge class="category" tone="accent">
                    {{ prompt.categoryName }}
                  </PdBadge>
                </span>
                <small
                  >复制 {{ prompt.copyCount }} 次<span aria-hidden="true">
                    · </span
                  >更新于 {{ updatedLabel(prompt) }}</small
                >
              </span>
            </button>
            <section
              v-if="selectedId === prompt.id"
              :id="bodyId(prompt.id)"
              class="prompt-inline-preview"
              :aria-label="`${prompt.title}全文`"
              @click.stop
            >
              <PdStatusMessage
                v-if="templateError(prompt)"
                tone="danger"
                :icon="TriangleAlert"
                :message="`${templateError(prompt)!.message}。复制时将保留原始占位符。`"
              />
              <pre data-test="prompt-inline-body">{{ prompt.body }}</pre>
            </section>
          </div>
          <div class="prompt-row-actions" role="cell" @click.stop>
            <PdIconButton
              class="prompt-row-action favorite-action"
              data-test="list-favorite"
              :label="prompt.isFavorite ? '取消收藏' : '收藏'"
              :icon="Star"
              :pressed="prompt.isFavorite"
              @click="$emit('favorite', prompt)"
            />
            <PdIconButton
              class="prompt-row-action"
              data-test="list-pin"
              :label="prompt.isPinned ? '从便签移除' : '加入便签'"
              :icon="prompt.isPinned ? PinOff : Pin"
              :pressed="prompt.isPinned"
              @click="$emit('pin', prompt)"
            />
            <PdIconButton
              class="prompt-row-action"
              data-test="list-edit"
              label="编辑提示词"
              :icon="Pencil"
              @click="$emit('edit', prompt)"
            />
            <PdButton
              class="copy-action"
              size="sm"
              data-test="list-copy"
              :aria-label="copyLabel(prompt)"
              :disabled="copyingId === prompt.id"
              :aria-busy="copyingId === prompt.id || undefined"
              @click="$emit('copy', prompt)"
            >
              <template #leading
                ><Check v-if="copiedId === prompt.id" aria-hidden="true" /><Copy
                  v-else
                  aria-hidden="true"
              /></template>
              {{
                copiedId === prompt.id
                  ? "已复制"
                  : copyingId === prompt.id
                    ? "复制中"
                    : hasTemplate(prompt)
                      ? "填写并复制"
                      : "复制"
              }}
            </PdButton>
            <DropdownMenuRoot>
              <DropdownMenuTrigger as-child>
                <PdIconButton
                  class="prompt-row-action"
                  data-test="list-more"
                  :label="`更多操作：${prompt.title}`"
                  :icon="MoreHorizontal"
                />
              </DropdownMenuTrigger>
              <DropdownMenuPortal>
                <DropdownMenuContent
                  class="prompt-row-menu"
                  align="end"
                  :side-offset="4"
                  :collision-padding="12"
                >
                  <DropdownMenuItem
                    class="prompt-row-menu-item danger"
                    data-test="list-delete"
                    :disabled="deleting"
                    @select="$emit('delete', prompt)"
                  >
                    <Trash2 aria-hidden="true" />删除提示词
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenuPortal>
            </DropdownMenuRoot>
          </div>
        </article>
      </div>
    </div>
  </section>
</template>
