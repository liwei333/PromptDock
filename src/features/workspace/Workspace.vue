<script setup lang="ts">
import { computed, ref, watch, nextTick } from "vue";
import { invoke } from "@tauri-apps/api/core";
import {
  ArrowLeft,
  BookOpen,
  Braces,
  ChartColumn,
  Check,
  ChevronRight,
  Columns2,
  Command,
  Copy,
  FileText,
  Folder,
  Library,
  MessageSquarePlus,
  Pencil,
  Pin,
  Plus,
  RotateCcw,
  Search,
  Star,
  StickyNote,
  Target,
  Scale,
  X,
} from "lucide-vue-next";
import { inspectTemplateVariables } from "@/composables/useTemplateVariables";
import { usePromptStore } from "@/stores/promptStore";
import { copyPromptText } from "@/services/clipboard";
import type { Prompt } from "@/types/prompt";
import PdDialog from "@/components/ui/PdDialog.vue";
import Glossary from "./Glossary.vue";
import Stats from "./Stats.vue";
import {
  appendRequirements,
  labels,
  message,
  useDraft,
  type Term,
} from "./model";
const emit = defineEmits<{
  library: [];
  quick: [];
  sticky: [];
  edit: [p: Prompt | null];
  favorite: [p: Prompt];
  pin: [p: Prompt];
  notice: [text: string, error?: boolean];
  blocking: [active: boolean];
}>();
const mod = /Mac/.test(navigator.platform) ? "⌘" : "Ctrl+";
const store = usePromptStore();
const view = ref<"home" | "terms" | "stats">("home"),
  query = ref(""),
  filter = ref("全部"),
  id = ref(""),
  revision = ref(0);
const current = computed(
  () => store.prompts.find((p) => p.id === id.value) ?? store.prompts[0],
);
const {
  values,
  parts,
  enabled,
  muted,
  picked,
  plain,
  names,
  reset,
  error,
  base,
  text,
  include,
  toggleRule,
  missing,
} = useDraft(() => current.value);
const dialog = ref(""),
  rule = ref(""),
  rules = ref<string[]>([]),
  busy = ref(false),
  saving = ref(false),
  paper = ref<HTMLElement>();
