<script setup lang="ts">
import { computed, onMounted, ref } from "vue";

import PdButton from "@/components/ui/PdButton.vue";
import PdDialog from "@/components/ui/PdDialog.vue";
import {
  chooseSkillLibraryDirectory,
  skillHubApi,
  toSkillHubError,
} from "../api";
import type { SkillRelocationPlan, SkillRelocationStatus } from "../types";

defineProps<{ busy: boolean }>();
const emit = defineEmits<{ changed: [] }>();

const status = ref<SkillRelocationStatus>();
const preview = ref<SkillRelocationPlan>();
const open = ref(false);
const working = ref(false);
const error = ref("");
const pending = computed(() => status.value?.pending);
const plan = computed(() => pending.value ?? preview.value);

async function refreshStatus(): Promise<void> {
  status.value = await skillHubApi.relocationStatus();
}

async function start(): Promise<void> {
  if (working.value) return;
  working.value = true;
  error.value = "";
  preview.value = undefined;
  try {
    await refreshStatus();
    if (!status.value?.supported) return;
    if (pending.value) {
      open.value = true;
      return;
    }
    const parent = await chooseSkillLibraryDirectory("选择中央库的新上级目录");
    if (parent) {
      preview.value = await skillHubApi.previewRelocation(parent);
      open.value = true;
    }
  } catch (reason) {
    error.value = toSkillHubError(reason).message;
    open.value = true;
  } finally {
    working.value = false;
  }
}

async function apply(action: "resume" | "cancel"): Promise<void> {
  if (working.value || !plan.value) return;
  working.value = true;
  error.value = "";
  try {
    if (pending.value) {
      await skillHubApi.settleRelocation(pending.value.id, action);
    } else if (action === "resume") {
      await skillHubApi.confirmRelocation(
        plan.value.destinationParent,
        plan.value.planHash,
      );
    }
    preview.value = undefined;
    open.value = false;
    emit("changed");
  } catch (reason) {
    error.value = toSkillHubError(reason).message;
  } finally {
    try {
      await refreshStatus();
    } catch (reason) {
      error.value ||= toSkillHubError(reason).message;
      status.value = undefined;
      open.value = true;
    }
    working.value = false;
  }
}

onMounted(() => {
  void refreshStatus().catch(() => {
    // Opening the action retries status and shows an actionable error.
  });
});
</script>

<template>
  <PdButton
    v-if="status?.supported !== false"
    size="sm"
    data-test="skill-library-relocation"
    :disabled="busy || working"
    @click="start"
  >
    {{ pending ? "处理中央库迁移" : "移动中央库" }}
  </PdButton>
  <PdDialog
    :open="open"
    title="移动中央 Skill 库"
    :dismissible="!working"
    :close-on-outside="false"
    @dismiss="open = false"
  >
    <p v-if="error" role="alert">{{ error }}</p>
    <template v-if="plan">
      <p>
        原位置 <code>{{ plan.originalPath }}</code>
      </p>
      <p>
        新位置 <code>{{ plan.destinationPath }}</code>
      </p>
      <p v-if="pending?.rollbackRequested">已请求恢复到原位置。</p>
      <p v-else-if="pending">检测到未完成的迁移。可继续迁移或恢复到原位置。</p>
      <template v-else-if="plan.crossVolume">
        <p>
          跨卷预览 · {{ plan.crossVolume.fileCount }} 个文件、
          {{ plan.crossVolume.directoryCount }} 个子目录，
          {{ plan.crossVolume.totalBytes.toLocaleString() }} 字节。
        </p>
        <p>
          核验目标副本后切换中央库。原目录会保留在原位置的上级目录中，作为隐藏备份。
        </p>
      </template>
      <p v-else>整个目录将移至同一卷的新位置，索引、修订和快照会保留。</p>
    </template>
    <template #footer>
      <PdButton :disabled="working" @click="open = false">关闭</PdButton>
      <PdButton
        v-if="pending && !pending.rollbackRequested"
        :disabled="working"
        @click="apply('cancel')"
      >
        恢复原位置
      </PdButton>
      <PdButton
        v-if="plan"
        variant="primary"
        data-test="skill-relocation-confirm"
        :loading="working"
        @click="apply('resume')"
      >
        {{
          pending?.rollbackRequested
            ? "继续恢复"
            : pending
              ? "继续迁移"
              : "确认移动"
        }}
      </PdButton>
    </template>
  </PdDialog>
</template>

<style scoped>
code {
  overflow-wrap: anywhere;
}
</style>
