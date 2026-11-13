import { createPinia } from "pinia";
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type {
  SkillDetail,
  SkillImportPreviewPlan,
  SkillLibrary,
  SkillSummary,
} from "@/features/skill-hub/types";

const {
  chooseLocalSkillDirectory,
  chooseSkillLibraryDirectory,
  copySkillLibraryPath,
  eventState,
  listen,
  skillHubApi,
  unlisten,
} = vi.hoisted(() => {
  const eventState: { handler: null | (() => void) } = { handler: null };
  const unlisten = vi.fn();
  return {
    chooseLocalSkillDirectory: vi.fn(),
    chooseSkillLibraryDirectory: vi.fn(),
    copySkillLibraryPath: vi.fn(),
    eventState,
    listen: vi.fn(async (_event: string, handler: () => void) => {
      eventState.handler = handler;
      return unlisten;
    }),
    skillHubApi: {
      listCodexRoots: vi.fn(),
      verifyCodexInstallation: vi.fn(),
      registerCodexRoot: vi.fn(),
      registerCodexWorkspace: vi.fn(),
      associateCodexRoot: vi.fn(),
      getLibrary: vi.fn(),
      configureLibrary: vi.fn(),
      relocationStatus: vi.fn(),
      previewRelocation: vi.fn(),
      confirmRelocation: vi.fn(),
      settleRelocation: vi.fn(),
      scanLibrary: vi.fn(),
      listSkills: vi.fn(),
      getSkill: vi.fn(),
      previewFile: vi.fn(),
      previewLocalImport: vi.fn(),
      previewLocalMigration: vi.fn(),
      confirmMigration: vi.fn(),
      listMigrations: vi.fn(),
      manageMigration: vi.fn(),
      cancelImportPreview: vi.fn(),
      saveSnapshot: vi.fn(),
      previewRestore: vi.fn(),
      confirmRestore: vi.fn(),
      settleRestore: vi.fn(),
    },
    unlisten,
  };
});

vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@/features/skill-hub/api", async (importOriginal) => {
  const original =
    await importOriginal<typeof import("@/features/skill-hub/api")>();
  return {
    ...original,
    chooseLocalSkillDirectory,
    chooseSkillLibraryDirectory,
    copySkillLibraryPath,
    skillHubApi,
  };
});

import SkillHubPage from "@/features/skill-hub/SkillHubPage.vue";
import PdSelect from "@/components/ui/PdSelect.vue";

const library: SkillLibrary = {
  id: "library-1",
  displayPath: "/tmp/中央技能库",
  canonicalPath: "/private/tmp/中央技能库",
  identity: "dev:ino",
  status: "ready",
  errorCode: null,
  errorMessage: null,
  validatedAt: 1_700_000_000_000,
  lastSuccessfulScanAt: null,
  updatedAt: 1_700_000_000_000,
};

const skills: SkillSummary[] = [
  {
    id: "valid-1",
    folder: "writer",
    name: "Writer",
    description: "Writes safely",
    status: "valid",
    errorCode: null,
    errorMessage: null,
    currentRevisionId: "revision-1",
    updatedAt: 1_700_000_000_000,
  },
  {
    id: "invalid-1",
    folder: "broken",
    name: null,
    description: null,
    status: "invalid",
    errorCode: "SKILL_INVALID",
    errorMessage: "SKILL.md 缺少 name",
    currentRevisionId: null,
    updatedAt: 1_700_000_000_000,
  },
  {
    id: "conflict-1",
    folder: "writer-copy",
    name: "Writer",
    description: "Duplicate",
    status: "conflict",
    errorCode: "SKILL_NAME_CONFLICT",
    errorMessage: "与 writer 重名",
    currentRevisionId: "revision-2",
    updatedAt: 1_700_000_000_000,
  },
  {
    id: "updating-1",
    folder: "moving",
    name: "Moving",
    description: "Still changing",
    status: "updating",
    errorCode: "CONTENT_UPDATING",
    errorMessage: "文件仍在更新",
    currentRevisionId: "revision-old",
    updatedAt: 1_700_000_000_000,
  },
];

const detail: SkillDetail = {
  ...skills[0],
  libraryId: "library-1",
  metadata: { name: "Writer", unknown: "preserved" },
  currentManifestHash: "abcdef1234567890",
  currentFiles: [
    {
      relativePath: "SKILL.md",
      sha256: "filehash",
      sizeBytes: 42,
      executable: false,
      kind: "text",
      previewable: true,
    },
  ],
  revisions: [
    {
      id: "revision-1",
      manifestHash: "abcdef1234567890",
      origin: "external",
      createdAt: 1_700_000_000_000,
    },
  ],
  firstSeenAt: 1_700_000_000_000,
  lastSeenAt: 1_700_000_000_000,
};

