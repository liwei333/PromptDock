<script setup lang="ts">
import { listen } from "@tauri-apps/api/event";
import {
  Check,
  Copy,
  Expand,
  GripVertical,
  Minus,
  PanelTopOpen,
  Braces,
  ArrowUp,
  ArrowDown,
  X,
  Star,
  Search,
  Shrink,
} from "lucide-vue-next";
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";

import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
  readTerms,
  lookup,
  topics,
  useDraft,
  appendRequirements,
  message,
  type Term,
} from "@/features/workspace/model";
import { promptApi, windowApi } from "@/api/commands";

import PdIconButton from "@/components/ui/PdIconButton.vue";
import PdSwitch from "@/components/ui/PdSwitch.vue";
import { inspectTemplateVariables } from "@/composables/useTemplateVariables";
import { copyPromptText } from "@/services/clipboard";
import type { Prompt } from "@/types/prompt";
import type { MainIntent, StickyDensity } from "@/types/runtime";

type FeedbackTone = "success" | "warning" | "error";
type StatusModel = {
  text: string;
  tone: FeedbackTone | null;
  role: "alert" | "status";
  live: "assertive" | "polite";
};

const prompts = ref<Prompt[]>([]);
const alwaysOnTop = ref(true);
const density = ref<StickyDensity>("comfortable");
const feedback = ref<{
  id: string;
  text: string;
  tone: FeedbackTone;
} | null>(null);
const loading = ref(true);
const switchingMode = ref(false);
const densityBusy = ref(false);
const alwaysOnTopBusy = ref(false);
const settingsLoading = ref(false);
const settingsReady = ref(false);
const settingsError = ref("");
const windowError = ref("");
const copyingId = ref<string | null>(null);
const hideBusy = ref(false);
let stopTarget: (() => void) | undefined, stopTerms: (() => void) | undefined;
let stopListening: (() => void) | null = null;
let feedbackTimer: number | null = null;
let copyRequest = 0;
let loadRequest = 0;
let settingsRequest = 0;
let settingsRevision = 0;
let alwaysOnTopRequest = 0;
let densityRequest = 0;
let mainModeRequest = 0;
let hideRequest = 0;
let disposed = false;
const tab = ref("常用"),
  q = ref(""),
  sorting = ref(false),
  role = ref("全部");
const all = ref<Prompt[]>([]),
  words = ref<Term[]>([]),
  term = ref<Term>(),
  line = ref("");
const taskId = ref(""),
  detail = ref(false),
  changing = ref(false);
