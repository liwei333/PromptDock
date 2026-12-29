export const sources = { main: "工作台", sticky: "便签", quick: "快捷面板" };
export type UsageEvent = {
  promptId: string;
  copyDate: string;
  copiedAt: number;
  source: keyof typeof sources;
};
export type Usage = {
  startedAt: number;
  localDate: string;
  daily: [string, number][];
  events: UsageEvent[];
};
export type UsageRow = {
  id: string;
  title: string;
  copyCount: number;
  lastCopiedAt: number | null;
};
export function day(offset = 0, now = new Date()) {
  const d = new Date(now);
  d.setDate(d.getDate() + offset);
  return [
    d.getFullYear(),
    String(d.getMonth() + 1).padStart(2, "0"),
    String(d.getDate()).padStart(2, "0"),
  ].join("-");
}
export function summarize(
  h: Usage,
  prompts: UsageRow[],
  days: number,
  today = new Date(),
) {
  const from = days ? day(1 - days, today) : "",
    end = day(0, today);
  const inside = (key: string) => !days || (key >= from && key <= end);
  const matched = new Map<string, UsageEvent[]>(),
    all = new Map<string, number>();
  const latest = new Map<string, number>();
  for (const e of h.events) {
    if (!latest.has(e.promptId)) latest.set(e.promptId, e.copiedAt);
    all.set(e.promptId, (all.get(e.promptId) ?? 0) + 1);
    if (!inside(e.copyDate)) continue;
    const list = matched.get(e.promptId) ?? [];
    list.push(e);
    matched.set(e.promptId, list);
  }
  const rows = prompts.map((p) => {
    const logs = matched.get(p.id) ?? [];
    const older = p.copyCount > (all.get(p.id) ?? 0);
    const lastDetail = latest.get(p.id);
    const incomplete =
      !!days &&
      older &&
      (from <= h.localDate ||
        !p.lastCopiedAt ||
        !lastDetail ||
        p.lastCopiedAt > lastDetail) &&
      (!p.lastCopiedAt || day(0, new Date(p.lastCopiedAt)) >= from);
    return {
      ...p,
      logs,
      older,
      incomplete,
      count: days ? logs.length : p.copyCount,
      last: days ? logs[0]?.copiedAt : p.lastCopiedAt,
    };
  });
  const daily = h.daily.filter(([d]) => inside(d));
  return { rows, daily, total: daily.reduce((n, [, x]) => n + x, 0) };
}
