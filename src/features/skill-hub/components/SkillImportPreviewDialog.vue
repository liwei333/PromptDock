<script setup lang="ts">
import {
  AlertCircle,
  CheckCircle2,
  Clock3,
  FileDiff,
  LoaderCircle,
  ShieldCheck,
} from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import PdBadge from "@/components/ui/PdBadge.vue";
import PdButton from "@/components/ui/PdButton.vue";
import PdDialog from "@/components/ui/PdDialog.vue";
import type {
  LocalSkillPreviewMode,
  SkillHubError,
  SkillImportClassification,
  SkillImportDiffEntry,
  SkillImportPreviewPlan,
  SkillMigrationPreview,
} from "../types";

const props = withDefaults(
  defineProps<{
    open: boolean;
    sourcePath?: string;
    plan?: SkillImportPreviewPlan | SkillMigrationPreview | null;
    mode?: LocalSkillPreviewMode;
    loading?: boolean;
    error?: SkillHubError | null;
    expired?: boolean;
    confirming?: boolean;
    confirmed?: boolean;
    confirmError?: SkillHubError | null;
  }>(),
  {
    sourcePath: "",
    plan: null,
    mode: "copy",
    loading: false,
    error: null,
    expired: false,
    confirming: false,
    confirmed: false,
    confirmError: null,
  },
);

const emit = defineEmits<{
  dismiss: [];
  changeMode: [mode: LocalSkillPreviewMode];
  expired: [planToken: string];
  confirm: [];
  confirmMigration: [ownershipConfirmed: boolean];
}>();

const copyPlan = computed(() =>
  props.plan && "planToken" in props.plan ? props.plan : null,
);
const migration = computed(() =>
  props.plan && "migrationHash" in props.plan ? props.plan : null,
);

const blockedMessages: Record<string, string> = {
  ALREADY_MANAGED: "所选目录已经由中央库管理。",
  NAME_CONFLICT: "中央库已有同名异内容的 Skill，请先处理名称冲突。",
  FOLDER_CONFLICT: "目标目录已被占用，请先处理目录冲突。",
  DUPLICATE_AMBIGUOUS: "中央库有多个内容相同的目录，请先处理重复项。",
  DUPLICATE_UNVERIFIED: "相同内容的目标尚未通过索引和文件复核。",
  SOURCE_UNVERIFIED: "无法验证来源目录及其完整文件清单。",
  OVERLAPPING_ROOTS: "来源目录和中央库或应用数据目录的范围重叠。",
};
const migrationStatus = computed(() => {
  const plan = migration.value;
  if (!plan) return "";
  if (plan.action === "publish_new") return "将发布新的中央 Skill";
  if (plan.action === "reuse_existing") return "复用已有中央 Skill";
  return blockedMessages[plan.blockReason ?? ""] ?? "迁移条件未满足。";
});
const targetFolder = computed(() =>
  migration.value?.action === "reuse_existing"
    ? migration.value.target.existingFolder
    : props.plan?.target.proposedFolder,
);

const ownershipConfirmed = ref(false);
watch(
  () => [props.open, props.mode, migration.value?.migrationHash] as const,
  () => {
    ownershipConfirmed.value = false;
  },
);
const showMigrationConfirm = computed(
  () =>
    props.mode === "migration" &&
    migration.value?.canConfirmMigration === true &&
    migration.value.action !== "blocked" &&
    !props.loading &&
    !props.expired &&
    !props.confirmed,
);

const canConfirm = computed(
  () =>
    props.mode === "copy" &&
    copyPlan.value?.canConfirm === true &&
    copyPlan.value.classification === "new" &&
    !props.loading &&
    !props.error &&
    !props.expired &&
    !props.confirmed,
);

const footerActions = ref<HTMLElement | null>(null);
let expiryTimer: ReturnType<typeof setTimeout> | null = null;
let focusTimer: ReturnType<typeof setTimeout> | null = null;

const classificationCopy: Record<
  SkillImportClassification,
  { label: string; tone: "success" | "warning" | "neutral" }
> = {
  new: { label: "可导入的新 Skill", tone: "success" },
  duplicate_content: { label: "内容重复", tone: "neutral" },
  name_conflict: { label: "名称冲突", tone: "warning" },
  folder_conflict: { label: "目标文件夹冲突", tone: "warning" },
  already_managed: { label: "已由中央库管理", tone: "neutral" },
};

