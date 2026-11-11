import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import SkillImportPreviewDialog from "@/features/skill-hub/components/SkillImportPreviewDialog.vue";
import type {
  SkillImportClassification,
  SkillImportPreviewPlan,
} from "@/features/skill-hub/types";

function plan(
  classification: SkillImportClassification = "new",
): SkillImportPreviewPlan {
  return {
    planToken: `token-${classification}`,
    expiresAt: Date.now() + 60_000,
    planHash: "a".repeat(64),
    source: {
      displayPath: "/tmp/<img src=x onerror=alert(1)>/skill",
      canonicalPath: "/private/tmp/<img src=x onerror=alert(1)>/skill",
      identity: "handle:1:2",
      folder: "skill",
      name: "<script>alert('never')</script>",
      description: "安全描述",
      manifestHash: "b".repeat(64),
      fileCount: 2,
      totalBytes: 128,
      files: [
        {
          relativePath: "SKILL.md",
          sha256: "f".repeat(64),
          sizeBytes: 96,
          executable: false,
          kind: "text",
          previewable: true,
        },
        {
          relativePath: "scripts/run.sh",
          sha256: "e".repeat(64),
          sizeBytes: 32,
          executable: true,
          kind: "script",
          previewable: true,
        },
      ],
      metadata: { unknown: "<img src=x>" },
    },
    classification,
    target: {
      proposedFolder: "skill",
      existingSkillId: classification === "new" ? null : "existing-id",
      existingFolder: classification === "new" ? null : "existing-folder",
      existingManifestHash: classification === "new" ? null : "c".repeat(64),
    },
    ownership: {
      source: classification === "already_managed" ? "managed" : "external",
      target: classification === "new" ? "unoccupied" : "managed",
      reason: "确定性所有权说明",
    },
    diff: {
      added: [
        {
          relativePath: "references/<img>.txt",
          sourceSha256: "d".repeat(64),
          targetSha256: null,
          sourceSizeBytes: 12,
          targetSizeBytes: null,
          sourceExecutable: false,
          targetExecutable: null,
          sourceKind: "text",
          targetKind: null,
          sourcePreviewable: true,
          targetPreviewable: null,
        },
      ],
      modified: [],
      removed: [],
    },
    warnings: ["当前仅预览，不会修改来源或中央库。"],
    libraryId: "library",
    libraryIdentity: "handle:3:4",
    baselineHash: "e".repeat(64),
  };
}

async function settle(): Promise<void> {
  await flushPromises();
  await new Promise<void>((resolve) => window.setTimeout(resolve, 0));
  await flushPromises();
}

afterEach(() => {
  document.body.replaceChildren();
  vi.useRealTimers();
});

