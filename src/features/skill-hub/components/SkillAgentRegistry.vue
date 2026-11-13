<script setup lang="ts">
import { FolderOpen } from "lucide-vue-next";
import { computed, onActivated, ref } from "vue";

import PdButton from "@/components/ui/PdButton.vue";
import { skillHubApi, toSkillHubError } from "../api";
import type { CodexRegistry, SkillHubError } from "../types";

const registry = ref<CodexRegistry | null>(null);
const loading = ref(false);
const pending = ref<"root" | "workspace" | "association" | null>(null);
const selectedRoots = ref<Record<string, string>>({});

const globalRoots = computed(
  () =>
    registry.value?.roots.filter((root) => root.workspaceId === "global") ?? [],
);
const loadError = ref<SkillHubError | null>(null);
const registrationError = ref<SkillHubError | null>(null);
const feedback = ref("");

async function load(): Promise<void> {
  if (loading.value || pending.value) return;
  await refresh();
}

async function refresh(): Promise<void> {
  loading.value = true;
  loadError.value = null;
  try {
    registry.value = await skillHubApi.listCodexRoots();
  } catch (reason) {
    loadError.value = toSkillHubError(reason);
  } finally {
    loading.value = false;
  }
}

async function save(
  action: NonNullable<typeof pending.value>,
  operation: () => Promise<string | undefined>,
): Promise<void> {
  if (!registry.value?.registrationSupported || loading.value || pending.value)
    return;
  pending.value = action;
  registrationError.value = null;
  feedback.value = "";
  try {
    feedback.value = (await operation()) ?? "";
  } catch (reason) {
    registrationError.value = toSkillHubError(reason);
  } finally {
    pending.value = null;
  }
}

function registerRoot(): Promise<void> {
  return save("root", async () => {
    if (!(await skillHubApi.registerCodexRoot())) return;
    await refresh();
    return "已保存候选目录与验证证据。";
  });
}

function registerWorkspace(): Promise<void> {
  return save("workspace", async () => {
    if (!(await skillHubApi.registerCodexWorkspace())) return;
    await refresh();
    return "已登记项目工作区。";
  });
}

function associate(workspaceId: string): Promise<void> {
  return save("association", async () => {
    const rootId = selectedRoots.value[workspaceId];
    if (!rootId) return;
    await skillHubApi.associateCodexRoot(workspaceId, rootId);
    await refresh();
    return "已保存候选目录归属。";
  });
}

onActivated(load);
</script>