const list = ref<HTMLElement>();
const task = computed(
  () =>
    prompts.value.find((p) => p.id === taskId.value) ??
    all.value.find((p) => p.id === taskId.value),
);
const { values, names, text, error, include, picked, reset } = useDraft(
  () => task.value,
);
const common = computed(() => tab.value === "常用" && !q.value.trim());
const dictionary = computed(() => tab.value === "术语");
const terms = computed(() => lookup(words.value, q.value, role.value));
const rows = computed(() =>
  common.value
    ? prompts.value
    : all.value.filter((p) =>
        [p.title, p.body, p.categoryName, p.description, ...p.tags]
          .join(" ")
          .toLowerCase()
          .includes(q.value.trim().toLowerCase()),
      ),
);
const offsets = new Map<string, number>();
const listKey = computed(() =>
  JSON.stringify([tab.value, q.value, role.value]),
);
watch(
  list,
  (el) => {
    if (el) el.scrollTop = offsets.get(listKey.value) ?? 0;
  },
  { flush: "post" },
);
let allRequest = 0;
async function loadAll() {
  const seq = ++allRequest;
  try {
    const items: Prompt[] = [];
    for (;;) {
      const page = await promptApi.list({ limit: 200, offset: items.length });
      if (disposed || seq !== allRequest) return;
      items.push(...page.items);
      if (!page.items.length || items.length >= page.total) break;
    }
    all.value = items;
  } catch {
    if (!disposed && seq === allRequest)
      windowError.value = "无法读取全部提示词";
  }
}
let termsRequest = 0;
async function loadTerms() {
  const request = ++termsRequest;
  try {
    const latest = await readTerms();
    if (disposed || request !== termsRequest) return;
    words.value = latest;
    const selected = term.value;
    const changed = selected && latest.find((item) => item.id === selected.id);
    if (selected && changed) {
      if (line.value === selected.line) line.value = changed.line;
      term.value = changed;
    }
  } catch (e) {
    if (!disposed && request === termsRequest) windowError.value = message(e);
  }
}
function refreshVisibleTerms() {
  if (dictionary.value && document.visibilityState === "visible") {
    void loadTerms();
  }
}
function switchTo(t: string) {
  tab.value = t;
  q.value = "";
  sorting.value = false;
  term.value = undefined;
  detail.value = false;
  if (list.value) list.value.scrollTop = 0;
  if (t === "术语") void loadTerms();
  if (t === "全部") void loadAll();
}
watch(q, () => {
  sorting.value = false;
  if (q.value && !dictionary.value && !all.value.length) void loadAll();
  if (list.value) list.value.scrollTop = 0;
});
function openTask(p: Prompt) {
  taskId.value = p.id;
  detail.value = true;
  term.value = undefined;
}
async function changePin(p: Prompt, delta = 0) {
  if (changing.value) return;
  changing.value = true;
  windowError.value = "";
  try {
    if (delta) {
      const ids = prompts.value.map((x) => x.id),
        i = ids.indexOf(p.id),
        j = i + delta;
      if (i < 0 || j < 0 || j >= ids.length) return;
      [ids[i], ids[j]] = [ids[j], ids[i]];
      prompts.value = await promptApi.reorderSticky(ids);
      await nextTick();
      list.value?.children[j]?.scrollIntoView?.({ block: "nearest" });
    } else {
      await promptApi.setPinned(p.id, !p.isPinned);
      await load();
      if (!common.value) await loadAll();
      if (!prompts.value.length) sorting.value = false;
      showFeedback(++copyRequest, {
        id: "",
        text: p.isPinned ? "已移出常用，原文保留" : "已追加到常用",
        tone: "success",
      });
    }
  } catch (e) {
    windowError.value = message(e);
  } finally {
    changing.value = false;
  }
}
async function grab(value: string) {
  windowError.value = "";
  try {
    await writeText(value);
    showFeedback(++copyRequest, { id: "", text: "已复制", tone: "success" });
  } catch {
    windowError.value = "无法写入系统剪贴板";
  }
}
function addTerm() {
  if (!term.value || !line.value.trim() || !task.value) return;
  include({ ...term.value, line: line.value.trim() });
  openTask(task.value);
}
const statusModel = computed<StatusModel>(() => {
  if (windowError.value) {
    return {
      text: windowError.value,
      tone: "error",
      role: "alert",
      live: "assertive",
    };
  }
  if (feedback.value) {
    const tone = feedback.value.tone;
    return {
      text: feedback.value.text,
      tone,
      role: tone === "error" ? "alert" : "status",
      live: tone === "error" ? "assertive" : "polite",
    };
  }
  if (settingsError.value) {
    return {
      text: settingsError.value,
      tone: "error",
      role: "alert",
      live: "assertive",
    };
  }
  return { text: "", tone: null, role: "status", live: "polite" };
});
const densityToggleLabel = computed(() =>
  density.value === "comfortable" ? "切换到精简模式" : "切换到舒适模式",
);

function identity(prompt: Prompt): string {
  return `${prompt.id}\u0000${prompt.body}\u0000${prompt.updatedAt}`;
}

function isCurrentCopy(request: number, promptIdentity: string): boolean {
  return (
    !disposed &&
    request === copyRequest &&
    [...prompts.value, ...all.value.filter((p) => !p.isPinned)].some(
      (prompt) => identity(prompt) === promptIdentity,
    )
  );
}

