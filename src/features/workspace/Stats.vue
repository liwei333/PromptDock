<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { Pencil } from "lucide-vue-next";
import { day, sources, summarize, type Usage, type UsageRow } from "./usage";
import { message } from "./model";
const props = defineProps<{ initial?: string; revision: number }>();
const emit = defineEmits<{ edit: [id: string] }>();
const span = ref(7),
  sort = ref("高频优先"),
  focus = ref(props.initial);
const history = ref<Usage>(),
  prompts = ref<UsageRow[]>([]),
  error = ref(""),
  today = ref(new Date());
let request = 0,
  timer: number;
async function load() {
  const n = ++request;
  try {
    const [h, p] = await invoke<[Usage, UsageRow[]]>("usage_report");
    if (n === request) {
      history.value = h;
      prompts.value = p;
      today.value = new Date();
      error.value = "";
    }
  } catch (e) {
    if (n === request) error.value = message(e);
  }
}
onMounted(() => {
  void load();
  timer = window.setInterval(() => {
    if (day() !== day(0, today.value)) void load();
  }, 30000);
});
watch(() => props.revision, load);
onBeforeUnmount(() => {
  request++;
  window.clearInterval(timer);
});
const report = computed(() =>
  history.value
    ? summarize(history.value, prompts.value, span.value, today.value)
    : undefined,
);
const ranks = computed(
  () =>
    report.value?.rows
      .filter((x) => sort.value !== "零使用" || (!x.incomplete && !x.count))
      .sort((a, b) =>
        sort.value === "最近复制"
          ? (b.last || 0) - (a.last || 0)
          : Number(a.incomplete && !a.count) -
              Number(b.incomplete && !b.count) ||
            (sort.value === "低频优先" ? 1 : -1) * (a.count - b.count),
      ) ?? [],
);
const row = computed(
  () => ranks.value.find((x) => x.id === focus.value) ?? ranks.value[0],
);
const stamp = (at: number) =>
  new Date(at).toLocaleString("zh-CN", { hour12: false });
const bars = computed(() =>
  Array.from({ length: span.value || 30 }, (_, i) => {
    const date = day(i + 1 - (span.value || 30), today.value);
    const count =
      row.value?.logs.filter((e) => e.copyDate === date).length ?? 0;
    return {
      date,
      count,
      unknown: row.value?.older && date <= (history.value?.localDate ?? ""),
    };
  }),
);
const max = computed(() => Math.max(1, ...bars.value.map((b) => b.count)));
const countLabel = (n: number, partial: boolean) =>
  partial && !n ? "明细不全" : (partial ? "至少 " : "") + n + " 次";
</script>
<template>
  <div class="cap between">
    <div>
      <h1>使用统计</h1>
      <span class="small" v-if="history"
        >仅成功复制的完整提示词 · 逐条明细始于
        {{ stamp(history.startedAt) }}</span
      >
    </div>
    <div class="switcher">
      <button
        v-for="d in [1, 7, 30, 0]"
        :key="d"
        :class="{ on: d === span }"
        @click="span = d"
      >
        {{ d === 1 ? "今天" : d ? "近 " + d + " 天" : "全部" }}
      </button>
    </div>
  </div>
  <p v-if="error" role="alert">
    {{ error }} <button class="btn" @click="load">重试</button>
  </p>
  <div v-if="report" class="box">
    <div class="master">
      <div style="padding: 20px">
        <span class="small">所选时段 · 已有每日汇总</span
        ><b class="statsCount">{{
          !report.daily.length &&
          report.rows.some((r) => r.incomplete || (!span && r.older))
            ? "—"
            : report.total
        }}</b>
        次　·　{{ prompts.length }}
        条提示词
        <details>
          <summary class="small">按日查看 · 含旧版汇总</summary>
          <div style="max-height: 120px; overflow: auto">
            <div
              v-for="[date, n] in [...report.daily].reverse()"
              :key="date"
              class="log"
            >
              <span>{{ date }}</span
              >{{ n }} 次
            </div>
            <p v-if="!report.daily.length">此时段无每日记录</p>
          </div>
        </details>
      </div>
      <div class="filters">
        <button
          v-for="s in ['高频优先', '低频优先', '最近复制', '零使用']"
          :key="s"
          :class="{ on: s === sort }"
          @click="
            sort = s;
            focus = undefined;
          "
        >
          {{ s }}
        </button>
      </div>
      <div class="scroller">
        <button
          v-for="(r, i) in ranks"
          :key="r.id"
          class="termRow"
          :class="{ active: r === row }"
          @click="focus = r.id"
        >
          <span class="small">{{ i + 1 }}</span
          ><span class="grow cut"
            >{{ r.title
            }}<small>{{
              r.last
                ? stamp(r.last)
                : r.incomplete || r.count
                  ? "缺少时间明细"
                  : "该时段未使用"
            }}</small></span
          ><b>{{ countLabel(r.count, r.incomplete) }}</b>
        </button>
      </div>
    </div>
    <div v-if="row" class="detail" :key="row.id">
      <div class="between">
        <h2 class="cut" :title="row.title">{{ row.title }}</h2>
        <button class="btn" @click="emit('edit', row.id)">
          <Pencil />优化模板
        </button>
      </div>
      <div style="margin-top: 20px">
        <b class="statsCount">{{ countLabel(row.count, row.incomplete) }}</b> ·
        <template v-if="row.logs.length"
          >已记录 {{ new Set(row.logs.map((e) => e.copyDate)).size }} 天 · </template
        >累计 {{ row.copyCount }} 次
      </div>
      <span v-if="row.older" class="small"
        >旧累计已保留。旧版每日汇总无法分到单条，趋势和来源仅含已知明细，缺失处用「—」标记。</span
      >
      <div class="spark">
        <div
          v-for="b in bars"
          :key="b.date"
          :title="b.date + ' · ' + countLabel(b.count, !!b.unknown)"
          :style="{ height: (b.count ? (82 * b.count) / max : 2) + 'px' }"
        >
          <span>{{ b.count || (b.unknown ? "—" : "") }}</span>
        </div>
      </div>
      <div class="between small" style="display: flex">
        <span>{{ bars[0].date }}</span
        >今天
      </div>
      <div class="subline useLine">
        <span v-for="(name, key) in sources" :key="key" class="role"
          >{{ name }}　{{
            row.logs.filter((e) => e.source === key).length ||
            (row.incomplete || (!span && row.older) ? "—" : 0)
          }}</span
        >
      </div>
      <h3>复制记录</h3>
      <div class="log" v-for="(e, i) in row.logs" :key="i">
        <span>{{ stamp(e.copiedAt) }}</span
        >{{ sources[e.source] }}
      </div>
      <p v-if="!row.logs.length">所选时段没有逐条明细。</p>
    </div>
    <div v-else class="empty">
      {{ sort === "零使用" ? "没有可确认的零使用提示词" : "暂无提示词" }}
    </div>
  </div>
</template>
