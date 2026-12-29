import { computed, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import {
  inspectTemplateVariables,
  renderTemplatePreview,
} from "@/composables/useTemplateVariables";
import type { Prompt } from "@/types/prompt";
import dictionary from "./terms.json";
export type Term = (typeof dictionary)[number];
export const roles = ["后端", "前端", "设计", "产品"];
export const topics = ["全部", ...roles, "收藏"];
export const labels = ["任务目标", "决策原则", "验收标准"];
export const message = (reason: unknown) =>
  String((reason as Error)?.message || reason);
export async function readTerms() {
  const overrides = await invoke<Term[]>("list_terms");
  return [
    ...new Map([...dictionary, ...overrides].map((t) => [t.id, t])).values(),
  ];
}
export function lookup(terms: Term[], query: string, role: string) {
  const clean = (s: string) => s.toLowerCase().replace(/[\s，。！？、]/g, "");
  const q = clean(query);
  return terms
    .filter(
      (t) => role === "全部" || t.role === role || (role === "收藏" && t.fav),
    )
    .map((t) => {
      const text = clean(
        [t.name, t.en, t.keys, t.def, t.diff, t.line, t.role].join(" "),
      );
      let score =
        clean(t.name) === q
          ? 200
          : clean(t.name).includes(q)
            ? 130
            : text.includes(q)
              ? 90
              : 0;
      if (!score && /[\u3400-\u9fff]/u.test(q))
        for (let i = 0; i < q.length - 1; i++)
          if (text.includes(q.slice(i, i + 2))) score++;
      return { t, score };
    })
    .filter((x) => x.score)
    .sort((a, b) => b.score - a.score)
    .map((x) => x.t);
}
export function appendRequirements(
  body: string,
  rules: string[] = [],
  terms: Term[] = [],
  parts: string[] = [],
) {
  const blocks = [body];
  parts.forEach((s, i) => {
    if (s.trim()) blocks.push(labels[i] + "\n" + s.trim());
  });
  if (rules.length)
    blocks.push("补充规则\n" + rules.map((s) => "• " + s).join("\n"));
  if (terms.length)
    blocks.push(
      "术语与具体要求\n" +
        terms.map((t) => "• " + t.name + " · " + t.line).join("\n"),
    );
  return blocks.join("\n\n");
}
export function useDraft(current: () => Prompt | undefined) {
  const values = ref<Record<string, string>>({});
  const parts = ref<string[]>([]),
    enabled = ref<boolean[]>([]),
    muted = ref<string[]>([]),
    picked = ref<Term[]>([]),
    plain = ref("");
  const names = computed(
    () => inspectTemplateVariables(current()?.body || "").variables,
  );
  function reset() {
    values.value = Object.fromEntries(names.value.map((name) => [name, ""]));
    plain.value = current()?.body ?? "";
    parts.value = labels.map(() => "");
    enabled.value = labels.map(() => false);
    muted.value = [];
    picked.value = [];
  }
  watch([() => current()?.id, () => current()?.body], reset, {
    immediate: true,
    flush: "sync",
  });
  const missing = computed(() =>
    names.value.filter((n) => !values.value[n]?.trim()),
  );
  const error = computed(() =>
    missing.value.length
      ? "请填写" + missing.value.join("、")
      : !plain.value.trim()
        ? "请填写本次正文"
        : "",
  );
  const base = computed(() =>
    names.value.length
      ? renderTemplatePreview(plain.value, values.value)
      : plain.value,
  );
  const text = computed(() =>
    appendRequirements(
      base.value,
      current()?.rules?.filter((r) => !muted.value.includes(r)),
      picked.value,
      parts.value.map((p, i) => (enabled.value[i] ? p : "")),
    ),
  );
  function include(term: Term) {
    const i = picked.value.findIndex((t) => t.id === term.id);
    if (i < 0) picked.value.push(term);
    else picked.value[i] = term;
  }
  function toggleRule(rule: string) {
    muted.value = muted.value.includes(rule)
      ? muted.value.filter((r) => r !== rule)
      : [...muted.value, rule];
  }
  return {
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
  };
}