<template>
  <section class="agent-registry" aria-labelledby="agent-registry-title">
    <header>
      <div>
        <h2 id="agent-registry-title">Codex 工作区与候选目录</h2>
        <p>登记全局候选目录后，可将其关联到项目工作区。</p>
      </div>
      <div v-if="registry?.registrationSupported" class="registry-actions">
        <PdButton
          data-test="codex-workspace-register"
          :loading="pending === 'workspace'"
          :disabled="loading || pending !== null"
          @click="registerWorkspace"
        >
          <template #leading><FolderOpen aria-hidden="true" /></template>
          登记项目工作区
        </PdButton>
        <PdButton
          variant="primary"
          data-test="codex-register"
          :loading="pending === 'root'"
          :disabled="loading || pending !== null"
          @click="registerRoot"
        >
          <template #leading><FolderOpen aria-hidden="true" /></template>
          登记全局候选目录
        </PdButton>
      </div>
    </header>

    <div v-if="loadError" class="skill-banner danger">
      <span role="alert">{{ loadError.code }} · {{ loadError.message }}</span>
      <PdButton size="sm" @click="load">重试读取</PdButton>
    </div>
    <div v-if="registrationError" class="skill-banner danger" role="alert">
      {{ registrationError.code }} · {{ registrationError.message }}
    </div>
    <p v-if="feedback" role="status">{{ feedback }}</p>
    <p v-if="loading" role="status">正在读取登记记录…</p>

    <template v-if="registry">
      <p v-if="!registry.registrationSupported">
        当前仅支持在 macOS 登记 Codex 候选目录和项目工作区。
      </p>
      <section
        v-for="workspace in registry.workspaces"
        :key="workspace.id"
        class="workspace"
        :aria-labelledby="`codex-workspace-${workspace.id}`"
        data-test="codex-workspace"
      >
        <h3 :id="`codex-workspace-${workspace.id}`">
          {{ workspace.canonicalPath ? "项目工作区" : "全局工作区" }}
        </h3>
        <p v-if="workspace.canonicalPath" class="agent-root-path">
          {{ workspace.canonicalPath }}
        </p>
        <p v-if="workspace.identity">项目目录身份 {{ workspace.identity }}</p>

        <div
          v-if="
            workspace.canonicalPath &&
            registry.registrationSupported &&
            globalRoots.length
          "
          class="registry-actions"
        >
          <label :for="`codex-root-${workspace.id}`">已登记的候选目录</label>
          <select
            :id="`codex-root-${workspace.id}`"
            v-model="selectedRoots[workspace.id]"
            :disabled="loading || pending !== null"
          >
            <option disabled value="">选择候选目录</option>
            <option v-for="root in globalRoots" :key="root.id" :value="root.id">
              {{ root.canonicalPath }}
            </option>
          </select>
          <PdButton
            size="sm"
            data-test="codex-associate"
            :disabled="
              loading || pending !== null || !selectedRoots[workspace.id]
            "
            @click="associate(workspace.id)"
          >
            关联到此项目
          </PdButton>
        </div>

        <p
          v-if="
            !registry.roots.some((root) => root.workspaceId === workspace.id)
          "
        >
          {{
            workspace.canonicalPath
              ? "尚未关联候选目录"
              : "尚未登记 Codex 候选目录"
          }}
        </p>
        <ul v-else>
          <li
            v-for="root in registry.roots.filter(
              (item) => item.workspaceId === workspace.id,
            )"
            :key="root.id"
            data-test="codex-root"
          >
            <h4>Codex · 候选目录</h4>
            <p class="agent-root-path">{{ root.canonicalPath }}</p>
            <dl>
              <div>
                <dt>验证证据</dt>
                <dd>登记时目录可读</dd>
              </div>
              <div>
                <dt>目录身份</dt>
                <dd>{{ root.rootIdentity }}</dd>
              </div>
              <div>
                <dt>验证时间</dt>
                <dd>{{ new Date(root.verifiedAt).toLocaleString() }}</dd>
              </div>
              <div>
                <dt>适配器版本</dt>
                <dd>{{ root.adapterVersion }}</dd>
              </div>
              <div>
                <dt>安装</dt>
                <dd>未知</dd>
              </div>
              <div>
                <dt>版本</dt>
                <dd>未知</dd>
              </div>
              <div>
                <dt>实际加载</dt>
                <dd>未知</dd>
              </div>
              <div>
                <dt>部署能力</dt>
                <dd>未知</dd>
              </div>
            </dl>
          </li>
        </ul>
      </section>
    </template>
  </section>
</template>

<style scoped>
.agent-registry {
  padding: 20px;
  min-height: 0;
  overflow: auto;
}
header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 12px;
  margin-bottom: 16px;
}
h2,
h3,
h4,
p {
  margin: 0;
}
h2 {
  font-size: 16px;
}
h3,
h4 {
  font-size: 13px;
}
p,
dl {
  font-size: 12px;
  color: var(--pd-text-secondary);
}
p {
  margin-top: 6px;
}
.workspace {
  padding-block: 14px;
  border-top: 1px solid var(--pd-border);
}
.registry-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.workspace .registry-actions {
  margin-top: 10px;
  font-size: 12px;
}
select {
  min-width: 0;
  max-width: min(100%, 480px);
  height: var(--pd-control-sm);
  color: var(--pd-text);
  background: var(--pd-surface-elevated);
  border: 1px solid var(--pd-border);
  border-radius: var(--pd-radius-sm);
}
ul {
  display: grid;
  gap: 10px;
  padding: 0;
  list-style: none;
}
li {
  padding: 14px;
  border: 1px solid var(--pd-border);
  border-radius: var(--pd-radius-sm);
  background: var(--pd-surface-elevated);
}
.agent-root-path {
  color: var(--pd-text);
  overflow-wrap: anywhere;
  user-select: text;
}
dl {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 20px;
  margin-bottom: 0;
}
dl > div {
  display: flex;
  gap: 6px;
}
dd {
  margin: 0;
  color: var(--pd-text);
}
</style>
