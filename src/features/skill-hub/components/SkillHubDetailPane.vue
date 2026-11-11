<script setup lang="ts">
import {
  AlertTriangle,
  Bot,
  Braces,
  FileText,
  FolderOpen,
  History,
} from "lucide-vue-next";
import { computed, ref, watch } from "vue";

import PdBadge from "@/components/ui/PdBadge.vue";
import PdButton from "@/components/ui/PdButton.vue";
import type { SkillDetail, SkillFilePreview, SkillHubError } from "../types";

const props = defineProps<{
  detail: SkillDetail | null;
  loading: boolean;
  error: SkillHubError | null;
  preview: SkillFilePreview | null;
  previewLoading: boolean;
  previewError: SkillHubError | null;
  snapshotSaving?: boolean;
  snapshotBusy?: boolean;
  snapshotError?: SkillHubError | null;
  restoreBusy?: boolean;
}>();

const emit = defineEmits<{
  preview: [relativePath: string];
  saveSnapshot: [skillId: string, revisionId: string];
  previewRestore: [skillId: string, revisionId: string];
  reviewPendingRestore: [skillId: string, rollback: boolean];
}>();

type DetailTab = "overview" | "files" | "agent" | "usage" | "versions";

const tabs: Array<{ id: DetailTab; label: string }> = [
  { id: "overview", label: "概览" },
  { id: "files", label: "文件" },
  { id: "agent", label: "Agent" },
  { id: "usage", label: "使用分析" },
  { id: "versions", label: "版本" },
];
const activeTab = ref<DetailTab>("overview");
const selectedFile = ref<string | null>(null);
const metadataText = computed(() =>
  props.detail ? JSON.stringify(props.detail.metadata, null, 2) : "",
);

watch(
  () => props.detail?.id,
  () => {
    activeTab.value = "overview";
    selectedFile.value = null;
  },
);

function formatTime(value: number): string {
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(value));
}

