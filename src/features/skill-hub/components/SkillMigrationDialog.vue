<script setup lang="ts">
import { ref, watch } from "vue";
import PdButton from "@/components/ui/PdButton.vue";
import PdDialog from "@/components/ui/PdDialog.vue";
import type {
  SkillHubError,
  SkillMigrationAction,
  SkillMigrationSummary,
} from "../types";

const props = defineProps<{
  open: boolean;
  items: SkillMigrationSummary[];
  loading: boolean;
  working: boolean;
  error: SkillHubError | null;
}>();

const emit = defineEmits<{
  dismiss: [];
  reload: [];
  confirm: [id: string, action: SkillMigrationAction];
}>();

const pending = ref<{ id: string; action: SkillMigrationAction } | null>(null);
watch(
  () => [props.open, props.items] as const,
  () => {
    pending.value = null;
  },
);

const labels: Record<SkillMigrationSummary["state"], string> = {
  approved: "待完成中央入库",
  central_verified: "中央副本已验证",
  prepared: "待完成来源归档",
  archived: "原目录已归档",
  restoring: "待完成原目录恢复",
  restored: "原目录已恢复",
};
const actions: Record<SkillMigrationAction, string> = {
  resume: "继续迁移",
  restore: "恢复原目录",
  end: "结束迁移",
};

const consequences: Record<SkillMigrationAction, string> = {
  resume: "复核中央副本和来源后继续归档。",
  restore: "将归档的来源移回原路径，保留中央副本。",
  end: "结束这条迁移并释放来源占用，保留现有文件。",
};

function confirm(): void {
  if (!pending.value) return;
  const { id, action } = pending.value;
  pending.value = null;
  emit("confirm", id, action);
}
</script>

<template>
  <PdDialog
    :open="open"
    title="Skill 迁移记录"
    :dismissible="!working"
    :close-on-outside="false"
    @dismiss="$emit('dismiss')"
  >
    <p v-if="error" role="alert">{{ error.message }}</p>
    <p v-if="loading" role="status">正在读取迁移记录…</p>
    <p v-else-if="!items.length && !error">没有待处理或可恢复的迁移。</p>
    <ul v-else class="skill-migration-list">
      <li v-for="item in items" :key="item.id">
        <strong>{{ labels[item.state] ?? "状态待核对" }}</strong>
        <code>{{ item.sourcePath ?? item.id }}</code>
        <p v-if="item.archivePath">
          归档路径 <code>{{ item.archivePath }}</code>
        </p>
        <p
          v-if="
            !item.currentLibrary &&
            ['approved', 'central_verified', 'prepared'].includes(item.state)
          "
        >
          继续迁移前请切回原中央库。
        </p>
        <p v-if="pending?.id === item.id">{{ consequences[pending.action] }}</p>
        <div v-if="pending?.id === item.id" class="skill-migration-actions">
          <PdButton size="sm" :disabled="working" @click="pending = null"
            >返回</PdButton
          >
          <PdButton
            size="sm"
            variant="primary"
            data-test="confirm-manage-migration"
            :disabled="working"
            @click="confirm"
          >
            确认{{ actions[pending.action] }}
          </PdButton>
        </div>
        <div v-else class="skill-migration-actions">
          <PdButton
            v-if="
              item.currentLibrary &&
              ['approved', 'central_verified', 'prepared'].includes(item.state)
            "
            size="sm"
            :disabled="working"
            @click="pending = { id: item.id, action: 'resume' }"
            >继续迁移</PdButton
          >
          <PdButton
            v-if="['prepared', 'archived', 'restoring'].includes(item.state)"
            size="sm"
            :disabled="working"
            @click="pending = { id: item.id, action: 'restore' }"
            >恢复原目录</PdButton
          >
          <PdButton
            v-if="
              ['approved', 'central_verified', 'prepared', 'restored'].includes(
                item.state,
              )
            "
            size="sm"
            :disabled="working"
            @click="pending = { id: item.id, action: 'end' }"
            >结束迁移</PdButton
          >
        </div>
      </li>
    </ul>
    <template #footer>
      <PdButton :disabled="working || loading" @click="$emit('reload')"
        >刷新</PdButton
      >
      <PdButton :disabled="working" @click="$emit('dismiss')">关闭</PdButton>
    </template>
  </PdDialog>
</template>
