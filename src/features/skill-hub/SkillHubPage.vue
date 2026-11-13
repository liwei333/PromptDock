<script setup lang="ts">
import { listen } from "@tauri-apps/api/event";
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  FolderOpen,
  LibraryBig,
  LoaderCircle,
  RefreshCw,
  Search,
} from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";

import PdBadge from "@/components/ui/PdBadge.vue";
import PdButton from "@/components/ui/PdButton.vue";
import PdSelect from "@/components/ui/PdSelect.vue";
import {
  chooseLocalSkillDirectory,
  chooseSkillLibraryDirectory,
  copySkillLibraryPath,
} from "./api";
import SkillAgentRegistry from "./components/SkillAgentRegistry.vue";
import SkillImportPreviewDialog from "./components/SkillImportPreviewDialog.vue";
import SkillLibraryRelocation from "./components/SkillLibraryRelocation.vue";
import SkillMigrationDialog from "./components/SkillMigrationDialog.vue";
import SkillHubDetailPane from "./components/SkillHubDetailPane.vue";
import SkillRestoreDialog from "./components/SkillRestoreDialog.vue";
import SkillHubPathBar from "./components/SkillHubPathBar.vue";
import { useSkillHubStore } from "./store";
import type { SkillHubChangeEvent, SkillStatus } from "./types";

const store = useSkillHubStore();
const activePage = ref<"library" | "agents">("library");
function matchesSnapshotSelection(
  selection: { skillId: string; revisionId: string } | null,
): boolean {
  return (
    selection != null &&
    selection.skillId === store.detail?.id &&
    selection.revisionId === store.detail.currentRevisionId
  );
}
const keyword = ref(store.query.keyword ?? "");
const status = ref(
  store.query.statuses?.length === 1 ? store.query.statuses[0] : "",
);
const choosing = ref(false);
const choosingImport = ref(false);
const pendingPath = ref("");
const copyState = ref<"idle" | "copied" | "error">("idle");
const copyError = ref("");
const importFocusTarget = ref<HTMLElement | null>(null);
let searchTimer: ReturnType<typeof setTimeout> | null = null;
let copyTimer: ReturnType<typeof setTimeout> | null = null;
let stopListening: (() => void) | null = null;
let disposed = false;

const statusOptions = [
  { value: "valid", label: "有效" },
  { value: "invalid", label: "无效" },
  { value: "conflict", label: "名称冲突" },
  { value: "missing", label: "已丢失" },
  { value: "updating", label: "内容更新中" },
];

const counts = computed(() => {
  const result = { valid: 0, invalid: 0, conflict: 0, missing: 0, updating: 0 };
  for (const skill of store.skills) result[skill.status] += 1;
  return result;
});
const hasPartialProblems = computed(
  () =>
    counts.value.invalid +
      counts.value.conflict +
      counts.value.missing +
      counts.value.updating >
    0,
);

function querySnapshot() {
  return {
    keyword: keyword.value.trim() || undefined,
    statuses: status.value ? [status.value as SkillStatus] : undefined,
  };
}

function updateKeyword(value: string): void {
  keyword.value = value;
  if (searchTimer) window.clearTimeout(searchTimer);
  searchTimer = window.setTimeout(() => {
    searchTimer = null;
    void store.refreshList(querySnapshot());
  }, 180);
}

function updateStatus(value: string): void {
  status.value = value;
  void store.refreshList(querySnapshot());
}

async function chooseLibrary(): Promise<void> {
  if (choosing.value || store.busy) return;
  choosing.value = true;
  try {
    const path = await chooseSkillLibraryDirectory();
    if (path && !disposed) {
      pendingPath.value = path;
      await store.configure(path);
    }
  } catch (reason) {
    if (!disposed) {
      store.operationError = {
        code: "ROOT_UNVERIFIED",
        message:
          reason instanceof Error ? reason.message : "无法打开目录选择器",
      };
    }
  } finally {
    choosing.value = false;
  }
}