function formatBytes(value: number): string {
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`;
  return `${(value / (1024 * 1024)).toFixed(1)} MiB`;
}

function statusLabel(value: SkillDetail["status"]): string {
  return {
    valid: "有效",
    invalid: "无效",
    conflict: "名称冲突",
    missing: "已丢失",
    updating: "内容更新中",
  }[value];
}

function selectFile(relativePath: string): void {
  selectedFile.value = relativePath;
  emit("preview", relativePath);
}

function switchTabByKey(event: KeyboardEvent, index: number): void {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  const offset = event.key === "ArrowRight" ? 1 : -1;
  const next = (index + offset + tabs.length) % tabs.length;
  activeTab.value = tabs[next].id;
  const container = (event.currentTarget as HTMLElement).parentElement;
  container?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
}
</script>

<template>
  <section class="skill-detail-pane" aria-label="Skill 详情">
    <div
      v-if="loading && !detail"
      class="skill-detail-state"
      aria-live="polite"
    >
      <span class="spinner" aria-hidden="true"></span>
      <strong>正在读取 Skill 详情</strong>
    </div>
    <div v-else-if="!detail" class="skill-detail-state">
      <FolderOpen aria-hidden="true" />
      <strong>{{ error ? "详情读取失败" : "选择一个 Skill" }}</strong>
      <p v-if="error" role="alert">{{ error.code }} · {{ error.message }}</p>
      <p v-else>列表选中项的真实索引与修订会显示在这里。</p>
    </div>

    <template v-else>
      <header class="skill-detail-header">
        <div>
          <span class="eyebrow">{{ detail.folder }}</span>
          <h2>{{ detail.name || detail.folder }}</h2>
          <p>{{ detail.description || "未提供描述" }}</p>
        </div>
        <PdBadge :tone="detail.status === 'valid' ? 'success' : 'warning'">
          {{ statusLabel(detail.status) }}
        </PdBadge>
      </header>

      <p v-if="error" class="skill-inline-error" role="alert">
        {{ error.code }} · {{ error.message }}
      </p>

      <div class="skill-detail-tabs" role="tablist" aria-label="Skill 详情分页">
        <button
          v-for="(tab, index) in tabs"
          :id="`skill-tab-${tab.id}`"
          :key="tab.id"
          type="button"
          role="tab"
          :data-test="`skill-detail-tab-${tab.id}`"
          :aria-selected="activeTab === tab.id"
          :tabindex="activeTab === tab.id ? 0 : -1"
          :aria-controls="`skill-panel-${tab.id}`"
          @click="activeTab = tab.id"
          @keydown="switchTabByKey($event, index)"
        >
          {{ tab.label }}
        </button>
      </div>

      <div
        :id="`skill-panel-${activeTab}`"
        class="skill-detail-content"
        role="tabpanel"
        :aria-labelledby="`skill-tab-${activeTab}`"
      >
        <section v-if="activeTab === 'overview'" class="skill-overview-grid">
          <div>
            <small>相对文件夹</small><strong>{{ detail.folder }}</strong>
          </div>
          <div>
            <small>当前状态</small
            ><strong>{{ statusLabel(detail.status) }}</strong>
          </div>
          <div>
            <small>当前 revision</small
            ><strong>{{ detail.currentRevisionId || "尚无成功修订" }}</strong>
          </div>
          <div>
            <small>manifest hash</small
            ><code>{{
              detail.currentManifestHash || "尚无稳定 manifest"
            }}</code>
          </div>
          <div v-if="detail.errorCode" class="skill-overview-error">
            <AlertTriangle aria-hidden="true" />
            <span>
              <strong>{{ detail.errorCode }}</strong>
              {{ detail.errorMessage }}
            </span>
          </div>
          <details>
            <summary>已保留 frontmatter 元数据</summary>
            <pre>{{ metadataText }}</pre>
          </details>
        </section>

        <section v-else-if="activeTab === 'files'" class="skill-files-view">
          <div class="skill-file-list" aria-label="已索引文件">
            <button
              v-for="file in detail.currentFiles"
              :key="file.relativePath"
              type="button"
              :data-test="`skill-file-${file.relativePath}`"
              :class="{ selected: selectedFile === file.relativePath }"
              :disabled="!file.previewable"
              @click="selectFile(file.relativePath)"
            >
              <FileText aria-hidden="true" />
              <span>
                <strong>{{ file.relativePath }}</strong>
                <small>
                  {{ file.kind }} · {{ formatBytes(file.sizeBytes) }} ·
                  {{ file.previewable ? "可预览" : "不可预览" }}
                </small>
              </span>
            </button>
            <p v-if="detail.currentFiles.length === 0">尚无成功索引的文件。</p>
          </div>
          <div class="skill-file-preview" aria-live="polite">
            <div v-if="previewLoading" class="skill-preview-state">
              正在读取预览…
            </div>
            <div
              v-else-if="previewError"
              class="skill-preview-state danger"
              role="alert"
            >
              <AlertTriangle aria-hidden="true" />
              <strong>{{ previewError.code }}</strong>
              <span>
                {{
                  previewError.message
                }}。文件可能过大、不可预览或仍在更新，请手工扫描后重试。
              </span>
            </div>
            <template v-else-if="preview">
              <header>
                <strong>{{ preview.relativePath }}</strong>
                <small>{{ formatBytes(preview.sizeBytes) }}</small>
              </header>
              <pre>{{ preview.content }}</pre>
            </template>
            <div v-else class="skill-preview-state">选择可预览文本文件。</div>
          </div>
        </section>

        <section v-else-if="activeTab === 'agent'" class="skill-unknown-state">
          <Bot aria-hidden="true" />
          <strong>尚未登记</strong>
          <p>能力待验证。A1 不扫描 Agent，也不执行部署。</p>
        </section>

        <section v-else-if="activeTab === 'usage'" class="skill-unknown-state">
          <Braces aria-hidden="true" />
          <strong>未采集</strong>
          <p>使用频率未知。A1 不写入使用事件，未知不等于零。</p>
        </section>

        <section v-else class="skill-version-list">
          <p v-if="snapshotError" class="skill-version-error" role="alert">
            {{ snapshotError.message }}
          </p>
          <div
            v-if="detail.canCreateSnapshot && detail.pendingRestore"
            class="skill-version-pending"
          >
            <strong>{{
              detail.pendingRestore.rollbackRequested
                ? "待完成回滚"
                : "有待处理的恢复"
            }}</strong>
            <div class="skill-version-actions">
              <PdButton
                v-if="!detail.pendingRestore.rollbackRequested"
                size="sm"
                data-test="resume-skill-restore"
                :disabled="restoreBusy"
                @click="emit('reviewPendingRestore', detail.id, false)"
                >继续恢复</PdButton
              >
              <PdButton
                size="sm"
                data-test="rollback-skill-restore"
                :disabled="restoreBusy"
                @click="emit('reviewPendingRestore', detail.id, true)"
                >{{
                  detail.pendingRestore.rollbackRequested
                    ? "继续回滚"
                    : "回滚恢复"
                }}</PdButton
              >
            </div>
          </div>
          <article v-for="revision in detail.revisions" :key="revision.id">
            <History aria-hidden="true" />
            <div>
              <strong>{{ revision.manifestHash }}</strong>
              <small>
                <span v-if="revision.id === detail.currentRevisionId"
                  >当前版本 ·
                </span>
                {{ formatTime(revision.createdAt) }} · {{ revision.origin }} ·
                {{ revision.id }}
              </small>
              <small v-if="revision.snapshotCreatedAt != null">
                已保存快照 · {{ formatTime(revision.snapshotCreatedAt) }}
              </small>
              <PdButton
                v-else-if="
                  detail.canCreateSnapshot &&
                  detail.status === 'valid' &&
                  detail.currentRevisionId === revision.id &&
                  !detail.pendingRestore
                "
                class="skill-version-snapshot-action"
                size="sm"
                data-test="save-skill-snapshot"
                :loading="snapshotSaving"
                :disabled="snapshotBusy"
                @click="$emit('saveSnapshot', detail.id, revision.id)"
              >
                {{ snapshotSaving ? "正在保存快照" : "保存当前版本快照" }}
              </PdButton>
              <PdButton
                v-if="
                  detail.canCreateSnapshot &&
                  detail.status === 'valid' &&
                  !detail.pendingRestore &&
                  revision.snapshotCreatedAt != null &&
                  revision.id !== detail.currentRevisionId
                "
                class="skill-version-snapshot-action"
                size="sm"
                data-test="preview-skill-restore"
                :disabled="restoreBusy"
                @click="emit('previewRestore', detail.id, revision.id)"
                >预览恢复</PdButton
              >
            </div>
          </article>
          <p v-if="detail.revisions.length === 0">尚无稳定修订。</p>
        </section>
      </div>
    </template>
  </section>
</template>