const importPlan: SkillImportPreviewPlan = {
  planToken: "opaque-plan-token",
  expiresAt: Date.now() + 60_000,
  planHash: "a".repeat(64),
  source: {
    displayPath: "/tmp/external/writer-two",
    canonicalPath: "/private/tmp/external/writer-two",
    identity: "handle:source",
    folder: "writer-two",
    name: "Writer Two",
    description: "External Skill",
    manifestHash: "b".repeat(64),
    fileCount: 2,
    totalBytes: 128,
    files: [
      {
        relativePath: "SKILL.md",
        sha256: "b".repeat(64),
        sizeBytes: 128,
        executable: false,
        kind: "text",
        previewable: true,
      },
    ],
    metadata: { name: "Writer Two", unknown: "kept" },
  },
  classification: "new",
  target: {
    proposedFolder: "writer-two",
    existingSkillId: null,
    existingFolder: null,
    existingManifestHash: null,
  },
  ownership: {
    source: "external",
    target: "unoccupied",
    reason: "来源不属于中央库，目标未占用。",
  },
  diff: {
    added: [
      {
        relativePath: "SKILL.md",
        sourceSha256: "c".repeat(64),
        targetSha256: null,
        sourceSizeBytes: 100,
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
  libraryId: "library-1",
  libraryIdentity: "dev:ino",
  baselineHash: "d".repeat(64),
};

async function mountPage() {
  const wrapper = mount(SkillHubPage, {
    attachTo: document.body,
    global: { plugins: [createPinia()], stubs: { Teleport: false } },
  });
  await flushPromises();
  return wrapper;
}

describe("Skill Hub A1 page", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    eventState.handler = null;
    skillHubApi.getLibrary.mockResolvedValue(library);
    skillHubApi.listSkills.mockResolvedValue(skills);
    skillHubApi.getSkill.mockResolvedValue(detail);
    skillHubApi.configureLibrary.mockResolvedValue(library);
    skillHubApi.relocationStatus.mockResolvedValue({
      supported: false,
      pending: null,
    });
    skillHubApi.scanLibrary.mockResolvedValue({
      jobId: "job-1",
      validCount: 1,
      invalidCount: 1,
      conflictCount: 1,
      missingCount: 0,
      updatingCount: 1,
      excludedCount: 0,
      changedCount: 1,
      unchangedCount: 0,
      scannedAt: 1_700_000_000_000,
    });
    skillHubApi.previewFile.mockResolvedValue({
      skillId: "valid-1",
      relativePath: "SKILL.md",
      sha256: "filehash",
      sizeBytes: 42,
      content: "<script>alert('never')</script>",
    });
    skillHubApi.previewLocalImport.mockResolvedValue(importPlan);
    skillHubApi.cancelImportPreview.mockResolvedValue({ cancelled: true });
    chooseLocalSkillDirectory.mockResolvedValue(null);
    chooseSkillLibraryDirectory.mockResolvedValue(null);
    copySkillLibraryPath.mockResolvedValue(undefined);
  });

  afterEach(() => {
    document.body.replaceChildren();
  });

  it("registers a candidate from the Agent page and reads it back on re-entry", async () => {
    skillHubApi.getLibrary.mockResolvedValueOnce(null);
    skillHubApi.listCodexRoots.mockResolvedValue({
      registrationSupported: true,
      installations: [],
      workspaces: [{ id: "global", canonicalPath: null, identity: null }],
      roots: [],
    });
    const wrapper = await mountPage();
    await wrapper.get('[data-test="skill-hub-agent"]').trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("尚未登记 Codex 候选目录");

    const register = wrapper.get('[data-test="codex-register"]');
    skillHubApi.registerCodexRoot.mockResolvedValueOnce(null);
    await register.trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("尚未登记 Codex 候选目录");

    skillHubApi.registerCodexRoot.mockRejectedValueOnce({
      code: "PERMISSION_DENIED",
      message: "没有权限读取候选目录",
    });
    await register.trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toContain(
      "没有权限读取候选目录",
    );

    const root = {
      id: "root-1",
      workspaceId: "global",
      agentId: "codex-1",
      canonicalPath: "/private/tmp/candidate",
      rootIdentity: "42:27",
      status: "candidate",
      evidence: "directory_readable",
      adapterVersion: 1,
      verifiedAt: 1_700_000_000_000,
    };
    skillHubApi.listCodexRoots.mockResolvedValue({
      registrationSupported: true,
      installations: [],
      workspaces: [{ id: "global", canonicalPath: null, identity: null }],
      roots: [root],
    });
    skillHubApi.registerCodexRoot.mockResolvedValue(root);
    await register.trigger("click");
    await flushPromises();
    await register.trigger("click");
    await flushPromises();
    expect(wrapper.findAll('[data-test="codex-root"]')).toHaveLength(1);
    expect(wrapper.text()).toContain(root.canonicalPath);
    expect(wrapper.text()).toContain("实际加载");
    expect(wrapper.text()).toContain("未知");

    const verify = wrapper.get('[data-test="codex-installation-verify"]');
    const savedCheck = {
      agentId: root.agentId,
      selectedPath: "/Applications/ChatGPT.app",
      canonicalPath: "/Applications/ChatGPT.app",
      status: "supported",
      evidence: "apple_developer_id:com.openai.codex:2DC432GLL2",
      version: "26.1106.51428",
      versionEvidence: "signed_info_plist:CFBundleShortVersionString",
      verifiedAt: 1_700_000_000_000,
      adapterVersion: 1,
    };
    skillHubApi.verifyCodexInstallation.mockResolvedValueOnce(savedCheck);
    await verify.trigger("click");
    await flushPromises();
    expect(skillHubApi.verifyCodexInstallation).toHaveBeenCalledWith(
      root.agentId,
    );
    expect(wrapper.text()).toContain(savedCheck.version);
    skillHubApi.verifyCodexInstallation.mockResolvedValueOnce(null);
    await verify.trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain(savedCheck.version);
    skillHubApi.verifyCodexInstallation.mockResolvedValueOnce({
      ...savedCheck,
      status: "failed",
      evidence: "signature_validation:-67061",
      version: null,
      versionEvidence: null,
    });
    await verify.trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("探测失败");
    expect(wrapper.text()).not.toContain(savedCheck.version);

    await wrapper.get('[data-test="skill-hub-library"]').trigger("click");
    expect(wrapper.text()).toContain("尚未选择中央 Skill 库");
    await wrapper.get('[data-test="skill-hub-agent"]').trigger("click");
    await flushPromises();
    expect(wrapper.get('[data-test="codex-root"]').text()).toContain(
      root.canonicalPath,
    );
    wrapper.unmount();
  });

  it("registers a project and displays the same candidate under both owners", async () => {
    skillHubApi.getLibrary.mockResolvedValueOnce(null);
    const global = { id: "global", canonicalPath: null, identity: null };
    const project = {
      id: "project-1",
      canonicalPath: "/private/tmp/Project",
      identity: "42:36",
    };
    const root = {
      id: "root-1",
      workspaceId: global.id,
      agentId: "codex-1",
      canonicalPath: "/private/tmp/candidate",
      rootIdentity: "42:27",
      status: "candidate",
      evidence: "directory_readable",
      adapterVersion: 1,
      verifiedAt: 1_700_000_000_000,
    };
    const registry = {
      registrationSupported: true,
      installations: [],
      workspaces: [global],
      roots: [root],
    };
    skillHubApi.listCodexRoots.mockResolvedValue(registry);
    const wrapper = await mountPage();
    await wrapper.get('[data-test="skill-hub-agent"]').trigger("click");
    await flushPromises();

    const register = wrapper.get('[data-test="codex-workspace-register"]');
    skillHubApi.registerCodexWorkspace.mockResolvedValueOnce(null);
    await register.trigger("click");
    await flushPromises();
    expect(wrapper.findAll('[data-test="codex-workspace"]')).toHaveLength(1);

    skillHubApi.registerCodexWorkspace.mockResolvedValue(project);
    skillHubApi.listCodexRoots.mockResolvedValue({
      ...registry,
      workspaces: [global, project],
    });
    await register.trigger("click");
    await flushPromises();
    const workspace = wrapper.findAll('[data-test="codex-workspace"]')[1]!;
    expect(workspace.text()).toContain(project.canonicalPath);

    skillHubApi.associateCodexRoot.mockResolvedValue(undefined);
    skillHubApi.listCodexRoots.mockResolvedValue({
      ...registry,
      workspaces: [global, project],
      roots: [root, { ...root, workspaceId: project.id }],
    });
    await workspace.get("select").setValue(root.id);
    await workspace.get('[data-test="codex-associate"]').trigger("click");
    await flushPromises();
    expect(skillHubApi.associateCodexRoot).toHaveBeenCalledWith(
      project.id,
      root.id,
    );
    expect(workspace.get('[data-test="codex-root"]').text()).toContain(
      root.canonicalPath,
    );
    expect(wrapper.findAll('[data-test="codex-root"]')).toHaveLength(2);
    wrapper.unmount();
  });

  it("renders an honest unconfigured state and neutral picker cancellation", async () => {
    skillHubApi.getLibrary.mockResolvedValueOnce(null);
    const wrapper = await mountPage();

    expect(wrapper.text()).toContain("尚未选择中央 Skill 库");
    expect(wrapper.text()).toContain("不会自动扫描其他目录");
    await wrapper
      .get('[data-test="skill-hub-choose-library"]')
      .trigger("click");
    await flushPromises();
    expect(skillHubApi.configureLibrary).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("keeps local picker cancellation neutral and opens a read-only import preview", async () => {
    const wrapper = await mountPage();
    const importButton = wrapper.get('[data-test="skill-import-local"]');

    await importButton.trigger("click");
    await flushPromises();
    expect(skillHubApi.previewLocalImport).not.toHaveBeenCalled();
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();

    (importButton.element as HTMLElement).focus();
    chooseLocalSkillDirectory.mockImplementationOnce(async () => {
      (importButton.element as HTMLElement).blur();
      return "/tmp/external/writer-two";
    });
    await importButton.trigger("click");
    await flushPromises();
    expect(skillHubApi.previewLocalImport).toHaveBeenCalledWith(
      "/tmp/external/writer-two",
    );
    expect(document.body.textContent).toContain("可导入的新 Skill");
    expect(document.body.textContent).toContain(
      "当前仅预览，不会修改来源或中央库",
    );
    expect(document.body.textContent).not.toContain("确认导入");

    document.body
      .querySelector<HTMLButtonElement>(
        '[data-test="close-skill-import-preview"]',
      )
      ?.click();
    await flushPromises();
    expect(skillHubApi.cancelImportPreview).toHaveBeenCalledWith(
      "opaque-plan-token",
    );
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement).toBe(importButton.element);
    wrapper.unmount();
  });

  it("switches from copy to a read-only migration preview and invalidates the copy token", async () => {
    const source = importPlan.source.displayPath;
    chooseLocalSkillDirectory.mockResolvedValueOnce(source);
    skillHubApi.previewLocalImport.mockResolvedValue({
      ...importPlan,
      canConfirm: true,
    });
    skillHubApi.previewLocalMigration.mockResolvedValue({
      ...importPlan,
      classification: "duplicate_content",
      action: "reuse_existing",
      migrationHash: "move-hash",
      blockReason: null,
      requiresOwnershipConfirmation: true,
      target: { ...importPlan.target, existingFolder: "central-skill" },
    });
    const wrapper = await mountPage();
    await wrapper.get('[data-test="skill-import-local"]').trigger("click");
    await flushPromises();
    const button = (id: string) =>
      document.body.querySelector<HTMLButtonElement>(`[data-test="${id}"]`);
    expect(button("confirm-skill-import")).not.toBeNull();
    button("skill-preview-mode-migration")!.click();
    await flushPromises();
    expect(skillHubApi.previewLocalMigration).toHaveBeenCalledExactlyOnceWith(
      source,
    );
    expect(skillHubApi.cancelImportPreview).toHaveBeenCalledWith(
      importPlan.planToken,
    );
    expect(button("confirm-skill-import")).toBeNull();
    expect(document.body.textContent).toContain("复用已有中央 Skill");
    expect(document.body.textContent).toContain("central-skill");
    expect(document.body.textContent).toContain("管理权交接");
    wrapper.unmount();
  });

  it("requires ownership confirmation and retries the same migration request", async () => {
    const source = importPlan.source.displayPath;
    chooseLocalSkillDirectory.mockResolvedValueOnce(source);
    skillHubApi.previewLocalMigration.mockResolvedValue({
      ...importPlan,
      action: "publish_new",
      migrationHash: "move-hash",
      blockReason: null,
      requiresOwnershipConfirmation: true,
      canConfirmMigration: true,
    });
    skillHubApi.confirmMigration
      .mockRejectedValueOnce({ code: "DATABASE_ERROR", message: "测试中断" })
      .mockResolvedValueOnce(undefined);
    const wrapper = await mountPage();
    await wrapper.get('[data-test="skill-import-local"]').trigger("click");
    await flushPromises();
    const control = (id: string) =>
      document.body.querySelector<HTMLInputElement | HTMLButtonElement>(
        `[data-test="${id}"]`,
      )!;
    control("skill-preview-mode-migration").click();
    await flushPromises();
    expect(control("confirm-skill-migration").disabled).toBe(true);
    control("confirm-migration-ownership").click();
    await flushPromises();
    control("confirm-skill-migration").click();
    await flushPromises();
    expect(skillHubApi.confirmMigration).toHaveBeenCalledExactlyOnceWith(
      expect.any(String),
      source,
      "move-hash",
      true,
    );
    expect(document.body.textContent).toContain("测试中断");
    control("confirm-skill-migration").click();
    await flushPromises();
    expect(skillHubApi.confirmMigration.mock.calls[1]).toEqual(
      skillHubApi.confirmMigration.mock.calls[0],
    );
    expect(document.body.textContent).toContain("原目录已归档");
    wrapper.unmount();
  });

  it("loads persisted migrations and confirms restoration and ending separately", async () => {
    const entry = {
      id: "migration-1",
      sourcePath: "/tmp/original",
      state: "archived",
      currentLibrary: true,
    };
    skillHubApi.listMigrations
      .mockResolvedValueOnce([entry])
      .mockResolvedValueOnce([{ ...entry, state: "restored" }])
      .mockResolvedValueOnce([]);
    skillHubApi.manageMigration.mockResolvedValue(undefined);
    const wrapper = await mountPage();
    await wrapper
      .get('[data-test="skill-migration-operations"]')
      .trigger("click");
    await flushPromises();
    const click = async (label: string) => {
      const button = [
        ...document.body.querySelectorAll<HTMLButtonElement>(
          '[role="dialog"] button',
        ),
      ].find((button) => button.textContent?.trim() === label);
      expect(button).toBeDefined();
      button!.click();
      await flushPromises();
    };
    expect(document.body.textContent).toContain("/tmp/original");
    await click("恢复原目录");
    expect(skillHubApi.manageMigration).not.toHaveBeenCalled();
    await click("确认恢复原目录");
    expect(skillHubApi.manageMigration).toHaveBeenCalledWith(
      entry.id,
      "restore",
    );
    expect(document.body.textContent).toContain("原目录已恢复");
    await click("结束迁移");
    await click("确认结束迁移");
    expect(skillHubApi.manageMigration).toHaveBeenLastCalledWith(
      entry.id,
      "end",
    );
    expect(document.body.textContent).toContain("没有待处理或可恢复的迁移");
    wrapper.unmount();
  });

  it("distinguishes never-scanned and partial invalid/conflict/updating states", async () => {
    const wrapper = await mountPage();

    expect(wrapper.text()).toContain("已验证，尚未扫描");
    expect(wrapper.text()).toContain("有效 1");
    expect(wrapper.text()).toContain("无效 1");
    expect(wrapper.text()).toContain("冲突 1");
    expect(wrapper.text()).toContain("更新中 1");
    expect(wrapper.get('[data-test="skill-row-invalid-1"]').text()).toContain(
      "SKILL_INVALID",
    );
    expect(wrapper.get('[data-test="skill-row-conflict-1"]').text()).toContain(
      "名称冲突",
    );
    expect(wrapper.get('[data-test="skill-row-updating-1"]').text()).toContain(
      "内容更新中",
    );
    wrapper.unmount();
  });

  it("shows exactly five detail tabs with real files/versions and explicit unknown states", async () => {
    const wrapper = await mountPage();
    expect(wrapper.findAll('[data-test^="skill-detail-tab-"]')).toHaveLength(5);

    await wrapper.get('[data-test="skill-detail-tab-agent"]').trigger("click");
    expect(wrapper.text()).toContain("尚未登记");
    expect(wrapper.text()).toContain("能力待验证");

    await wrapper.get('[data-test="skill-detail-tab-usage"]').trigger("click");
    expect(wrapper.text()).toContain("未采集");
    expect(wrapper.text()).toContain("未知");
    expect(wrapper.text()).not.toContain("0 次");

    await wrapper
      .get('[data-test="skill-detail-tab-versions"]')
      .trigger("click");
    expect(wrapper.text()).toContain("abcdef1234567890");

    await wrapper.get('[data-test="skill-detail-tab-files"]').trigger("click");
    await wrapper.get('[data-test="skill-file-SKILL.md"]').trigger("click");
    await flushPromises();
    expect(wrapper.get("pre").text()).toContain(
      "<script>alert('never')</script>",
    );
    expect(wrapper.find("script").exists()).toBe(false);
    wrapper.unmount();
  });

  it("saves the current revision explicitly and displays persisted snapshot metadata", async () => {
    const active = {
      ...detail,
      canCreateSnapshot: true,
    };
    skillHubApi.getSkill.mockResolvedValue(active);
    skillHubApi.saveSnapshot.mockImplementationOnce(async () => {
      skillHubApi.getSkill.mockResolvedValue({
        ...active,
        revisions: active.revisions.map((revision) => ({
          ...revision,
          snapshotCreatedAt: 1_700_000_100_000,
        })),
      });
    });
    const wrapper = await mountPage();
    await wrapper
      .get('[data-test="skill-detail-tab-versions"]')
      .trigger("click");
    expect(skillHubApi.saveSnapshot).not.toHaveBeenCalled();
    await wrapper.get('[data-test="save-skill-snapshot"]').trigger("click");
    await flushPromises();
    expect(skillHubApi.saveSnapshot).toHaveBeenCalledWith(
      active.id,
      active.currentRevisionId,
    );
    expect(wrapper.text()).toContain("已保存快照");
    expect(wrapper.find('[data-test="save-skill-snapshot"]').exists()).toBe(
      false,
    );
    wrapper.unmount();
  });

  it("previews saved history without writes and confirms only after explicit approval", async () => {
    const historical = {
      ...detail.revisions[0],
      id: "historical",
      snapshotCreatedAt: 1_700_000_100_000,
    };
    const active = {
      ...detail,
      canCreateSnapshot: true,
      revisions: [...detail.revisions, historical],
    };
    skillHubApi.getSkill.mockResolvedValue(active);
    skillHubApi.previewRestore.mockResolvedValue({
      skillId: active.id,
      currentRevisionId: active.currentRevisionId,
      targetRevisionId: historical.id,
      planHash: "preview-hash",
      added: ["scripts/example.sh"],
      modified: ["SKILL.md"],
      removed: ["notes.txt"],
    });
    skillHubApi.confirmRestore.mockImplementationOnce(async () => {
      skillHubApi.getSkill.mockResolvedValue({
        ...active,
        currentRevisionId: historical.id,
      });
    });
    const wrapper = await mountPage();
    await wrapper
      .get('[data-test="skill-detail-tab-versions"]')
      .trigger("click");
    const open = () =>
      wrapper.get('[data-test="preview-skill-restore"]').trigger("click");
    const clickDialog = async (testId: string) => {
      const button = document.body.querySelector<HTMLButtonElement>(
        `[data-test="${testId}"]`,
      );
      expect(button).not.toBeNull();
      button!.click();
      await flushPromises();
    };
    await open();
    await flushPromises();
    expect(document.body.textContent).toContain("scripts/example.sh");
    expect(document.body.textContent).toContain("notes.txt");
    expect(skillHubApi.confirmRestore).not.toHaveBeenCalled();
    await clickDialog("close-skill-restore");
    expect(skillHubApi.confirmRestore).not.toHaveBeenCalled();
    await open();
    await flushPromises();
    await clickDialog("confirm-skill-restore");
    expect(skillHubApi.confirmRestore).toHaveBeenCalledExactlyOnceWith(
      active.id,
      historical.id,
      "preview-hash",
      expect.any(String),
    );
    expect(document.body.textContent).toContain("已恢复快照");
    wrapper.unmount();
  });

  it.each([false, true])(
    "requires explicit confirmation for pending recovery (rollback=%s)",
    async (rollback) => {
      const pendingRestore = {
        operationId: "prepared-operation",
        beforeRevisionId: "prior-revision",
        targetRevisionId: "historical",
        rollbackRequested: rollback,
      };
      const active = { ...detail, canCreateSnapshot: true, pendingRestore };
      skillHubApi.getSkill.mockResolvedValue(active);
      skillHubApi.settleRestore.mockImplementationOnce(async () => {
        skillHubApi.getSkill.mockResolvedValue({
          ...active,
          pendingRestore: null,
        });
      });
      const wrapper = await mountPage();
      await wrapper
        .get('[data-test="skill-detail-tab-versions"]')
        .trigger("click");
      if (rollback)
        expect(
          wrapper.find('[data-test="resume-skill-restore"]').exists(),
        ).toBe(false);
      await wrapper
        .get(`[data-test="${rollback ? "rollback" : "resume"}-skill-restore"]`)
        .trigger("click");
      await flushPromises();
      expect(skillHubApi.settleRestore).not.toHaveBeenCalled();
      expect(document.body.textContent).toContain(
        rollback ? "目标修订 prior-revisi" : "目标修订 historical",
      );
      document.body
        .querySelector<HTMLButtonElement>(
          '[data-test="confirm-skill-restore"]',
        )!
        .click();
      await flushPromises();
      expect(skillHubApi.settleRestore).toHaveBeenCalledExactlyOnceWith(
        active.id,
        pendingRestore.operationId,
        rollback,
      );
      expect(document.body.textContent).toContain(
        rollback ? "已结束恢复" : "已恢复快照",
      );
      wrapper.unmount();
    },
  );

  it("keeps snapshot progress and failures attached to the requested revision", async () => {
    const first = { ...detail, canCreateSnapshot: true };
    const second = {
      ...first,
      id: "second",
      name: "Second",
      currentRevisionId: "revision-other",
      revisions: first.revisions.map((item) => ({
        ...item,
        id: "revision-other",
      })),
    };
    skillHubApi.listSkills.mockResolvedValue([first, second]);
    skillHubApi.getSkill.mockImplementation(async (id: string) =>
      id === second.id ? second : first,
    );
    let rejectSave!: (reason: unknown) => void;
    skillHubApi.saveSnapshot.mockImplementationOnce(
      () =>
        new Promise<void>((_resolve, reject) => {
          rejectSave = reject;
        }),
    );
    const wrapper = await mountPage();
    const versions = () =>
      wrapper.get('[data-test="skill-detail-tab-versions"]').trigger("click");
    const action = () => wrapper.get('[data-test="save-skill-snapshot"]');
    await versions();
    await action().trigger("click");
    expect(action().text()).toContain("正在保存快照");
    await wrapper.get('[data-test="skill-row-second"]').trigger("click");
    await flushPromises();
    await versions();
    expect(action().text()).toBe("保存当前版本快照");
    expect(action().attributes("disabled")).toBeDefined();
    rejectSave({ code: "SNAPSHOT_IO", message: "测试保存失败" });
    await flushPromises();
    expect(wrapper.text()).not.toContain("测试保存失败");
    await wrapper.get('[data-test="skill-row-valid-1"]').trigger("click");
    await flushPromises();
    await versions();
    expect(wrapper.text()).toContain("测试保存失败");
    wrapper.unmount();
  });

  it("keeps a selectable persisted path and visible recovery when clipboard fails", async () => {
    copySkillLibraryPath.mockRejectedValueOnce(new Error("clipboard denied"));
    const wrapper = await mountPage();
    const path = wrapper.get<HTMLInputElement>(
      '[data-test="skill-library-path"]',
    );
    expect(path.element.value).toBe("/tmp/中央技能库");
    expect(path.attributes()).toHaveProperty("readonly");

    await wrapper.get('[data-test="skill-copy-path"]').trigger("click");
    await flushPromises();
    expect(wrapper.get('[data-test="skill-copy-error"]').text()).toContain(
      "手工复制",
    );
    expect(skillHubApi.scanLibrary).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("marks two future navigation entries disabled and refreshes from event hints", async () => {
    const wrapper = await mountPage();
    const futureTabs = wrapper.findAll('[data-test^="skill-hub-future-"]');
    expect(futureTabs).toHaveLength(2);
    for (const tab of futureTabs) {
      expect(tab.attributes()).toHaveProperty("disabled");
      expect(tab.text()).toContain("后续阶段");
    }
    expect(listen).toHaveBeenCalledWith(
      "skill-hub:changed",
      expect.any(Function),
    );
    const callsBeforeEvent = skillHubApi.getLibrary.mock.calls.length;
    eventState.handler?.();
    await flushPromises();
    expect(skillHubApi.getLibrary.mock.calls.length).toBeGreaterThan(
      callsBeforeEvent,
    );
    wrapper.unmount();
    expect(unlisten).toHaveBeenCalledOnce();
    const callsAfterUnmount = skillHubApi.getLibrary.mock.calls.length;
    eventState.handler?.();
    await flushPromises();
    expect(skillHubApi.getLibrary).toHaveBeenCalledTimes(callsAfterUnmount);
  });

  it("keeps the rendered snapshot when an event-hint refresh fails", async () => {
    const wrapper = await mountPage();
    expect(wrapper.get('[data-test="skill-row-valid-1"]').element).toBeTruthy();
    skillHubApi.getLibrary.mockRejectedValueOnce({
      code: "ENTRY_MISSING",
      message: "root moved during refresh",
    });

    eventState.handler?.();
    await flushPromises();

    expect(wrapper.get('[data-test="skill-row-valid-1"]').element).toBeTruthy();
    expect(wrapper.text()).toContain("刷新失败，已保留最近成功快照");
    expect(wrapper.text()).toContain("ENTRY_MISSING");
    wrapper.unmount();
  });

  it("renders an initial database failure separately from an unconfigured library", async () => {
    skillHubApi.getLibrary.mockRejectedValueOnce({
      code: "DATABASE_ERROR",
      message: "cannot open index",
    });
    const wrapper = await mountPage();

    expect(wrapper.text()).toContain("无法读取 Skill Hub 索引");
    expect(wrapper.text()).toContain("DATABASE_ERROR");
    expect(
      wrapper.find('[data-test="skill-hub-choose-library"]').exists(),
    ).toBe(false);
    wrapper.unmount();
  });

  it("passes real keyword and status filters to the backend query", async () => {
    vi.useFakeTimers();
    const wrapper = await mountPage();
    skillHubApi.listSkills.mockClear();

    await wrapper
      .get('input[aria-label="搜索 Skill 名称或描述"]')
      .setValue("writer");
    await vi.advanceTimersByTimeAsync(180);
    await flushPromises();
    expect(skillHubApi.listSkills).toHaveBeenLastCalledWith({
      keyword: "writer",
      statuses: undefined,
    });

    wrapper.findComponent(PdSelect).vm.$emit("update:modelValue", "conflict");
    await flushPromises();
    expect(skillHubApi.listSkills).toHaveBeenLastCalledWith({
      keyword: "writer",
      statuses: ["conflict"],
    });
    wrapper.unmount();
    vi.useRealTimers();
  });

  it("distinguishes valid empty, missing-root, and permission-denied states", async () => {
    skillHubApi.listSkills.mockResolvedValue([]);
    skillHubApi.getLibrary.mockResolvedValue({
      ...library,
      lastSuccessfulScanAt: 1_700_000_000_000,
    });
    const empty = await mountPage();
    expect(empty.text()).toContain("0 个有效 Skill");
    expect(empty.text()).toContain("没有插入任何演示数据");
    empty.unmount();

    skillHubApi.getLibrary.mockResolvedValue({
      ...library,
      status: "missing",
      errorCode: "ENTRY_MISSING",
      errorMessage: "missing",
    });
    const missing = await mountPage();
    expect(missing.text()).toContain("目录不存在或已移动");
    expect(missing.text()).toContain("最近成功索引仍保留");
    missing.unmount();

    skillHubApi.getLibrary.mockResolvedValue({
      ...library,
      status: "permission_denied",
      errorCode: "PERMISSION_DENIED",
      errorMessage: "denied",
    });
    const denied = await mountPage();
    expect(denied.text()).toContain("没有读取权限");
    denied.unmount();
  });

  it("shows validation failure, runs an explicit scan once, and keeps scanning state visible", async () => {
    skillHubApi.getLibrary.mockResolvedValueOnce(null);
    chooseSkillLibraryDirectory.mockResolvedValueOnce("/tmp/not-readable");
    skillHubApi.configureLibrary.mockRejectedValueOnce({
      code: "PERMISSION_DENIED",
      message: "不能读取目录",
    });
    const invalid = await mountPage();
    await invalid
      .get('[data-test="skill-hub-choose-library"]')
      .trigger("click");
    await flushPromises();
    expect(invalid.text()).toContain("PERMISSION_DENIED");
    expect(invalid.text()).toContain("不能读取目录");
    invalid.unmount();

    let finishScan!: (
      value: Awaited<ReturnType<typeof skillHubApi.scanLibrary>>,
    ) => void;
    skillHubApi.scanLibrary.mockReturnValueOnce(
      new Promise((resolve) => {
        finishScan = resolve;
      }),
    );
    skillHubApi.getLibrary.mockResolvedValue(library);
    const scanning = await mountPage();
    const scanButton = scanning.get('[data-test="skill-manual-scan"]');
    await scanButton.trigger("click");
    await scanButton.trigger("click");
    expect(skillHubApi.scanLibrary).toHaveBeenCalledOnce();
    expect(scanning.text()).toContain("正在扫描");
    expect(scanButton.attributes()).toHaveProperty("disabled");
    finishScan({
      jobId: "job-2",
      validCount: 1,
      invalidCount: 0,
      conflictCount: 0,
      missingCount: 0,
      updatingCount: 0,
      excludedCount: 0,
      changedCount: 0,
      unchangedCount: 1,
      scannedAt: 1_700_000_000_000,
    });
    await flushPromises();
    scanning.unmount();
  });

  it("explains preview size/updating failures without replacing the indexed file list", async () => {
    skillHubApi.previewFile.mockRejectedValueOnce({
      code: "FILE_TOO_LARGE",
      message: "超过预览上限",
    });
    const wrapper = await mountPage();
    await wrapper.get('[data-test="skill-detail-tab-files"]').trigger("click");
    await wrapper.get('[data-test="skill-file-SKILL.md"]').trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("FILE_TOO_LARGE");
    expect(wrapper.text()).toContain("文件可能过大");
    expect(wrapper.find('[data-test="skill-file-SKILL.md"]').exists()).toBe(
      true,
    );
    wrapper.unmount();
  });

  it("previews the old and new central paths before moving the library", async () => {
    const plan = {
      libraryId: library.id,
      originalPath: library.canonicalPath,
      destinationParent: "/private/tmp/new",
      destinationPath: "/private/tmp/new/中央技能库",
      planHash: "a".repeat(64),
    };
    skillHubApi.getLibrary.mockResolvedValue(library);
    skillHubApi.relocationStatus.mockResolvedValue({
      supported: true,
      pending: null,
    });
    chooseSkillLibraryDirectory.mockResolvedValue(plan.destinationParent);
    skillHubApi.previewRelocation.mockResolvedValue(plan);
    skillHubApi.confirmRelocation.mockResolvedValue(undefined);
    const wrapper = await mountPage();
    await wrapper
      .get('[data-test="skill-library-relocation"]')
      .trigger("click");
    await flushPromises();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      plan.originalPath,
    );
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      plan.destinationPath,
    );
    expect(skillHubApi.configureLibrary).not.toHaveBeenCalled();
    expect(skillHubApi.confirmRelocation).not.toHaveBeenCalled();
    skillHubApi.getLibrary.mockResolvedValue({
      ...library,
      displayPath: plan.destinationPath,
      canonicalPath: plan.destinationPath,
    });
    (
      document.querySelector(
        '[data-test="skill-relocation-confirm"]',
      ) as HTMLButtonElement
    ).click();
    await flushPromises();
    expect(skillHubApi.confirmRelocation).toHaveBeenCalledWith(
      plan.destinationParent,
      plan.planHash,
    );
    expect(
      wrapper.get<HTMLInputElement>('[data-test="skill-library-path"]').element
        .value,
    ).toBe(plan.destinationPath);
    wrapper.unmount();
  });

  it("shows cross-volume inventory and writes only after confirmation", async () => {
    const plan = {
      libraryId: library.id,
      originalPath: library.canonicalPath,
      destinationParent: "/Volumes/TestDisk",
      destinationPath: "/Volumes/TestDisk/中央技能库",
      planHash: "a".repeat(64),
      crossVolume: { fileCount: 2, directoryCount: 3, totalBytes: 64 },
    };
    skillHubApi.getLibrary.mockResolvedValue(library);
    skillHubApi.relocationStatus.mockResolvedValue({
      supported: true,
      pending: null,
    });
    chooseSkillLibraryDirectory.mockResolvedValue(plan.destinationParent);
    skillHubApi.previewRelocation.mockResolvedValue(plan);
    const wrapper = await mountPage();
    await wrapper
      .get('[data-test="skill-library-relocation"]')
      .trigger("click");
    await flushPromises();
    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain("跨卷预览");
    expect(dialog?.textContent).toContain("2 个文件");
    expect(dialog?.textContent).toContain("3 个子目录");
    expect(dialog?.textContent).toContain("隐藏备份");
    expect(skillHubApi.confirmRelocation).not.toHaveBeenCalled();
    dialog
      ?.querySelector<HTMLButtonElement>(
        '[data-test="skill-relocation-confirm"]',
      )
      ?.click();
    await flushPromises();
    expect(skillHubApi.confirmRelocation).toHaveBeenCalledOnce();
    expect(skillHubApi.confirmRelocation).toHaveBeenCalledWith(
      plan.destinationParent,
      plan.planHash,
    );
    wrapper.unmount();
  });

  it("loads a persisted central library move and explicitly resumes it", async () => {
    const pending = {
      id: "move-1",
      rollbackRequested: false,
      libraryId: library.id,
      originalPath: library.canonicalPath,
      destinationParent: "/private/tmp/new",
      destinationPath: "/private/tmp/new/中央技能库",
      planHash: "b".repeat(64),
    };
    skillHubApi.relocationStatus.mockResolvedValue({
      supported: true,
      pending,
    });
    skillHubApi.settleRelocation.mockResolvedValue(undefined);
    const wrapper = await mountPage();
    const trigger = wrapper.get('[data-test="skill-library-relocation"]');
    expect(trigger.text()).toContain("处理中央库迁移");
    await trigger.trigger("click");
    await flushPromises();
    expect(chooseSkillLibraryDirectory).not.toHaveBeenCalled();
    expect(skillHubApi.settleRelocation).not.toHaveBeenCalled();
    skillHubApi.relocationStatus.mockResolvedValue({
      supported: true,
      pending: null,
    });
    (
      document.querySelector(
        '[data-test="skill-relocation-confirm"]',
      ) as HTMLButtonElement
    ).click();
    await flushPromises();
    expect(skillHubApi.settleRelocation).toHaveBeenCalledWith(
      pending.id,
      "resume",
    );
    expect(trigger.text()).toContain("移动中央库");
    wrapper.unmount();
  });
});