function clearFeedbackTimer(): void {
  if (feedbackTimer !== null) {
    window.clearTimeout(feedbackTimer);
    feedbackTimer = null;
  }
}

function showFeedback(
  request: number,
  value: { id: string; text: string; tone: FeedbackTone },
): void {
  clearFeedbackTimer();
  feedback.value = value;
  feedbackTimer = window.setTimeout(() => {
    if (!disposed && request === copyRequest) feedback.value = null;
    feedbackTimer = null;
  }, 1600);
}

async function load(): Promise<void> {
  const request = ++loadRequest;
  loading.value = true;
  windowError.value = "";
  try {
    const nextPrompts = await promptApi.listSticky();
    if (disposed || request !== loadRequest) return;
    prompts.value = nextPrompts;
    if (all.value.length || (!common.value && !dictionary.value))
      void loadAll();
    if (dictionary.value) void loadTerms();
  } catch {
    if (!disposed && request === loadRequest) {
      windowError.value = "无法加载便签提示词";
    }
  } finally {
    if (!disposed && request === loadRequest) loading.value = false;
  }
}

async function activate(prompt: Prompt): Promise<void> {
  if (copyingId.value) return;
  windowError.value = "";
  clearFeedbackTimer();
  feedback.value = null;
  const draft = task.value?.id === prompt.id;
  if ((promptHasVariables(prompt) && !detail.value) || (draft && error.value)) {
    openTask(prompt);
    return;
  }
  const output = draft
    ? text.value
    : appendRequirements(prompt.body, prompt.rules);
  const request = ++copyRequest;
  const promptIdentity = identity(prompt);
  copyingId.value = prompt.id;
  try {
    const result = await copyPromptText({
      id: prompt.id,
      text: output,
      source: "sticky",
    });
    if (!isCurrentCopy(request, promptIdentity)) return;
    if (detail.value) {
      detail.value = false;
      taskId.value = "";
      reset();
    }
    showFeedback(request, {
      id: prompt.id,
      text:
        result.status === "copied-with-stats-error"
          ? "已复制，统计更新失败"
          : "已复制",
      tone: result.status === "copied-with-stats-error" ? "warning" : "success",
    });
  } catch (reason) {
    if (isCurrentCopy(request, promptIdentity)) {
      showFeedback(request, {
        id: prompt.id,
        text: reason instanceof Error ? reason.message : "复制失败",
        tone: "error",
      });
    }
  } finally {
    if (!disposed && request === copyRequest) copyingId.value = null;
  }
}

function promptActionLabel(prompt: Prompt): string {
  if (copyingId.value === prompt.id) return "正在复制";
  if (feedback.value?.id === prompt.id) return feedback.value.text;
  const template = inspectTemplateVariables(prompt.body);
  if (template.error) return "复制";
  return template.variables.length ? "填写变量" : "复制";
}

function promptHasVariables(prompt: Prompt): boolean {
  const template = inspectTemplateVariables(prompt.body);
  return !template.error && template.variables.length > 0;
}

function promptAccessibleLabel(prompt: Prompt): string {
  return `${promptActionLabel(prompt)}「${prompt.title}」`;
}

async function toggleAlwaysOnTop(next: boolean): Promise<void> {
  if (!settingsReady.value || settingsLoading.value || alwaysOnTopBusy.value)
    return;
  const request = ++alwaysOnTopRequest;
  settingsRevision += 1;
  alwaysOnTopBusy.value = true;
  windowError.value = "";
  try {
    const settings = await windowApi.setStickySettings({ alwaysOnTop: next });
    if (!disposed && request === alwaysOnTopRequest) {
      alwaysOnTop.value = settings.alwaysOnTop;
    }
  } catch {
    if (!disposed && request === alwaysOnTopRequest) {
      windowError.value = "无法更新始终置顶设置";
    }
  } finally {
    if (!disposed && request === alwaysOnTopRequest) {
      alwaysOnTopBusy.value = false;
    }
  }
}

