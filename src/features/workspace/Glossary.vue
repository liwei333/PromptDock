<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Plus, Copy, Star } from "lucide-vue-next";
import PdDialog from "@/components/ui/PdDialog.vue";
import { lookup, readTerms, roles, topics, message, type Term } from "./model";
const props = defineProps<{ target?: string; picked: Term[] }>();
const emit = defineEmits<{
  insert: [term: Term];
  notice: [text: string, error?: boolean];
}>();
const terms = ref<Term[]>([]),
  q = ref(""),
  role = ref("全部"),
  id = ref(""),
  line = ref("");
const draft = ref<Term>(),
  draftPrevious = ref<Term>(),
  error = ref(""),
  busy = ref(false);
const fields = {
  name: "术语 *",
  en: "英文或缩写",
  keys: "场景 / 口语关键词",
  def: "通俗解释 *",
  diff: "区别与使用边界",
  line: "给 AI 的例句 *",
};
const rows = computed(() => lookup(terms.value, q.value, role.value));
const word = computed(
  () => rows.value.find((t) => t.id === id.value) ?? rows.value[0],
);
watch(
  [() => word.value?.id, () => word.value?.line],
  ([selected], [oldId, oldLine]) => {
    if (selected !== oldId || line.value === oldLine) {
      line.value =
        props.picked.find((x) => x.id === selected)?.line ??
        word.value?.line ??
        "";
    }
  },
);
let disposed = false;
let reading = false;
let revision = 0;
let refreshTimer: number;
let stopWindowFocus: (() => void) | undefined;
async function refresh(reportError = false) {
  if (disposed || reading || busy.value) return;
  reading = true;
  const request = revision;
  try {
    const next = await readTerms();
    if (!disposed && revision === request) terms.value = next;
  } catch (e) {
    if (!disposed && reportError) emit("notice", message(e), true);
  } finally {
    reading = false;
  }
}
function refreshOnReturn() {
  void refresh();
}
onMounted(() => {
  void refresh(true);
  window.addEventListener("focus", refreshOnReturn);
  document.addEventListener("visibilitychange", refreshOnReturn);
  refreshTimer = window.setInterval(refreshOnReturn, 1500);
  if ("__TAURI_INTERNALS__" in window) {
    void getCurrentWindow()
      .onFocusChanged(({ payload: focused }) => {
        if (focused) refreshOnReturn();
      })
      .then((unlisten) => {
        if (disposed) unlisten();
        else stopWindowFocus = unlisten;
      })
      .catch(() => {
        // DOM events and the interval still refresh the mounted glossary.
      });
  }
});
onBeforeUnmount(() => {
  disposed = true;
  window.removeEventListener("focus", refreshOnReturn);
  document.removeEventListener("visibilitychange", refreshOnReturn);
  window.clearInterval(refreshTimer);
  stopWindowFocus?.();
});
function edit(t?: Term) {
  error.value = "";
  draftPrevious.value = t && { ...t };
  draft.value = t
    ? { ...t }
    : {
        id: crypto.randomUUID(),
        name: q.value.trim(),
        role: roles.includes(role.value) ? role.value : roles[0],
        en: "",
        keys: "",
        def: "",
        diff: "",
        line: "",
        fav: false,
      };
}
async function save(t: Term) {
  if (busy.value) return;
  const next = { ...t, name: t.name.trim() };
  if (
    terms.value.some(
      (x) => x.id !== t.id && x.role === t.role && x.name === next.name,
    )
  ) {
    error.value = "此分类已有同名术语";
    return;
  }
  const editing = draft.value?.id === t.id;
  const previous = editing ? draftPrevious.value : word.value;
  busy.value = true;
  revision++;
  try {
    await invoke("save_term", { term: next, previous: previous ?? null });
    const idx = terms.value.findIndex((x) => x.id === t.id);
    if (idx < 0) terms.value.unshift(next);
    else terms.value[idx] = next;
    if (draft.value) {
      line.value = next.line;
      q.value = "";
      role.value = next.role;
      draft.value = undefined;
    }
    id.value = t.id;

    emit("notice", "已保存到本机");
  } catch (e) {
    if (draft.value) error.value = message(e);
    else emit("notice", message(e), true);
  } finally {
    busy.value = false;
  }
}
async function grab(text: string) {
  try {
    await writeText(text);
    emit("notice", "已复制到剪贴板");
  } catch {
    emit("notice", "无法写入系统剪贴板", true);
  }
}
</script>
<template>
  <div class="cap between">
    <div>
      <h1>专业术语库</h1>
      <span class="small"
        >用中文、英文或遇到的现象查找 · {{ terms.length }} 个术语</span
      >
    </div>
    <button class="btn primary" @click="edit()"><Plus />新增术语</button>
  </div>
  <div class="box">
    <div class="master">
      <div class="topSearch">
        <input
          type="search"
          v-model="q"
          aria-label="搜索术语"
          placeholder="搜术语或描述现象，如「两个人改」"
        />
      </div>
      <div class="filters">
        <button
          v-for="r in topics"
          :key="r"
          :class="{ on: r === role }"
          @click="role = r"
        >
          {{ r }}
        </button>
      </div>
      <div class="scroller">
        <button
          v-for="t in rows"
          :key="t.id"
          class="termRow"
          :class="{ active: t === word }"
          @click="id = t.id"
        >
          <span :class="['role', 'r' + roles.indexOf(t.role)]">{{
            t.role
          }}</span
          ><span class="grow cut"
            >{{ t.name }}<small class="cut">{{ t.en || t.def }}</small></span
          ><Star v-if="t.fav" fill="#e7a125" color="#e7a125" />
        </button>
      </div>
    </div>
    <div v-if="word" class="detail" :key="word.id">
      <div class="between">
        <div class="row grow">
          <span :class="['role', 'r' + roles.indexOf(word.role)]">{{
            word.role
          }}</span>
          <h1 class="cut" :title="word.name">{{ word.name }}</h1>
        </div>
        <button class="ghost" @click="edit(word)">编辑</button
        ><button class="btn" @click="save({ ...word, fav: !word.fav })">
          <Star :fill="word.fav ? '#e7a125' : 'none'" />{{
            word.fav ? "已收藏" : "收藏"
          }}
        </button>
      </div>
      <span class="small">{{ word.en }}</span>
      <h3>简单说</h3>
      <p>{{ word.def }}</p>
      <section
        v-if="word.keys.trim()"
        aria-labelledby="glossary-scenario-heading"
      >
        <h3 id="glossary-scenario-heading">使用场景</h3>
        <p>{{ word.keys.trim() }}</p>
      </section>
      <h3>怎么区分</h3>
      <p>{{ word.diff || "尚未填写" }}</p>
      <div class="subline">
        <h2>对 AI 这样说</h2>
        <textarea aria-label="本次例句" v-model="line" rows="4" />
        <div class="useLine">
          <button
            class="btn primary"
            :disabled="!target || !line.trim()"
            @click="emit('insert', { ...word, line: line.trim() })"
          >
            <Plus />{{
              picked.some((t) => t.id === word?.id)
                ? "更新到当前任务"
                : "加入当前任务"
            }}</button
          ><button class="btn" :disabled="!line.trim()" @click="grab(line)">
            <Copy />复制例句</button
          ><button class="btn" @click="grab(word.name)">复制词名</button>
        </div>
        <p class="small">
          {{
            target
              ? "当前任务 · " + target
              : "先在工作台选择提示词，即可加入本次成品。"
          }}
        </p>
        <button
          v-if="line !== word.line"
          class="link"
          :disabled="!line.trim()"
          @click="save({ ...word, line: line.trim() })"
        >
          保存例句到术语库
        </button>
      </div>
    </div>
    <div v-else class="empty">未找到匹配的术语，可换个说法或新增术语。</div>
  </div>
  <PdDialog
    v-if="draft"
    open
    :title="terms.some((t) => t.id === draft?.id) ? '编辑术语' : '新增术语'"
    @dismiss="draft = undefined"
  >
    <form class="pd-v2 word-form" @submit.prevent="save(draft)">
      <label
        >分类<select v-model="draft.role">
          <option v-for="r in roles" :key="r">{{ r }}</option>
        </select></label
      >
      <label v-for="(name, k) in fields" :key="k"
        >{{ name
        }}<textarea
          v-if="['line', 'def', 'diff'].includes(k)"
          v-model="draft[k]"
          maxlength="1800"
          rows="2" /><input
          v-else
          v-model="draft[k]"
          :maxlength="k === 'name' ? 80 : 500"
      /></label>
      <p role="alert">{{ error }}</p>
      <button class="btn primary" :disabled="busy">保存术语</button>
    </form></PdDialog
  >
</template>
