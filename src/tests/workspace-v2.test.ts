import { beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { usePromptStore } from "@/stores/promptStore";
import Workspace from "@/features/workspace/Workspace.vue";
import Glossary from "@/features/workspace/Glossary.vue";
import Stats from "@/features/workspace/Stats.vue";
import StickyWindow from "@/windows/StickyWindow.vue";
import { lookup, readTerms } from "@/features/workspace/model";
import terms from "@/features/workspace/terms.json";
import { summarize, type Usage } from "@/features/workspace/usage";
import type { Prompt } from "@/types/prompt";
const { invoke, writeText } = vi.hoisted(() => ({
  invoke: vi.fn(),
  writeText: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText }));
const sample: Prompt = {
  id: "a",
  title: "接口测试",
  body: "核对 {{接口}} 与 {{接口}}",
  description: "",
  tags: [],
  categoryId: "c",
  categoryName: "开发",
  createdAt: 1,
  updatedAt: 1,
  lastCopiedAt: null,
  copyCount: 0,
  pinOrder: null,
  isPinned: false,
  isFavorite: false,
  rules: ["列出依据"],
};
beforeEach(() => {
  vi.resetAllMocks();
  setActivePinia(createPinia());
  const store = usePromptStore();
  store.prompts = [{ ...sample }];
  store.categories = [
    {
      id: "c",
      name: "开发",
      color: "",
      icon: "",
      sortOrder: 0,
      createdAt: 1,
      updatedAt: 1,
      promptCount: 1,
    },
  ];
  invoke.mockImplementation(async (cmd) => {
    if (cmd === "record_successful_copy")
      return { copyCount: 2, lastCopiedAt: 2 };
    if (cmd === "list_terms") return [];
    throw Error(cmd);
  });
});
it("ships 60 separate unstarred terms, matching Chinese, English and colloquial queries", () => {
  expect(terms).toHaveLength(60);
  expect(new Set(terms.map((x) => x.id)).size).toBe(60);
  expect(terms.some((x) => x.fav)).toBe(false);
  expect(new Set(terms.map((x) => x.role)).size).toBe(4);
  expect(
    lookup(terms, "两个人改", "后端")
      .slice(0, 2)
      .map((t) => t.name),
  ).toEqual(["乐观锁", "并发冲突"]);
  expect(lookup(terms, "optimistic locking", "全部")[0].name).toBe("乐观锁");
  expect(lookup(terms, "微服务", "全部")[0].name).toBe("微服务");
});
it("finds UI design terms from English, symptoms, and colloquial feedback", () => {
  const designTerms = lookup(terms, "", "设计");
  expect(designTerms).toHaveLength(36);
  for (const [query, match] of [
    ["明明居中却看着偏", "光学对齐"],
    ["文字贴边", "内边距"],
    ["窗口一窄就挤", "响应式断点"],
    ["Tab看不出选到哪", "键盘焦点"],
    ["加载后页面跳一下", "布局偏移"],
    ["Tabular Numerals", "等宽数字"],
  ]) {
    expect(lookup(terms, query, "设计")[0]?.name, query).toBe(match);
  }
});
it("keeps a saved example and favorite for a pre-existing design term", async () => {
  const saved = {
    ...terms.find((term) => term.id === "builtin-16")!,
    line: "我的视觉层级例句",
    fav: true,
  };
  invoke.mockResolvedValueOnce([saved]);
  const catalog = await readTerms();
  expect(catalog).toHaveLength(60);
  expect(lookup(catalog, "视觉层级", "收藏")).toEqual([saved]);
  expect(lookup(catalog, "内边距", "设计")[0]?.id).toBe(
    "builtin-design-padding",
  );
});
it("shows saved scenarios as plain text and hides the section when empty", async () => {
  const conflict = terms.find((term) => term.name === "并发冲突")!;
  const saved = {
    ...conflict,
    keys: "多人同时提交同一订单\n<em>共享库存</em>",
  };
  const empty = {
    ...conflict,
    id: "no-scenario",
    name: "暂无场景词",
    keys: "  ",
  };
  invoke.mockResolvedValueOnce([saved, empty]);
  const page = mount(Glossary, { props: { picked: [] } });
  const scenario = '[aria-labelledby="glossary-scenario-heading"]';
  try {
    await flushPromises();
    const search = page.get('input[type="search"]');
    await search.setValue("并发冲突");
    expect(page.get(".detail h1").text()).toBe(conflict.name);
    expect(page.findAll(".detail h3").map((heading) => heading.text())).toEqual(
      ["简单说", "使用场景", "怎么区分"],
    );
    expect(page.get(scenario).get("p").element.textContent).toBe(saved.keys);
    expect(page.find(scenario).find("em").exists()).toBe(false);
    await search.setValue(empty.name);
    expect(page.get(".detail h1").text()).toBe(empty.name);
    expect(page.find(scenario).exists()).toBe(false);
  } finally {
    page.unmount();
  }
});
it("sees CLI changes on return to an open glossary and preserves in-progress text", async () => {
  const item = {
    ...terms[0],
    id: "cli-term",
    role: "设计",
    name: "跨窗口刷新",
    line: "CLI 写入的例句",
  };
  let externalTerms: (typeof item)[] = [];
  invoke.mockImplementation(async (command) => {
    if (command === "list_terms") return externalTerms;
    throw Error(command);
  });
  const page = mount(Glossary, { props: { picked: [] } });
  try {
    await flushPromises();
    await page.get('input[type="search"]').setValue(item.name);
    expect(
      page.findAll(".termRow").some((row) => row.text().includes(item.name)),
    ).toBe(false);
    externalTerms = [item];
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(page.get(".detail h1").text()).toBe(item.name);
    const line = page.get<HTMLTextAreaElement>('[aria-label="本次例句"]');
    expect(line.element.value).toBe(item.line);

    externalTerms = [{ ...item, line: "CLI 二次修改" }];
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(line.element.value).toBe("CLI 二次修改");

    await line.setValue("本次临时例句");
    externalTerms = [{ ...item, line: "CLI 三次修改" }];
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(line.element.value).toBe("本次临时例句");
  } finally {
    page.unmount();
  }
});
it("assembles the visible text once, inserts and removes an edited term, and counts only complete copies", async () => {
  const w = mount(Workspace);
  expect(w.get(".actions .primary").attributes("disabled")).toBeDefined();
  expect(w.findAll("#fields input")).toHaveLength(1);
  await w.get("#fields input").setValue("{{原样}}<b>");
  await w.get(".req .toggle").trigger("click");
  await w.get(".req textarea").setValue("检查版本号");
  await w.get("#doors button").trigger("click");
  await flushPromises();
  await w.get(".topSearch input").setValue("乐观锁");
  await w.get(".detail textarea").setValue("保留本地输入");
  const actions = w.findAll(".detail .useLine button");
  await actions[1].trigger("click");
  await actions[2].trigger("click");
  expect(writeText.mock.calls.map((x) => x[0])).toEqual([
    "保留本地输入",
    "乐观锁",
  ]);
  expect(invoke.mock.calls.map((x) => x[0])).toEqual(["list_terms"]);
  await actions[0].trigger("click");
  const expected =
    "核对 {{原样}}<b> 与 {{原样}}<b>\n\n任务目标\n检查版本号\n\n补充规则\n• 列出依据\n\n术语与具体要求\n• 乐观锁 · 保留本地输入";
  expect(w.get("#paper").element.textContent).toBe(expected);
  expect(w.find("#paper b").exists()).toBe(false);
  for (let i = 0; i < 2; i++) {
    await w.get(".actions .primary").trigger("click");
    await flushPromises();
  }
  expect(writeText.mock.calls.slice(2)).toEqual([[expected], [expected]]);
  expect(invoke.mock.calls.slice(1)).toEqual(
    Array(2).fill(["record_successful_copy", { id: "a", source: "main" }]),
  );
  await w.get("#picked button").trigger("click");
  expect(w.get("#paper").text()).not.toContain("乐观锁");
  expect(usePromptStore().prompts[0].body).toBe(sample.body);
  w.unmount();
});
it("loads every sticky page, appends pins, reorders across position five and finds a term in the native note component", async () => {
  const items = Array.from({ length: 205 }, (_, i) => ({
    ...sample,
    id: String(i),
    title: "模板" + i,
    isPinned: i < 12,
    pinOrder: i < 12 ? i + 1 : null,
  }));
  let pins = items.slice(0, 12);
  invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "list_sticky_prompts") return [...pins];
    if (cmd === "list_prompts")
      return {
        items: items.slice(args.query.offset, args.query.offset + 200),
        total: items.length,
      };
    if (cmd === "set_pinned") {
      const item = items[Number(args.id)];
      item.isPinned = args.value;
      pins.push(item);
      return item;
    }
    if (cmd === "reorder_sticky_prompts") {
      pins = args.orderedIds.map((id: string) => items[Number(id)]);
      return pins;
    }
    if (cmd === "list_terms") return [];
    if (cmd === "record_successful_copy")
      return { copyCount: 1, lastCopiedAt: 1 };
    throw Error(cmd);
  });
  const w = mount(StickyWindow);
  await flushPromises();
  expect(w.findAll(".mrow")).toHaveLength(12);
  await w.get(".sticky-footer button").trigger("click");
  await w.findAll('[title="上移"]')[5].trigger("click");
  await flushPromises();
  expect(pins[4].id).toBe("5");
  await w.findAll(".sticky-titlebar>button")[1].trigger("click");
  await flushPromises();
  expect(w.findAll(".mrow")).toHaveLength(205);
  await w.get(".mfind input").setValue("模板204");
  await w.get('[title="加入常用"]').trigger("click");
  await flushPromises();
  expect(pins[pins.length - 1]?.id).toBe("204");
  await w.get(".mname").trigger("click");
  await w.get(".mread input").setValue("提交");
  await w.findAll(".mfoot button")[0].trigger("click");
  await flushPromises();
  await w.get(".mfind input").setValue("微服务");
  await w.get(".mname").trigger("click");
  await w.get(".go").trigger("click");
  expect(w.get(".mread").text()).toContain("微服务");
  await w.get(".go").trigger("click");
  await flushPromises();
  expect(writeText).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledWith("record_successful_copy", {
    id: "204",
    source: "sticky",
  });
  w.unmount();
});
it("does not infer zero from incomplete legacy history or sum daily and per-prompt counters", () => {
  const now = new Date(2026, 0, 8, 10);
  const h: Usage = {
    startedAt: +now,
    localDate: "2026-01-08",
    daily: [
      ["2026-01-01", 13],
      ["2026-01-02", 4],
      ["2026-01-08", 2],
    ],
    events: [
      { promptId: "a", copyDate: "2026-01-08", copiedAt: +now, source: "main" },
    ],
  };
  const rows = [
    { ...sample, copyCount: 5 },
    { ...sample, id: "b", copyCount: 7 },
    { ...sample, id: "c" },
  ];
  const week = summarize(h, rows, 7, now);
  expect(week.total).toBe(6);
  expect(week.rows.map((r) => [r.count, r.incomplete])).toEqual([
    [1, true],
    [0, true],
    [0, false],
  ]);
  expect(summarize(h, rows, 1, now).total).toBe(2);
  expect(summarize(h, rows, 30, now).total).toBe(19);
  expect(summarize(h, rows, 0, now).rows.map((r) => r.count)).toEqual([
    5, 7, 0,
  ]);
});
it("filters true zero-use rows and jumps to the selected stable ID", async () => {
  invoke.mockResolvedValueOnce([
    { startedAt: 1, localDate: "1970-01-01", daily: [], events: [] },
    [
      { ...sample, copyCount: 4 },
      { ...sample, id: "never", title: "未使用" },
    ],
  ]);
  const w = mount(Stats, { props: { revision: 0 } });
  await flushPromises();
  await w.findAll(".switcher button")[3].trigger("click");
  await w.findAll(".filters button")[3].trigger("click");
  expect(w.findAll(".termRow")).toHaveLength(1);
  await w.get(".detail button").trigger("click");
  expect(w.emitted("edit")).toEqual([["never"]]);
  w.unmount();
});