async function toggleDensity(): Promise<void> {
  if (!settingsReady.value || settingsLoading.value || densityBusy.value)
    return;
  const next: StickyDensity =
    density.value === "comfortable" ? "compact" : "comfortable";
  const request = ++densityRequest;
  settingsRevision += 1;
  densityBusy.value = true;
  windowError.value = "";
  try {
    const settings = await windowApi.setStickySettings({ density: next });
    if (!disposed && request === densityRequest) {
      density.value = settings.density ?? next;
    }
  } catch {
    if (!disposed && request === densityRequest) {
      windowError.value = "无法调整便签尺寸";
    }
  } finally {
    if (!disposed && request === densityRequest) densityBusy.value = false;
  }
}

async function enterMainMode(intent?: MainIntent): Promise<void> {
  if (switchingMode.value) return;
  const request = ++mainModeRequest;
  switchingMode.value = true;
  windowError.value = "";
  try {
    await windowApi.enterMainMode(intent);
  } catch {
    if (!disposed && request === mainModeRequest) {
      windowError.value =
        intent === "manage-sticky" ? "无法打开置顶排序" : "无法切换到完整模式";
    }
  } finally {
    if (!disposed && request === mainModeRequest) switchingMode.value = false;
  }
}

async function hideSticky(): Promise<void> {
  if (hideBusy.value) return;
  const request = ++hideRequest;
  hideBusy.value = true;
  windowError.value = "";
  try {
    await windowApi.hideSticky();
  } catch {
    if (!disposed && request === hideRequest) {
      windowError.value = "无法收起便签";
    }
  } finally {
    if (!disposed && request === hideRequest) hideBusy.value = false;
  }
}

async function initializeSettings(): Promise<void> {
  const request = ++settingsRequest;
  const revision = settingsRevision;
  settingsLoading.value = true;
  try {
    const settings = await windowApi.getStickySettings();
    if (
      !disposed &&
      request === settingsRequest &&
      revision === settingsRevision
    ) {
      alwaysOnTop.value = settings.alwaysOnTop;
      density.value = settings.density ?? "comfortable";
      settingsError.value = "";
      settingsReady.value = true;
    }
  } catch {
    if (!disposed && request === settingsRequest) {
      settingsError.value = "无法读取便签设置";
    }
  } finally {
    if (!disposed && request === settingsRequest) settingsLoading.value = false;
  }
}

async function startPromptsListener(): Promise<void> {
  try {
    const unlisten = await listen("prompts-changed", () => void load());
    if (disposed) unlisten();
    else stopListening = unlisten;
  } catch {
    if (!disposed) windowError.value = "无法监听便签更新";
  }
}

onMounted(() => {
  window.addEventListener("focus", refreshVisibleTerms);
  document.addEventListener("visibilitychange", refreshVisibleTerms);
  if ("__TAURI_INTERNALS__" in window) {
    void startPromptsListener();
    void initializeSettings();
    void listen<string>("sticky-target", ({ payload }) => {
      if (taskId.value !== payload) {
        detail.value = false;
        taskId.value = payload;
      }
      if (!task.value) void loadAll();
    })
      .then((fn) => {
        if (disposed) fn();
        else stopTarget = fn;
      })
      .catch(() => {
        windowError.value = "无法接收当前任务";
      });
    void listen("terms-changed", () => {
      if (dictionary.value) void loadTerms();
    })
      .then((fn) => {
        if (disposed) fn();
        else stopTerms = fn;
      })
      .catch(() => {
        windowError.value = "无法监听术语变更";
      });
  }
  void load();
});
onBeforeUnmount(() => {
  disposed = true;
  window.removeEventListener("focus", refreshVisibleTerms);
  document.removeEventListener("visibilitychange", refreshVisibleTerms);
  copyRequest += 1;
  loadRequest += 1;
  settingsRequest += 1;
  settingsRevision += 1;
  alwaysOnTopRequest += 1;
  densityRequest += 1;
  mainModeRequest += 1;
  hideRequest += 1;
  clearFeedbackTimer();
  stopListening?.();
  stopTarget?.();
  stopTerms?.();
});
</script>