const search = ref<HTMLInputElement>();
const hints = [
  "希望这次解决什么问题？",
  "信息不完整时，依据什么判断？",
  "怎样才能核实结果？",
];
const pieces = computed(() => {
  if (!names.value.length) return [{ text: plain.value, kind: "" }];
  const chunks: { text: string; kind: string }[] = [];
  let pos = 0;
  for (const m of plain.value.matchAll(/\{\{\s*([^{}]+?)\s*\}\}/gu)) {
    const value = values.value[m[1].trim()];
    chunks.push(
      { text: plain.value.slice(pos, m.index), kind: "" },
      {
        text: value?.trim() ? value : m[0],
        kind: value?.trim() ? "value" : "missing",
      },
    );
    pos = m.index + m[0].length;
  }
  chunks.push({ text: plain.value.slice(pos), kind: "" });
  return chunks;
});
const groups = computed(() => {
  const needle = query.value.trim().toLowerCase();
  const data = store.prompts.filter(
    (p) =>
      (filter.value === "全部" ||
        (filter.value === "收藏" ? p.isFavorite : p.lastCopiedAt != null)) &&
      [p.title, p.body, p.categoryName, p.description, ...p.tags].some((x) =>
        x.toLowerCase().includes(needle),
      ),
  );
  if (filter.value === "最近")
    return [
      {
        name: "最近复制",
        items: data.sort(
          (a, b) => Number(b.lastCopiedAt) - Number(a.lastCopiedAt),
        ),
      },
    ];
  return store.categories
    .map((c) => ({
      name: c.name,
      items: data.filter((p) => p.categoryId === c.id),
    }))
    .filter((g) => g.items.length);
});
watch(
  () => store.prompts,
  () => revision.value++,
);
watch(dialog, (d) => emit("blocking", !!d));
watch(
  () => current.value?.id,
  () => {
    id.value = current.value?.id ?? "";
    if (paper.value) paper.value.scrollTop = 0;
    dialog.value = "";
  },
);
function select(p: Prompt) {
  id.value = p.id;
  view.value = "home";
}
function stats() {
  view.value = "stats";
}
function insert(t: Term) {
  include(t);
  view.value = "home";
  void nextTick(() => {
    if (paper.value) paper.value.scrollTop = paper.value.scrollHeight;
  });
  emit("notice", "已加入本次成品 · " + t.name);
}
function optimize(key: string) {
  const p = store.prompts.find((x) => x.id === key);
  if (p) {
    select(p);
    emit("edit", p);
  }
}
async function copy(p?: Prompt) {
  if (!p || busy.value) return;
  if (
    current.value !== p &&
    inspectTemplateVariables(p.body).variables.length
  ) {
    select(p);
    return;
  }
  if (p === current.value && error.value) {
    emit("notice", error.value, true);
    return;
  }
  busy.value = true;
  try {
    const result = await copyPromptText({
      id: p.id,
      text:
        p === current.value ? text.value : appendRequirements(p.body, p.rules),
    });
    if (result.status === "copied")
      emit(
        "notice",
        "已复制「" + p.title + "」 · 累计 " + result.stats.copyCount + " 次",
      );
    else emit("notice", "已复制，统计更新失败", true);
  } catch (e) {
    emit("notice", message(e), true);
  } finally {
    busy.value = false;
  }
}
async function library() {
  try {
    rules.value = await invoke<string[]>("list_rules");
    dialog.value = "引用规则";
  } catch (e) {
    emit("notice", message(e), true);
  }
}
async function saveRule(value: string, active = true) {
  const p = current.value;
  if (!p || saving.value || !value.trim()) return;
  if (active && p.rules?.includes(value.trim())) {
    emit("notice", "此任务已包含该规则", true);
    return;
  }
  saving.value = true;
  try {
    await invoke("set_rule", { id: p.id, rule: value.trim(), enabled: active });
    await store.load();
    muted.value = muted.value.filter((x) => x !== value.trim());
    dialog.value = "";
    rule.value = "";
    emit(
      "notice",
      active ? "已保存，下次打开此任务时自动带上" : "已移出任务，仍可引用",
    );
  } catch (e) {
    emit("notice", message(e), true);
  } finally {
    saving.value = false;
  }
}
function shortcut() {
  if (!dialog.value && view.value === "home") void copy(current.value);
}
defineExpose({
  current,
  select,
  stats,
  shortcut,
  focus: () => search.value?.focus(),
});
</script>
<template>
  <div class="pd-v2">
    <div class="app" v-show="view === 'home'">
      <aside>
        <div class="brand">
          <img src="/promptdock.svg" alt="" /><strong class="grow"
            >PromptDock</strong
          ><button
            class="btn"
            id="new"
            aria-label="新建提示词"
            @click="emit('edit', null)"
          >
            <Plus />
          </button>
        </div>
        <div id="doors">
          <button class="btn" @click="view = 'terms'"><BookOpen />术语库</button
          ><button class="btn" @click="stats"><ChartColumn />使用统计</button>
        </div>
        <div class="search">
          <Search /><input
            ref="search"
            type="search"
            v-model="query"
            placeholder="搜索任务或提示词"
            aria-label="搜索任务或提示词"
          /><kbd>{{ mod }} F</kbd>
        </div>
        <div class="tabs">
          <button
            v-for="f in ['全部', '收藏', '最近']"
            :key="f"
            :aria-pressed="filter === f"
            @click="filter = f"
          >
            {{ f }}
          </button>
        </div>
        <nav id="library" class="scroll grow">
          <div v-for="(g, i) in groups" :key="g.name">
            <div class="group">
              {{ g.name }} <span>{{ g.items.length }}</span>
            </div>
            <div
              v-for="p in g.items"
              :key="p.id"
              class="item"
              :class="{ active: current === p }"
            >
              <button class="pick" :title="p.title" @click="select(p)">
                <span
                  :class="[
                    'glyph',
                    ['blue', 'green', 'orange', 'rose', 'cyan'][i % 5],
                  ]"
                  ><Braces
                    v-if="
                      inspectTemplateVariables(p.body).variables.length
                    " /><FileText v-else /></span
                ><span class="cut">{{ p.title }}</span
                ><span class="times">{{ p.copyCount }} 次</span>
              </button>
              <button
                class="icon"
                :aria-label="'复制或填写 ' + p.title"
                :disabled="busy"
                @click="copy(p)"
              >
                <Copy />
              </button>
            </div>
          </div>
          <div v-if="!groups.length" class="empty">
            {{
              store.loading ? "正在读取…" : store.error || "没有匹配的提示词"
            }}
          </div>
        </nav>
        <div class="sidefoot">
          <button class="btn" id="palette" @click="emit('quick')">
            <Command />快捷面板<kbd>{{ mod }} K</kbd>
          </button>
          <button class="note" style="width: 100%" @click="emit('library')">
            <Library />提示词库 · 分类 · 备份 · Skill Hub
          </button>
        </div>
      </aside>
      <main v-if="current">
        <header class="row">
          <div id="folder" class="row">
            <Folder />{{ current.categoryName }}<ChevronRight />
          </div>
          <h1 class="cut" :title="current.title">{{ current.title }}</h1>
          <button
            class="icon star"
            :class="{ on: current.isFavorite }"
            aria-label="收藏提示词"
            :aria-pressed="current.isFavorite"
            @click="emit('favorite', current)"
          >
            <Star />
          </button>
          <button
            class="icon"
            :title="current.isPinned ? '移出常用' : '加入便签常用'"
            :aria-pressed="current.isPinned"
            @click="emit('pin', current)"
          >
            <Pin :fill="current.isPinned ? 'currentColor' : 'none'" />
          </button>
          <div class="grow"></div>
          <button class="btn" @click="view = 'terms'"><BookOpen />用术语</button
          ><button id="notebtn" class="btn" @click="emit('sticky')">
            <StickyNote />便签</button
          ><button class="btn" @click="emit('edit', current)">
            <Pencil />编辑模板
          </button>
        </header>
        <div id="panes">
          <section class="settings scroll" :key="current.id">
            <div class="fieldhead">
              <h2>{{ names.length ? "本次变量" : "本次正文" }}</h2>
              <button class="ghost" @click="reset"><RotateCcw />重置</button>
            </div>
            <div id="fields">
              <label v-for="name in names" :key="name"
                ><span>{{ name }}</span
                ><input
                  autocomplete="off"
                  v-model="values[name]"
                  :placeholder="'填写' + name"
                  :aria-invalid="missing.includes(name)" /></label
              ><textarea
                v-if="!names.length"
                id="plainText"
                rows="5"
                v-model="plain"
                aria-label="本次正文"
              />
            </div>
            <div id="picked">
              <div v-for="(t, i) in picked" :key="t.id">
                <div class="between">
                  <b>{{ t.name }}</b
                  ><button class="ghost" @click="picked.splice(i, 1)">
                    移除
                  </button>
                </div>
                <p class="small">{{ t.line }}</p>
              </div>
            </div>
            <div class="requirements">
              <div class="fieldhead">
                <h2>任务要求<span class="editHint">仅用于本次</span></h2>
                <button
                  class="link"
                  @click="enabled = enabled.map(() => !enabled.every(Boolean))"
                >
                  {{ enabled.every(Boolean) ? "全部关闭" : "全部开启" }}
                </button>
              </div>
              <div
                v-for="(l, i) in labels"
                :key="l"
                class="req"
                :class="[{ off: !enabled[i] }, ['blue', 'orange', 'green'][i]]"
              >
                <div class="row">
                  <component :is="[Target, Scale, Check][i]" />
                  <h3 class="grow">{{ l }}</h3>
                  <button
                    class="toggle"
                    role="switch"
                    :aria-label="l"
                    :aria-checked="enabled[i]"
                    @click="enabled[i] = !enabled[i]"
                  />
                </div>
                <textarea
                  v-if="enabled[i]"
                  :aria-label="l"
                  rows="3"
                  :placeholder="hints[i]"
                  v-model="parts[i]"
                />
              </div>
            </div>
            <div id="extras">
              <div class="between">
                <h2>补充规则</h2>
                <button class="link" @click="library"><Plus />引用规则</button>
              </div>
              <div class="row rule" v-for="r in current.rules" :key="r">
                <button
                  class="toggle"
                  role="switch"
                  :aria-label="r"
                  :aria-checked="!muted.includes(r)"
                  @click="toggleRule(r)"
                /><span class="grow">{{ r }}</span
                ><button
                  class="icon"
                  title="从此任务移除"
                  @click="
                    rule = r;
                    dialog = '移除规则';
                  "
                >
                  <X />
                </button>
              </div>
              <p v-if="!current.rules?.length" class="small">
                记下纠正，下次打开这个任务时自动带上。
              </p>
            </div>
          </section>
          <section class="preview">
            <div class="fieldhead">
              <div class="row">
                <h2>成品预览</h2>
                <span class="live">实时更新</span>
              </div>
              <button class="ghost" @click="dialog = '对比原稿'">
                <Columns2 />对比原稿
              </button>
            </div>
            <div id="sheet">
              <div id="paper" ref="paper" class="scroll" tabindex="0">
                <template v-for="(piece, i) in pieces" :key="i"
                  ><mark v-if="piece.kind" :class="piece.kind">{{
                    piece.text
                  }}</mark
                  ><template v-else>{{ piece.text }}</template></template
                ><span class="addition">{{ text.slice(base.length) }}</span>
              </div>
              <div class="foot">
                <span>{{ Array.from(text).length }} 字符</span
                ><span class="row"><FileText />纯文本</span>
              </div>
            </div>
            <p id="warning" role="alert">{{ error }}</p>
            <div class="actions">
              <button
                class="btn"
                @click="
                  rule = '';
                  dialog = '记下纠正';
                "
              >
                <MessageSquarePlus />记下纠正</button
              ><button
                class="btn primary"
                :disabled="busy || !!error"
                @click="copy(current)"
              >
                <Copy />复制提示词<kbd>{{ mod }} ↵</kbd>
              </button>
            </div>
          </section>
        </div>
      </main>
      <div v-else class="welcome">
        <Library />
        <h1>
          {{
            store.error ||
            (store.loading ? "正在打开提示词库…" : "从第一条提示词开始")
          }}
        </h1>
        <p>在本机保存模板，填写变量，预览并复制成品。</p>
        <div class="useLine">
          <button class="btn primary" @click="emit('edit', null)">
            新建提示词</button
          ><button class="btn" @click="emit('library')">管理与导入</button
          ><button class="btn" @click="emit('sticky')">便签</button>
        </div>
      </div>
    </div>
    <div v-if="view !== 'home'" id="studio">
      <div class="toolbar">
        <button class="btn" @click="view = 'home'"><ArrowLeft />工作台</button>
        <div class="switcher">
          <button :class="{ on: view === 'terms' }" @click="view = 'terms'">
            <BookOpen />术语库</button
          ><button :class="{ on: view === 'stats' }" @click="stats">
            <ChartColumn />使用统计
          </button>
        </div>
        <button class="btn" @click="emit('sticky')"><StickyNote />便签</button>
      </div>
      <div id="studioBody">
        <Glossary
          v-if="view === 'terms'"
          :target="current?.title"
          :picked="picked"
          @insert="insert"
          @notice="(s, e) => emit('notice', s, e)"
        /><Stats
          v-else
          :initial="current?.id"
          :revision="revision"
          @edit="optimize"
        />
      </div>
    </div>
    <PdDialog
      v-if="dialog && current"
      open
      :title="dialog"
      @dismiss="dialog = ''"
    >
      <div class="pd-v2 word-form">
        <template v-if="dialog === '对比原稿'"
          ><h3>原始模板</h3>
          <div class="sample">{{ current.body }}</div>
          <h3>本次成品</h3>
          <div class="diff">
            <template v-for="(piece, i) in pieces" :key="i"
              ><mark v-if="piece.kind" :class="piece.kind">{{
                piece.text
              }}</mark
              ><template v-else>{{ piece.text }}</template></template
            ><ins v-if="base !== text">{{
              text.slice(base.length).trim()
            }}</ins>
          </div></template
        >
        <template v-else-if="dialog === '引用规则'"
          ><p v-if="!rules.length">
            暂无规则。通过「记下纠正」保存第一条规则。
          </p>
          <button
            v-for="r in rules"
            :key="r"
            class="choice"
            :disabled="saving || current.rules?.includes(r)"
            @click="saveRule(r)"
          >
            {{ r }}
          </button></template
        >
        <template v-else-if="dialog === '移除规则'"
          ><div class="sample">{{ rule }}</div>
          <p>从此任务移除后，仍可在规则库引用。</p>
          <button class="btn" :disabled="saving" @click="saveRule(rule, false)">
            确认移除
          </button></template
        >
        <template v-else
          ><label
            >下次要遵守的规则<textarea
              rows="4"
              v-model="rule"
              maxlength="800"
              placeholder="例如，每个结论都要附上对应的原文或记录。"
            />
          </label>
          <h3>保存到「{{ current.title }}」</h3>
          <div class="diff">
            {{ text.slice(-100)
            }}<ins v-if="rule.trim()">＋ {{ rule.trim() }}</ins>
          </div>
          <button
            class="btn primary"
            :disabled="
              saving || !rule.trim() || current.rules?.includes(rule.trim())
            "
            @click="saveRule(rule)"
          >
            保存并应用
          </button></template
        >
      </div></PdDialog
    >
  </div>
</template>
