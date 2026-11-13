<script setup lang="ts">
import { FolderOpen } from "lucide-vue-next";
import { onActivated, ref } from "vue";

import PdButton from "@/components/ui/PdButton.vue";
import { skillHubApi, toSkillHubError } from "../api";
import type { CodexRegistry, SkillHubError } from "../types";

const registry = ref<CodexRegistry | null>(null);
const loading = ref(false);
const registering = ref(false);
const loadError = ref<SkillHubError | null>(null);
const registrationError = ref<SkillHubError | null>(null);
const feedback = ref("");

async function load(): Promise<void> {
  if (loading.value || registering.value) return;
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

async function register(): Promise<void> {
  if (
    !registry.value?.registrationSupported ||
    loading.value ||
    registering.value
  )
    return;
  registering.value = true;
  registrationError.value = null;
  feedback.value = "";
  try {
    const root = await skillHubApi.registerCodexRoot();
    if (!root) return;
    registry.value.roots = [
      root,
      ...registry.value.roots.filter((item) => item.agentId !== root.agentId),
    ];
    feedback.value = "已保存候选目录与验证证据。";
  } catch (reason) {
    registrationError.value = toSkillHubError(reason);
  } finally {
    registering.value = false;
  }
}

onActivated(load);
</script>

<template>
  <section class="agent-registry" aria-labelledby="agent-registry-title">
    <header>
      <div>
        <h2 id="agent-registry-title">Codex 候选 Skill 根目录</h2>
        <p>选择目录后，PromptDock 会验证目录可读性并保存登记。</p>
      </div>
      <PdButton
        v-if="registry?.registrationSupported"
        variant="primary"
        data-test="codex-register"
        :loading="registering"
        :disabled="loading"
        @click="register"
      >
        <template #leading><FolderOpen aria-hidden="true" /></template>
        {{ registering ? "正在登记" : "选择目录并登记" }}
      </PdButton>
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
        当前仅支持在 macOS 登记 Codex 候选目录。
      </p>
      <p v-if="registry.roots.length === 0 && !loading && !loadError">
        尚未登记 Codex 候选目录
      </p>
      <ul v-if="registry.roots.length">
        <li
          v-for="root in registry.roots"
          :key="root.agentId"
          data-test="codex-root"
        >
          <h3>Codex · 候选目录</h3>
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
p {
  margin: 0;
}
h2 {
  font-size: 16px;
}
h3 {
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