async function copyPath(): Promise<void> {
  if (!store.library) return;
  copyState.value = "idle";
  copyError.value = "";
  try {
    await copySkillLibraryPath(store.library.displayPath);
    if (disposed) return;
    copyState.value = "copied";
    if (copyTimer) window.clearTimeout(copyTimer);
    copyTimer = window.setTimeout(() => {
      if (!disposed) copyState.value = "idle";
      copyTimer = null;
    }, 1400);
  } catch {
    if (disposed) return;
    copyState.value = "error";
    copyError.value =
      "系统剪贴板写入失败。完整路径仍保留在上方，可选中后手工复制。";
  }
}

async function chooseLocalSkill(trigger: HTMLElement | null): Promise<void> {
  if (choosingImport.value || store.busy) return;
  importFocusTarget.value =
    trigger ??
    (document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null);
  choosingImport.value = true;
  let previewOpened = false;
  try {
    const path = await chooseLocalSkillDirectory();
    if (path && !disposed) {
      previewOpened = true;
      await store.previewLocalImport(path);
    }
  } catch (reason) {
    if (!disposed) {
      store.operationError = {
        code: "ROOT_UNVERIFIED",
        message:
          reason instanceof Error ? reason.message : "无法打开目录选择器",
      };
    }
  } finally {
    choosingImport.value = false;
    if (!previewOpened) {
      const target = importFocusTarget.value;
      importFocusTarget.value = null;
      await nextTick();
      if (!disposed && target?.isConnected) target.focus();
    }
  }
}

async function dismissImportPreview(): Promise<void> {
  if (store.importConfirming) return;
  const target = importFocusTarget.value;
  importFocusTarget.value = null;
  await store.closeImportPreview();
  await nextTick();
  if (!disposed && target?.isConnected) target.focus();
}

function rowStatusLabel(value: SkillStatus): string {
  return {
    valid: "有效",
    invalid: "无效",
    conflict: "名称冲突",
    missing: "已丢失",
    updating: "内容更新中",
  }[value];
}

function selectByKey(event: KeyboardEvent, index: number): void {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault();
  if (store.skills.length === 0) return;
  const offset = event.key === "ArrowDown" ? 1 : -1;
  const next = (index + offset + store.skills.length) % store.skills.length;
  void store.loadDetail(store.skills[next].id);
  const container = (event.currentTarget as HTMLElement).parentElement;
  container
    ?.querySelectorAll<HTMLButtonElement>('[role="option"]')
    [next]?.focus();
}

function handleFocus(): void {
  void store.load();
}

async function startListener(): Promise<void> {
  try {
    const unlisten = await listen<SkillHubChangeEvent>(
      "skill-hub:changed",
      () => {
        if (disposed) return;
        void store.load();
        if (store.migrationListOpen && !store.migrationManaging)
          void store.loadMigrations();
      },
    );
    if (disposed) unlisten();
    else stopListening = unlisten;
  } catch {
    // Event delivery is only a hint. Entry, focus and manual retry still query SQLite.
  }
}

onMounted(() => {
  window.addEventListener("focus", handleFocus);
  void store.load();
  void startListener();
});

onBeforeUnmount(() => {
  disposed = true;
  window.removeEventListener("focus", handleFocus);
  stopListening?.();
  stopListening = null;
  if (searchTimer) window.clearTimeout(searchTimer);
  if (copyTimer) window.clearTimeout(copyTimer);
  importFocusTarget.value = null;
  if (store.importPreviewOpen) void store.closeImportPreview();
  store.closeMigrationList();
});
</script>

