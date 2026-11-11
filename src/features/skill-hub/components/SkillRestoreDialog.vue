<script setup lang="ts">
import { computed } from "vue";

import PdButton from "@/components/ui/PdButton.vue";
import PdDialog from "@/components/ui/PdDialog.vue";
import type { SkillHubError, SkillRestorePreview } from "../types";

const props = defineProps<{
  name: string;
  revisionId: string;
  action: "preview" | "resume" | "rollback";
  plan: SkillRestorePreview | null;
  loading: boolean;
  running: boolean;
  done: boolean;
  error: SkillHubError | null;
}>();

defineEmits<{ dismiss: []; confirm: [] }>();

const groups = computed(() => [
  { label: "新增", files: props.plan?.added ?? [] },
  { label: "修改", files: props.plan?.modified ?? [] },
  { label: "移除", files: props.plan?.removed ?? [] },
]);

const actionLabel = computed(
  () =>
    ({
      preview: "确认恢复",
      resume: "确认继续恢复",
      rollback: "确认回滚",
    })[props.action],
);
</script>

<template>
  <PdDialog
    :open="true"
    :title="action === 'preview' ? '恢复 Skill 快照' : actionLabel"
    :description="`${name} · 目标修订 ${revisionId.slice(0, 12)}`"
    class="skill-restore-dialog"
    :dismissible="!running"
    :close-on-outside="false"
    @dismiss="$emit('dismiss')"
  >
    <p v-if="done" role="status">
      {{ action === "rollback" ? "已结束恢复" : "已恢复快照" }}
      <span v-if="action === 'rollback'"
        >如果中央文件有外部修改，可手工扫描更新索引。</span
      >
    </p>
    <p v-else-if="loading" role="status">正在核对当前文件与快照…</p>
    <template v-else>
      <p v-if="error" role="alert">{{ error.message }}</p>
      <template v-if="plan">
        <p>确认后会先保存当前版本快照，再恢复所选版本。</p>
        <section v-for="group in groups" :key="group.label">
          <h3>{{ group.label }}（{{ group.files.length }}）</h3>
          <ul v-if="group.files.length">
            <li v-for="file in group.files" :key="file">
              <code>{{ file }}</code>
            </li>
          </ul>
        </section>
      </template>
      <p v-else-if="action === 'resume'">
        将重新校验已确认的快照和目录。校验通过后继续恢复。
      </p>
      <p v-else-if="action === 'rollback'">
        如目录已经交换，校验通过后会换回恢复前的版本。目录仍在原位时，将保留当前文件。
      </p>
    </template>
    <template #footer>
      <PdButton
        data-test="close-skill-restore"
        :disabled="running"
        @click="$emit('dismiss')"
      >
        {{ done ? "完成" : "取消" }}
      </PdButton>
      <PdButton
        v-if="
          !done &&
          !loading &&
          error?.code !== 'BASE_STALE' &&
          (plan || action !== 'preview')
        "
        data-test="confirm-skill-restore"
        variant="primary"
        :loading="running"
        @click="$emit('confirm')"
        >{{ actionLabel }}</PdButton
      >
    </template>
  </PdDialog>
</template>