describe("SkillImportPreviewDialog", () => {
  it.each([
    ["new", "可导入的新 Skill"],
    ["duplicate_content", "内容重复"],
    ["name_conflict", "名称冲突"],
    ["folder_conflict", "目标文件夹冲突"],
    ["already_managed", "已由中央库管理"],
  ] as const)(
    "renders %s as a readable classification",
    async (value, label) => {
      const wrapper = mount(SkillImportPreviewDialog, {
        attachTo: document.body,
        props: { open: true, plan: plan(value), sourcePath: "/tmp/skill" },
        global: { stubs: { Teleport: false } },
      });
      await settle();

      const dialog =
        document.body.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(dialog.textContent).toContain(label);
      expect(dialog.textContent).toContain("当前仅预览，不会修改来源或中央库");
      expect(dialog.textContent).toContain("references/<img>.txt");
      expect(dialog.textContent).toContain("scripts/run.sh");
      expect(dialog.textContent).toContain("可执行位已设置");
      expect(dialog.querySelector("script")).toBeNull();
      expect(dialog.querySelector("img")).toBeNull();
      expect(dialog.textContent).not.toContain("确认导入");
      wrapper.unmount();
    },
  );

  it("allows an explicit confirmation only for an eligible live plan", async () => {
    const wrapper = mount(SkillImportPreviewDialog, {
      attachTo: document.body,
      props: { open: true, plan: { ...plan(), canConfirm: true } },
      global: { stubs: { Teleport: false } },
    });
    await settle();
    const action = () =>
      document.body.querySelector<HTMLButtonElement>(
        '[data-test="confirm-skill-import"]',
      );
    expect(action()).not.toBeNull();
    action()?.click();
    expect(wrapper.emitted("confirm")).toHaveLength(1);
    await wrapper.setProps({ confirming: true });
    expect(action()?.disabled).toBe(true);
    await wrapper.setProps({ confirming: false, confirmed: true });
    expect(action()).toBeNull();
    expect(document.body.textContent).toContain("导入完成");
    wrapper.unmount();
  });

  it("shows distinct loading, error, and expired states without a false commit action", async () => {
    const wrapper = mount(SkillImportPreviewDialog, {
      attachTo: document.body,
      props: {
        open: true,
        loading: true,
        sourcePath: "/tmp/slow-skill",
      },
      global: { stubs: { Teleport: false } },
    });
    await settle();
    expect(document.body.textContent).toContain("正在安全校验本地 Skill");

    await wrapper.setProps({
      loading: false,
      error: { code: "CONTENT_UPDATING", message: "内容仍在变化" },
    });
    expect(document.body.textContent).toContain("CONTENT_UPDATING");
    expect(document.body.textContent).toContain("内容仍在变化");

    await wrapper.setProps({ error: null, expired: true, plan: plan() });
    expect(document.body.textContent).toContain("预览计划已过期");
    expect(document.body.textContent).not.toContain("确认导入");
    wrapper.unmount();
  });

  it("explains executable-only manifest changes as plain text", async () => {
    const executablePlan = plan("folder_conflict");
    executablePlan.diff.added = [];
    executablePlan.diff.modified = [
      {
        relativePath: "scripts/<img src=x onerror=alert(1)>.sh",
        sourceSha256: "e".repeat(64),
        targetSha256: "e".repeat(64),
        sourceSizeBytes: 32,
        targetSizeBytes: 32,
        sourceExecutable: true,
        targetExecutable: false,
        sourceKind: "script",
        targetKind: "script",
        sourcePreviewable: true,
        targetPreviewable: true,
      },
    ];
    const wrapper = mount(SkillImportPreviewDialog, {
      attachTo: document.body,
      props: {
        open: true,
        plan: executablePlan,
        sourcePath: "/tmp/skill",
      },
      global: { stubs: { Teleport: false } },
    });
    await settle();

    const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.textContent).toContain("修改 1");
    expect(dialog.textContent).toContain("可执行位 已设置 → 未设置");
    expect(dialog.textContent).toContain("类型 script → script");
    expect(dialog.textContent).toContain("可预览 是 → 是");
    expect(dialog.querySelector("img")).toBeNull();
    expect(dialog.querySelector("script")).toBeNull();
    expect(dialog.textContent).not.toContain("确认导入");
    wrapper.unmount();
  });

  it("supports Escape dismissal, initial focus, and focus restoration", async () => {
    const trigger = document.createElement("button");
    trigger.textContent = "导入本地 Skill";
    document.body.append(trigger);
    trigger.focus();
    const wrapper = mount(SkillImportPreviewDialog, {
      attachTo: document.body,
      props: { open: true, plan: plan(), sourcePath: "/tmp/skill" },
      global: { stubs: { Teleport: false } },
    });
    await settle();

    expect(document.activeElement?.getAttribute("data-test")).toBe(
      "close-skill-import-preview",
    );
    document.activeElement?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    await settle();
    expect(wrapper.emitted("dismiss")).toHaveLength(1);

    await wrapper.setProps({ open: false });
    await settle();
    expect(document.activeElement).toBe(trigger);
    wrapper.unmount();
  });
});