const classification = computed(() =>
  props.plan ? classificationCopy[props.plan.classification] : null,
);
const metadataText = computed(() =>
  props.plan ? JSON.stringify(props.plan.source.metadata, null, 2) : "",
);
const diffGroups = computed<
  Array<{
    key: "added" | "modified" | "removed";
    label: string;
    items: SkillImportDiffEntry[];
  }>
>(() => [
  { key: "added", label: "新增", items: props.plan?.diff.added ?? [] },
  { key: "modified", label: "修改", items: props.plan?.diff.modified ?? [] },
  { key: "removed", label: "移除", items: props.plan?.diff.removed ?? [] },
]);

function formatBytes(value: number): string {
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`;
  return `${(value / (1024 * 1024)).toFixed(1)} MiB`;
}

function shortHash(value: string | null): string {
  return value ? `${value.slice(0, 12)}…` : "无";
}

function optionalBytes(value: number | null): string {
  return value === null ? "无" : formatBytes(value);
}

function executableLabel(value: boolean | null): string {
  if (value === null) return "无";
  return value ? "已设置" : "未设置";
}

function previewableLabel(value: boolean | null): string {
  if (value === null) return "无";
  return value ? "是" : "否";
}

function optionalText(value: string | null): string {
  return value ?? "无";
}

function clearExpiryTimer(): void {
  if (expiryTimer) window.clearTimeout(expiryTimer);
  expiryTimer = null;
}

function scheduleExpiry(): void {
  clearExpiryTimer();
  if (!props.open || !copyPlan.value || props.expired) return;
  const { planToken, expiresAt } = copyPlan.value;
  const remaining = expiresAt - Date.now();
  if (remaining <= 0) {
    queueMicrotask(() => emit("expired", planToken));
    return;
  }
  expiryTimer = window.setTimeout(() => {
    expiryTimer = null;
    emit("expired", planToken);
  }, remaining);
}

function focusCloseAction(): void {
  if (focusTimer) window.clearTimeout(focusTimer);
  focusTimer = window.setTimeout(() => {
    focusTimer = null;
    footerActions.value
      ?.querySelector<HTMLButtonElement>(
        '[data-test="close-skill-import-preview"]',
      )
      ?.focus();
  }, 0);
}

watch(
  () =>
    [
      props.open,
      copyPlan.value?.planToken,
      copyPlan.value?.expiresAt,
      props.expired,
    ] as const,
  () => scheduleExpiry(),
  { immediate: true },
);
watch(
  () => props.open,
  async (open) => {
    if (!open) return;
    await nextTick();
    focusCloseAction();
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  clearExpiryTimer();
  if (focusTimer) window.clearTimeout(focusTimer);
});
</script>

<template>
  <PdDialog
    :open="open"
    :title="
      mode === 'migration' ? '迁移本地 Skill 预览' : '导入本地 Skill 预览'
    "
    description="核对本地文件与中央库的检查结果。"
    close-label="关闭导入本地 Skill 预览"
    :dismissible="!confirming"
    :close-on-outside="!confirming"
    class="skill-import-dialog"
    @dismiss="$emit('dismiss')"
  >
    <div
      class="skill-import-footer-actions"
      role="group"
      aria-label="本地 Skill 处理方式"
    >
      <PdButton
        size="sm"
        data-test="skill-preview-mode-copy"
        :aria-pressed="mode === 'copy'"
        :disabled="confirming || confirmed || !!confirmError"
        @click="$emit('changeMode', 'copy')"
        >复制到中央库</PdButton
      >
      <PdButton
        size="sm"
        data-test="skill-preview-mode-migration"
        :aria-pressed="mode === 'migration'"
        :disabled="confirming || confirmed || !!confirmError"
        @click="$emit('changeMode', 'migration')"
        >预览迁移</PdButton
      >
    </div>
    <div ref="content" class="skill-import-preview" aria-live="polite">
      <section v-if="loading" class="skill-import-state" aria-busy="true">
        <LoaderCircle class="spin-icon" aria-hidden="true" />
        <div>
          <strong>正在安全校验本地 Skill</strong>
          <p>正在核对路径身份、完整 manifest、稳定性和中央库冲突。</p>
          <code>{{ sourcePath }}</code>
        </div>
      </section>

      <section v-else-if="error" class="skill-import-state danger" role="alert">
        <AlertCircle aria-hidden="true" />
        <div>
          <strong>{{ error.code }}</strong>
          <p>{{ error.message }}</p>
          <code>{{ sourcePath }}</code>
        </div>
      </section>

      <template v-else-if="plan">
        <div v-if="expired" class="skill-import-expired" role="alert">
          <Clock3 aria-hidden="true" />
          <span>
            <strong v-if="confirmError?.code === 'BASE_STALE'"
              >预览需要更新</strong
            >
            <strong v-else>预览计划已过期</strong>
            关闭后重新选择并预览。
          </span>
        </div>

        <div v-if="confirmError" class="skill-import-state danger" role="alert">
          <AlertCircle aria-hidden="true" />
          <div>
            <strong>{{
              mode === "migration" ? "迁移未完成" : "导入未完成"
            }}</strong>
            <p>{{ confirmError.message }}</p>
          </div>
        </div>
        <div class="skill-import-safety" role="status">
          <ShieldCheck aria-hidden="true" />
          <div v-if="migration">
            <strong>{{
              confirmed ? "迁移完成，原目录已归档" : migrationStatus
            }}</strong>
            <template
              v-if="migration.requiresOwnershipConfirmation && !confirmed"
            >
              <p>
                中央副本通过校验并入库后，来源目录才可移入可恢复的备份位置。
              </p>
              <p>
                执行前需确认来源管理权。其他工具正在管理此目录时，需先完成管理权交接。
              </p>
            </template>
            <label v-if="showMigrationConfirm">
              <input
                v-model="ownershipConfirmed"
                type="checkbox"
                :disabled="confirming"
                data-test="confirm-migration-ownership"
              />
              我有权迁移此目录，其他工具的管理权交接已完成或不适用
            </label>
            <p
              v-if="
                !migration.canConfirmMigration && migration.action !== 'blocked'
              "
            >
              当前平台仅支持迁移预览。
            </p>
          </div>
          <strong v-else-if="confirmed">导入完成</strong>
          <strong v-else-if="confirming">正在导入 Skill</strong>
          <strong v-else-if="canConfirm"
            >确认后将完整复制到中央库，保留来源文件</strong
          >
          <strong
            v-else-if="
              copyPlan?.canConfirm === false && plan.classification === 'new'
            "
          >
            当前平台仅支持导入预览
          </strong>
          <strong v-else>当前仅预览，不会修改来源或中央库</strong>
        </div>

        <section class="skill-import-summary">
          <header>
            <div>
              <span class="eyebrow">{{
                migration ? "迁移计划" : "确定性导入计划"
              }}</span>
              <h3>{{ plan.source.name || plan.source.folder }}</h3>
              <p>{{ plan.source.description || "未提供描述" }}</p>
            </div>
            <PdBadge
              v-if="migration"
              :tone="migration.action === 'blocked' ? 'warning' : 'neutral'"
            >
              {{ migration.action === "blocked" ? "迁移受阻" : "迁移预览" }}
            </PdBadge>
            <PdBadge v-else :tone="classification?.tone ?? 'neutral'">
              {{ classification?.label }}
            </PdBadge>
          </header>
          <dl>
            <div>
              <dt>来源路径</dt>
              <dd>
                <code>{{ plan.source.displayPath }}</code>
              </dd>
            </div>
            <div>
              <dt>文件</dt>
              <dd>
                {{ plan.source.fileCount }} 个 ·
                {{ formatBytes(plan.source.totalBytes) }}
              </dd>
            </div>
            <div>
              <dt>来源 manifest</dt>
              <dd>
                <code :title="plan.source.manifestHash || undefined">
                  {{ shortHash(plan.source.manifestHash) }}
                </code>
              </dd>
            </div>
            <div>
              <dt>计划 hash</dt>
              <dd>
                <code :title="migration?.migrationHash ?? plan.planHash">{{
                  shortHash(migration?.migrationHash ?? plan.planHash)
                }}</code>
              </dd>
            </div>
            <div>
              <dt>建议目标</dt>
              <dd>
                <code>{{ targetFolder }}</code>
              </dd>
            </div>
            <div>
              <dt>现有 Skill</dt>
              <dd>
                {{ plan.target.existingFolder || "无" }}
                <code v-if="plan.target.existingManifestHash">
                  · {{ shortHash(plan.target.existingManifestHash) }}
                </code>
              </dd>
            </div>
          </dl>
        </section>

        <section class="skill-import-ownership">
          <CheckCircle2 aria-hidden="true" />
          <div>
            <strong>所有权分析</strong>
            <p>{{ plan.ownership.reason }}</p>
            <small>
              来源 {{ plan.ownership.source }} · 目标
              {{ plan.ownership.target }}
            </small>
          </div>
        </section>

        <section
          class="skill-import-diff"
          aria-labelledby="skill-import-diff-title"
        >
          <header>
            <FileDiff aria-hidden="true" />
            <div>
              <h3 id="skill-import-diff-title">文件级差异</h3>
              <p>基于完整、稳定排序的 manifest。</p>
            </div>
          </header>
          <div class="skill-import-diff-groups">
            <article v-for="group in diffGroups" :key="group.key">
              <h4>{{ group.label }} {{ group.items.length }}</h4>
              <ul v-if="group.items.length">
                <li v-for="item in group.items" :key="item.relativePath">
                  <code>{{ item.relativePath }}</code>
                  <span class="skill-import-diff-facts">
                    <small>
                      内容 / SHA-256 {{ shortHash(item.sourceSha256) }} →
                      {{ shortHash(item.targetSha256) }}
                    </small>
                    <small>
                      大小 {{ optionalBytes(item.sourceSizeBytes) }} →
                      {{ optionalBytes(item.targetSizeBytes) }}
                    </small>
                    <small>
                      可执行位 {{ executableLabel(item.sourceExecutable) }} →
                      {{ executableLabel(item.targetExecutable) }}
                    </small>
                    <small>
                      类型 {{ optionalText(item.sourceKind) }} →
                      {{ optionalText(item.targetKind) }}
                    </small>
                    <small>
                      可预览 {{ previewableLabel(item.sourcePreviewable) }} →
                      {{ previewableLabel(item.targetPreviewable) }}
                    </small>
                  </span>
                </li>
              </ul>
              <p v-else>无</p>
            </article>
          </div>
        </section>

        <details class="skill-import-manifest">
          <summary>完整来源 manifest（{{ plan.source.files.length }}）</summary>
          <ul>
            <li v-for="file in plan.source.files" :key="file.relativePath">
              <code>{{ file.relativePath }}</code>
              <small>
                {{ file.kind }} · {{ formatBytes(file.sizeBytes) }} ·
                {{ file.executable ? "可执行位已设置" : "不可执行" }} ·
                {{ file.previewable ? "可预览" : "不可预览" }} · SHA-256
                {{ file.sha256 }}
              </small>
            </li>
          </ul>
        </details>

        <details class="skill-import-metadata">
          <summary>已保留的 frontmatter 元数据</summary>
          <pre>{{ metadataText }}</pre>
        </details>

        <ul v-if="plan.warnings.length" class="skill-import-warnings">
          <li v-for="warning in plan.warnings" :key="warning">
            {{ warning }}
          </li>
        </ul>
      </template>

      <section v-else class="skill-import-state">
        <AlertCircle aria-hidden="true" />
        <div>
          <strong>没有可显示的预览</strong>
          <p>关闭后重新选择一个本地 Skill 目录。</p>
        </div>
      </section>
    </div>

    <template #footer>
      <div ref="footerActions" class="skill-import-footer-actions">
        <PdButton
          data-test="close-skill-import-preview"
          :disabled="confirming"
          @click="$emit('dismiss')"
        >
          {{ confirmed ? "完成" : "关闭预览" }}
        </PdButton>
        <PdButton
          v-if="canConfirm"
          data-test="confirm-skill-import"
          variant="primary"
          :loading="confirming"
          @click="$emit('confirm')"
        >
          {{ confirming ? "正在导入" : confirmError ? "重试导入" : "确认导入" }}
        </PdButton>
        <PdButton
          v-if="showMigrationConfirm"
          data-test="confirm-skill-migration"
          variant="primary"
          :disabled="!ownershipConfirmed"
          :loading="confirming"
          @click="$emit('confirmMigration', ownershipConfirmed)"
          >{{
            confirming ? "正在迁移" : confirmError ? "重试迁移" : "确认迁移"
          }}</PdButton
        >
      </div>
    </template>
  </PdDialog>
</template>