<template>
  <main id="mini" class="sticky-window" :class="density">
    <header class="sticky-titlebar" data-tauri-drag-region="deep">
      <strong class="sticky-brand">PromptDock</strong>
      <button
        v-for="t in ['常用', '全部', '术语']"
        :key="t"
        :class="{ on: tab === t }"
        @click="switchTo(t)"
      >
        {{ t }}
      </button>
      <div class="sticky-window-actions">
        <PdIconButton
          data-test="sticky-density-toggle"
          :label="densityToggleLabel"
          :icon="density === 'comfortable' ? Shrink : Expand"
          :disabled="!settingsReady || settingsLoading || densityBusy"
          :aria-busy="densityBusy ? 'true' : undefined"
          @click="toggleDensity"
        />
        <PdIconButton
          data-test="enter-main-mode"
          label="切换到完整模式"
          :icon="PanelTopOpen"
          :disabled="switchingMode"
          @click="enterMainMode()"
        />
        <PdIconButton
          label="收起便签"
          :icon="Minus"
          :disabled="hideBusy"
          @click="hideSticky"
        />
      </div>
    </header>

    <template v-if="term">
      <div class="mread">
        <button @click="term = undefined">← 返回</button>
        <strong>{{ term.name }}</strong> · {{ term.role }} {{ term.en }}
        <p>{{ term.def }}</p>
        <p>{{ term.diff }}</p>
        <h3>对 AI 这样说</h3>
        <textarea rows="3" v-model="line" aria-label="本次例句" />
        <p>
          {{
            task
              ? "当前任务 · " + task.title
              : "先点提示词标题，再选择「加术语」。"
          }}
        </p>
      </div>
      <div class="mfoot">
        <button @click="grab(term.name)">复制词名</button
        ><button :disabled="!line.trim()" @click="grab(line)">复制例句</button
        ><button class="go" :disabled="!task || !line.trim()" @click="addTerm">
          加入当前任务
        </button>
      </div>
    </template>
    <template v-else-if="detail && task">
      <div class="mread">
        <button
          @click="
            reset();
            detail = false;
            taskId = '';
          "
        >
          ← 取消</button
        ><strong>{{ task.title }}</strong>
        <label v-for="name in names" :key="name"
          >{{ name
          }}<input
            v-model="values[name]"
            :placeholder="'填写' + name"
            autocomplete="off"
        /></label>
        <button
          v-for="(t, i) in picked"
          :key="t.id"
          @click="picked.splice(i, 1)"
        >
          移除 {{ t.name }}
        </button>
        <p>{{ text }}</p>
      </div>
      <div class="mfoot">
        <span>{{
          error
            ? "请补充必填项"
            : text.length + " 字 · " + task.copyCount + " 次"
        }}</span
        ><button @click="switchTo('术语')">加术语</button
        ><button
          class="go"
          :disabled="!!error || !!copyingId"
          @click="activate(task)"
        >
          复制成品
        </button>
      </div>
    </template>
    <template v-else>
      <div class="mfind">
        <Search /><input
          type="search"
          :placeholder="dictionary ? '搜术语或描述现象' : '搜索全部提示词'"
          v-model="q"
          @keydown.enter="
            !$event.isComposing && list?.querySelector('button')?.click()
          "
        /><select v-if="dictionary" v-model="role" aria-label="术语分类">
          <option v-for="r in topics" :key="r">{{ r }}</option>
        </select>
      </div>
      <section
        ref="list"
        @scroll="offsets.set(listKey, list?.scrollTop ?? 0)"
        class="mlist"
        :aria-busy="loading"
      >
        <template v-if="dictionary">
          <div v-for="(t, i) in terms" :key="t.id" class="mrow">
            <span class="n">{{ i + 1 }}</span
            ><button
              class="mname"
              @click="
                term = t;
                line = t.line;
              "
            >
              {{ t.name }}</button
            ><small>{{ t.role }}</small
            ><button title="复制词名" @click="grab(t.name)"><Copy /></button>
          </div>
          <p v-if="!terms.length">没有匹配的术语</p>
        </template>
        <template v-else>
          <div class="mrow" v-for="(p, i) in rows" :key="p.id">
            <span class="n">{{ i + 1 }}</span>
            <button class="mname" :title="p.title" @click="openTask(p)">
              <span class="sticky-row-title">{{ p.title }}</span
              ><span
                v-if="density === 'comfortable'"
                class="sticky-description"
                >{{ p.description || p.body }}</span
              >
            </button>
            <template v-if="sorting">
              <button
                title="移出常用"
                :disabled="changing"
                @click="changePin(p)"
              >
                <X /></button
              ><button
                title="上移"
                :disabled="i === 0 || changing"
                @click="changePin(p, -1)"
              >
                <ArrowUp /></button
              ><button
                title="下移"
                :disabled="i === rows.length - 1 || changing"
                @click="changePin(p, 1)"
              >
                <ArrowDown />
              </button>
            </template>
            <template v-else
              ><small>{{ p.copyCount }} 次</small>
              <button
                v-if="!common"
                :title="p.isPinned ? '移出常用' : '加入常用'"
                :disabled="changing"
                @click="changePin(p)"
              >
                <Star :fill="p.isPinned ? '#c49926' : 'none'" />
              </button>
              <button
                data-test="sticky-slot"
                :class="{
                  copied: feedback?.id === p.id && feedback.tone !== 'error',
                  warning: feedback?.id === p.id && feedback.tone === 'warning',
                }"
                :aria-label="promptAccessibleLabel(p)"
                :title="promptActionLabel(p)"
                :disabled="!!copyingId"
                @click="activate(p)"
              >
                <Check
                  v-if="feedback?.id === p.id && feedback.tone !== 'error'"
                /><Braces v-else-if="promptHasVariables(p)" /><Copy
                  v-else
                /></button
            ></template>
          </div>
          <div
            v-if="!loading && !rows.length"
            style="text-align: center; margin: 24px auto"
          >
            {{ common ? "还没有常用提示词" : "没有匹配结果" }}<br /><button
              v-if="common"
              @click="switchTo('全部')"
            >
              到「全部」点 ☆ 添加
            </button>
          </div>
        </template>
      </section>
      <footer class="mfoot sticky-footer">
        <span>{{
          dictionary
            ? terms.length + " 个术语"
            : common
              ? "常用 " + rows.length + " 条"
              : rows.length + " 条提示词"
        }}</span>
        <button v-if="common && rows.length" @click="sorting = !sorting">
          {{ sorting ? "完成" : "管理" }}
        </button>
        <button
          v-if="common"
          data-test="sort-in-main"
          :disabled="switchingMode"
          @click="enterMainMode('manage-sticky')"
        >
          <GripVertical />排序
        </button>
        <button @click="enterMainMode('usage')">统计</button>
        <div class="sticky-top-toggle">
          <PdSwitch
            :model-value="alwaysOnTop"
            :disabled="!settingsReady || settingsLoading || alwaysOnTopBusy"
            label="切换始终置顶"
            @update:model-value="toggleAlwaysOnTop"
          /><span>始终置顶</span>
        </div>
      </footer>
    </template>
    <div
      class="sticky-window-status"
      :class="{
        error: statusModel.tone === 'error',
        warning: statusModel.tone === 'warning',
      }"
      :role="statusModel.role"
      :aria-live="statusModel.live"
    >
      {{ statusModel.text }}
    </div>
  </main>
</template>
