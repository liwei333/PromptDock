import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke, open, writeText } = vi.hoisted(() => ({
  invoke: vi.fn(),
  open: vi.fn(),
  writeText: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText }));

import {
  chooseLocalSkillDirectory,
  chooseSkillLibraryDirectory,
  copySkillLibraryPath,
  skillHubApi,
  toSkillHubError,
} from "@/features/skill-hub/api";

describe("Skill Hub typed IPC", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    invoke.mockResolvedValue(undefined);
    open.mockResolvedValue(null);
    writeText.mockResolvedValue(undefined);
  });

  it("uses the narrow Rust command names and exact camelCase payloads", async () => {
    await skillHubApi.getLibrary();
    await skillHubApi.configureLibrary("/tmp/中央库");
    await skillHubApi.scanLibrary();
    await skillHubApi.listSkills({
      keyword: "writer",
      statuses: ["valid", "missing"],
    });
    await skillHubApi.getSkill("skill-1");
    await skillHubApi.previewFile("skill-1", "references/guide.md");
    await skillHubApi.previewLocalImport("/tmp/incoming/skill-one");
    await skillHubApi.cancelImportPreview("preview-token");

    expect(invoke.mock.calls).toEqual([
      ["skill_hub_get_library"],
      ["skill_hub_configure_library", { path: "/tmp/中央库" }],
      ["skill_hub_scan_library"],
      [
        "skill_hub_list_skills",
        {
          query: {
            keyword: "writer",
            statuses: ["valid", "missing"],
          },
        },
      ],
      ["skill_hub_get_skill", { id: "skill-1" }],
      [
        "skill_hub_preview_file",
        { skillId: "skill-1", relativePath: "references/guide.md" },
      ],
      ["skill_hub_preview_local_import", { path: "/tmp/incoming/skill-one" }],
      ["skill_hub_cancel_import_preview", { token: "preview-token" }],
    ]);
  });

  it("uses an explicit native directory picker and treats cancellation neutrally", async () => {
    open.mockResolvedValueOnce(null).mockResolvedValueOnce("/tmp/skills");

    await expect(chooseSkillLibraryDirectory()).resolves.toBeNull();
    await expect(chooseSkillLibraryDirectory()).resolves.toBe("/tmp/skills");

    expect(open).toHaveBeenCalledWith({
      title: "选择中央 Skill 库",
      multiple: false,
      directory: true,
    });
  });

  it("uses a dedicated native directory picker for one local Skill", async () => {
    open
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce("/tmp/incoming/skill");

    await expect(chooseLocalSkillDirectory()).resolves.toBeNull();
    await expect(chooseLocalSkillDirectory()).resolves.toBe(
      "/tmp/incoming/skill",
    );

    expect(open).toHaveBeenLastCalledWith({
      title: "选择要预览导入的本地 Skill",
      multiple: false,
      directory: true,
    });
  });

  it("copies the persisted path directly without invoking Prompt usage commands", async () => {
    await copySkillLibraryPath("/tmp/skills");

    expect(writeText).toHaveBeenCalledWith("/tmp/skills");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("normalizes structured and unknown rejections into safe error payloads", () => {
    expect(
      toSkillHubError({ code: "ENTRY_MISSING", message: "目录已移动" }),
    ).toEqual({ code: "ENTRY_MISSING", message: "目录已移动" });
    expect(toSkillHubError(new Error("boom"))).toEqual({
      code: "UNKNOWN_ERROR",
      message: "boom",
    });
    expect(toSkillHubError(null)).toEqual({
      code: "UNKNOWN_ERROR",
      message: "Skill Hub 操作失败",
    });
  });
});
