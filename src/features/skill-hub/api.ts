import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { open } from "@tauri-apps/plugin-dialog";

import type {
  ConfirmSkillImportResult,
  SkillDetail,
  SkillFilePreview,
  SkillHubError,
  SkillImportPreviewPlan,
  SkillLibrary,
  SkillListQuery,
  SkillMigrationPreview,
  SkillMigrationAction,
  SkillMigrationSummary,
  SkillScanReport,
  SkillRestorePreview,
  SkillSummary,
} from "./types";

export const skillHubApi = {
  getLibrary: () => invoke<SkillLibrary | null>("skill_hub_get_library"),
  configureLibrary: (path: string) =>
    invoke<SkillLibrary>("skill_hub_configure_library", { path }),
  scanLibrary: () => invoke<SkillScanReport>("skill_hub_scan_library"),
  listSkills: (query: SkillListQuery = {}) =>
    invoke<SkillSummary[]>("skill_hub_list_skills", { query }),
  getSkill: (id: string) => invoke<SkillDetail>("skill_hub_get_skill", { id }),
  saveSnapshot: (skillId: string, revisionId: string) =>
    invoke<void>("skill_hub_save_snapshot", { skillId, revisionId }),
  previewRestore: (skillId: string, revisionId: string) =>
    invoke<SkillRestorePreview>("skill_hub_preview_restore", {
      skillId,
      revisionId,
    }),
  confirmRestore: (
    skillId: string,
    revisionId: string,
    planHash: string,
    operationId: string,
  ) =>
    invoke<void>("skill_hub_confirm_restore", {
      skillId,
      revisionId,
      planHash,
      operationId,
    }),
  settleRestore: (skillId: string, operationId: string, rollback: boolean) =>
    invoke<void>("skill_hub_settle_restore", {
      skillId,
      operationId,
      rollback,
    }),
  previewFile: (skillId: string, relativePath: string) =>
    invoke<SkillFilePreview>("skill_hub_preview_file", {
      skillId,
      relativePath,
    }),
  previewLocalImport: (path: string) =>
    invoke<SkillImportPreviewPlan>("skill_hub_preview_local_import", { path }),
  previewLocalMigration: (path: string) =>
    invoke<SkillMigrationPreview>("skill_hub_preview_local_migration", {
      path,
    }),
  confirmMigration: (
    id: string,
    path: string,
    planHash: string,
    ownershipConfirmed: boolean,
  ) =>
    invoke<void>("skill_hub_confirm_migration", {
      id,
      path,
      planHash,
      ownershipConfirmed,
    }),
  listMigrations: () =>
    invoke<SkillMigrationSummary[]>("skill_hub_list_migrations"),
  manageMigration: (id: string, action: SkillMigrationAction) =>
    invoke<void>("skill_hub_manage_migration", { id, action }),
  confirmImport: (token: string, idempotencyKey: string) =>
    invoke<ConfirmSkillImportResult>("skill_hub_confirm_import", {
      token,
      idempotencyKey,
    }),
  cancelImportPreview: (token: string) =>
    invoke<{ cancelled: boolean }>("skill_hub_cancel_import_preview", {
      token,
    }),
};

export async function chooseSkillLibraryDirectory(): Promise<string | null> {
  const selected = await open({
    title: "选择中央 Skill 库",
    multiple: false,
    directory: true,
  });
  return typeof selected === "string" ? selected : null;
}

export async function chooseLocalSkillDirectory(): Promise<string | null> {
  const selected = await open({
    title: "选择要预览导入的本地 Skill",
    multiple: false,
    directory: true,
  });
  return typeof selected === "string" ? selected : null;
}

export function copySkillLibraryPath(path: string): Promise<void> {
  return writeText(path);
}

export function toSkillHubError(reason: unknown): SkillHubError {
  if (typeof reason === "object" && reason !== null) {
    const source = reason as Record<string, unknown>;
    const message =
      typeof source.message === "string" && source.message.trim()
        ? source.message
        : null;
    const code =
      typeof source.code === "string" && source.code.trim()
        ? source.code
        : "UNKNOWN_ERROR";
    if (message) {
      return {
        code,
        message,
        ...(typeof source.retryable === "boolean"
          ? { retryable: source.retryable }
          : {}),
        ...(typeof source.operationId === "string"
          ? { operationId: source.operationId }
          : {}),
        ...(source.safeDetails !== undefined
          ? { safeDetails: source.safeDetails }
          : {}),
      };
    }
  }
  if (reason instanceof Error && reason.message.trim()) {
    return { code: "UNKNOWN_ERROR", message: reason.message };
  }
  if (typeof reason === "string" && reason.trim()) {
    return { code: "UNKNOWN_ERROR", message: reason };
  }
  return { code: "UNKNOWN_ERROR", message: "Skill Hub 操作失败" };
}