<template>
  <main class="skill-hub-main-area" aria-labelledby="skill-hub-title">
    <header class="skill-hub-header">
      <div>
        <span class="eyebrow">本地离线索引</span>
        <h1 id="skill-hub-title">Skill Hub</h1>
        <p>中央目录保存 Skill 内容，PromptDock 保存索引与修订。</p>
      </div>
      <span class="skill-offline-mark"
        ><CheckCircle2 aria-hidden="true" /> 离线</span
      >
    </header>

    <nav class="skill-hub-nav" aria-label="Skill Hub 功能">
      <button
        type="button"
        data-test="skill-hub-library"
        :class="{ active: activePage === 'library' }"
        :aria-current="activePage === 'library' ? 'page' : undefined"
        @click="activePage = 'library'"
      >
        Skill 库
      </button>
      <button data-test="skill-hub-future-usage" type="button" disabled>
        使用分析 <small>后续阶段</small>
      </button>
      <button
        type="button"
        data-test="skill-hub-agent"
        :class="{ active: activePage === 'agents' }"
        :aria-current="activePage === 'agents' ? 'page' : undefined"
        @click="activePage = 'agents'"
      >
        Agent 与部署
      </button>
      <button data-test="skill-hub-future-sync" type="button" disabled>
        同步与冲突 <small>后续阶段</small>
      </button>
    </nav>

    <KeepAlive>
      <SkillAgentRegistry v-if="activePage === 'agents'" />
    </KeepAlive>

    <template v-if="activePage === 'agents'" />

    <section
      v-else-if="store.initialLoading && !store.hasSnapshot"
      class="skill-page-state"
      aria-live="polite"
      aria-busy="true"
    >
      <LoaderCircle class="spin-icon" aria-hidden="true" />
      <h2>正在读取本地索引</h2>
      <p>从 promptdock.sqlite3 加载中央库配置，不会扫描其他目录。</p>
    </section>

    <section
      v-else-if="store.initialError && !store.hasSnapshot"
      class="skill-page-state danger"
    >
      <AlertCircle aria-hidden="true" />
      <h2>无法读取 Skill Hub 索引</h2>
      <p role="alert">
        {{ store.initialError.code }} · {{ store.initialError.message }}
      </p>
      <PdButton
        variant="primary"
        data-test="skill-initial-retry"
        @click="store.load()"
      >
        <template #leading><RefreshCw aria-hidden="true" /></template>
        重试读取
      </PdButton>
    </section>

    <section v-else-if="!store.library" class="skill-page-state unconfigured">
      <span class="skill-state-icon"><LibraryBig aria-hidden="true" /></span>
      <h2>尚未选择中央 Skill 库</h2>
      <p>
        仅读取你明确选择的本地目录；不会自动扫描其他目录、HOME、Agent 或工作区。
      </p>
      <label v-if="store.configuring && pendingPath" class="skill-pending-path">
        <span>正在验证存在性、目录类型、读权限与边界</span>
        <input :value="pendingPath" readonly spellcheck="false" />
      </label>
      <PdButton
        variant="primary"
        data-test="skill-hub-choose-library"
        :loading="choosing || store.configuring"
        @click="chooseLibrary"
      >
        <template #leading><FolderOpen aria-hidden="true" /></template>
        {{ store.configuring ? "正在验证目录" : "选择中央库" }}
      </PdButton>
      <p v-if="store.operationError" class="skill-state-error" role="alert">
        {{ store.operationError.code }} · {{ store.operationError.message }}
      </p>
    </section>

    <section v-else class="skill-hub-content">
      <SkillHubPathBar
        :library="store.library"
        :configuring="store.configuring || choosing"
        :scanning="store.scanning"
        :importing="choosingImport || store.importPreviewLoading"
        :copy-state="copyState"
        @choose="chooseLibrary"
        @copy="copyPath"
        @import="chooseLocalSkill"
        @scan="store.scan()"
      />
      <div class="skill-migration-toolbar">
        <SkillLibraryRelocation :busy="store.busy" @changed="store.load()" />
        <PdButton
          size="sm"
          data-test="skill-migration-operations"
          :disabled="store.busy"
          @click="store.openMigrationList"
          >迁移记录</PdButton
        >
      </div>

      <div
        v-if="store.configuring && pendingPath"
        class="skill-banner scanning"
        aria-live="polite"
      >
        <LoaderCircle class="spin-icon" aria-hidden="true" />
        <span>
          <strong>正在验证新目录</strong>
          <input
            class="skill-inline-path"
            :value="pendingPath"
            readonly
            spellcheck="false"
          />
        </span>
      </div>

      <p
        v-if="copyError"
        data-test="skill-copy-error"
        class="skill-banner danger"
        role="alert"
      >
        <AlertCircle aria-hidden="true" /> {{ copyError }}
      </p>
      <div v-if="store.refreshError" class="skill-banner danger" role="alert">
        <AlertCircle aria-hidden="true" />
        <span>
          <strong>刷新失败，已保留最近成功快照</strong>
          {{ store.refreshError.code }} · {{ store.refreshError.message }}
        </span>
        <PdButton size="sm" @click="store.load()">重试</PdButton>
      </div>
      <div v-if="store.operationError" class="skill-banner danger" role="alert">
        <AlertTriangle aria-hidden="true" />
        <span>
          <strong>{{ store.operationError.code }}</strong>
          {{ store.operationError.message }}
        </span>
        <PdButton size="sm" @click="store.clearOperationError()">关闭</PdButton>
      </div>
      <div
        v-if="store.library.status === 'missing'"
        class="skill-banner danger"
        role="alert"
      >
        <AlertCircle aria-hidden="true" />
        <span><strong>目录不存在或已移动</strong> 最近成功索引仍保留。</span>
      </div>
      <div
        v-else-if="store.library.status === 'permission_denied'"
        class="skill-banner danger"
        role="alert"
      >
        <AlertCircle aria-hidden="true" />
        <span><strong>没有读取权限</strong> 请恢复目录权限或更改中央库。</span>
      </div>
      <div
        v-else-if="store.library.status === 'error'"
        class="skill-banner danger"
        role="alert"
      >
        <AlertTriangle aria-hidden="true" />
        <span>
          <strong>{{ store.library.errorCode || "ROOT_UNVERIFIED" }}</strong>
          {{
            store.library.errorMessage || "中央库状态异常，最近成功索引仍保留。"
          }}
        </span>
      </div>
      <div
        v-if="store.scanning"
        class="skill-banner scanning"
        aria-live="polite"
      >
        <LoaderCircle class="spin-icon" aria-hidden="true" />
        <span
          ><strong>正在扫描</strong> 列表保留，完成前不会提交半稳定修订。</span
        >
      </div>
      <div
        v-if="store.library.lastSuccessfulScanAt === null"
        class="skill-banner neutral"
        role="status"
      >
        <AlertCircle aria-hidden="true" />
        <span
          ><strong>已验证，尚未扫描</strong>
          点击“手工扫描”建立首份真实索引。</span
        >
      </div>

      <section
        class="skill-library-workbench"
        :aria-busy="store.refreshing || store.scanning"
      >
        <section class="skill-list-pane" aria-labelledby="skill-list-title">
          <header>
            <div>
              <h2 id="skill-list-title">Skill 列表</h2>
              <small v-if="hasPartialProblems">
                有效 {{ counts.valid }} · 无效 {{ counts.invalid }} · 冲突
                {{ counts.conflict }} · 丢失 {{ counts.missing }} · 更新中
                {{ counts.updating }}
              </small>
              <small v-else>{{ store.skills.length }} 个真实索引结果</small>
            </div>
          </header>
          <div class="skill-list-filters">
            <label class="skill-search">
              <Search aria-hidden="true" />
              <input
                :value="keyword"
                type="search"
                :disabled="store.busy"
                aria-label="搜索 Skill 名称或描述"
                placeholder="搜索名称 / 描述"
                @input="
                  updateKeyword(($event.target as HTMLInputElement).value)
                "
              />
            </label>
            <PdSelect
              data-test="skill-status-filter"
              :model-value="status"
              label="Skill 状态筛选"
              placeholder="全部状态"
              clear-label="全部状态"
              :options="statusOptions"
              :disabled="store.busy"
              @update:model-value="updateStatus"
            />
          </div>
          <div
            v-if="store.refreshing && !store.scanning"
            class="skill-list-refresh"
            aria-live="polite"
          >
            正在刷新索引…
          </div>
          <div
            v-if="store.skills.length"
            class="skill-list"
            role="listbox"
            aria-labelledby="skill-list-title"
          >
            <button
              v-for="(skill, index) in store.skills"
              :key="skill.id"
              type="button"
              role="option"
              :data-test="`skill-row-${skill.id}`"
              :aria-selected="store.selectedId === skill.id"
              :class="[
                skill.status,
                { selected: store.selectedId === skill.id },
              ]"
              @click="store.loadDetail(skill.id)"
              @keydown="selectByKey($event, index)"
            >
              <span class="skill-row-icon" aria-hidden="true">
                <CheckCircle2 v-if="skill.status === 'valid'" />
                <AlertTriangle v-else-if="skill.status !== 'updating'" />
                <LoaderCircle v-else />
              </span>
              <span class="skill-row-copy">
                <strong>{{ skill.name || skill.folder }}</strong>
                <small>{{ skill.folder }}</small>
                <span>{{
                  skill.description || skill.errorMessage || "未提供描述"
                }}</span>
                <em v-if="skill.errorCode"
                  >{{ skill.errorCode }} · {{ skill.errorMessage }}</em
                >
              </span>
              <PdBadge :tone="skill.status === 'valid' ? 'success' : 'warning'">
                {{ rowStatusLabel(skill.status) }}
              </PdBadge>
            </button>
          </div>
          <div v-else class="skill-list-empty">
            <LibraryBig aria-hidden="true" />
            <strong v-if="keyword || status"
              >没有匹配当前搜索或状态的 Skill</strong
            >
            <strong v-else-if="store.library.lastSuccessfulScanAt !== null">
              0 个有效 Skill
            </strong>
            <strong v-else>尚未扫描中央库</strong>
            <p
              v-if="
                !keyword &&
                !status &&
                store.library.lastSuccessfulScanAt !== null
              "
            >
              未发现一级 Skill 目录；没有插入任何演示数据。
            </p>
          </div>
        </section>

        <SkillHubDetailPane
          :detail="store.detail"
          :loading="store.detailLoading"
          :error="store.detailError"
          :preview="store.preview"
          :preview-loading="store.previewLoading"
          :preview-error="store.previewError"
          :snapshot-busy="store.snapshotRequest !== null"
          :snapshot-saving="matchesSnapshotSelection(store.snapshotRequest)"
          :snapshot-error="
            matchesSnapshotSelection(store.snapshotError)
              ? store.snapshotError?.error
              : null
          "
          :restore-busy="store.busy || store.snapshotRequest !== null"
          @preview="store.previewFile"
          @preview-restore="store.previewRestore"
          @review-pending-restore="store.reviewPendingRestore"
          @save-snapshot="store.saveSnapshot"
        />
      </section>
    </section>

    <SkillRestoreDialog
      v-if="store.restoreDialog"
      :name="store.restoreDialog.skillName"
      :action="store.restoreDialog.action"
      :revision-id="store.restoreDialog.revisionId"
      :plan="store.restorePlan"
      :loading="store.restoreLoading"
      :running="store.restoreRunning"
      :done="store.restoreDone"
      :error="store.restoreError"
      @dismiss="store.closeRestore"
      @confirm="store.confirmRestore"
    />
    <SkillImportPreviewDialog
      :mode="store.importPreviewMode"
      :open="store.importPreviewOpen"
      :source-path="store.importPreviewSourcePath"
      :plan="
        store.importPreviewMode === 'migration'
          ? store.migrationPreview
          : store.importPreview
      "
      :loading="store.importPreviewLoading"
      :error="store.importPreviewError"
      :expired="store.importPreviewExpired"
      :confirming="store.importConfirming"
      :confirmed="store.importConfirmed"
      :confirm-error="store.importConfirmError"
      @dismiss="dismissImportPreview"
      @change-mode="store.changeImportPreviewMode"
      @expired="store.expireImportPreview"
      @confirm="store.confirmImport"
      @confirm-migration="store.confirmMigration"
    />
    <SkillMigrationDialog
      :open="store.migrationListOpen"
      :items="store.migrations"
      :loading="store.migrationListLoading"
      :working="store.migrationManaging"
      :error="store.migrationListError"
      @dismiss="store.closeMigrationList"
      @reload="store.loadMigrations"
      @confirm="store.manageMigration"
    />
  </main>
</template>
