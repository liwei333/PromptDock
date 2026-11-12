import { defineStore } from "pinia";
import { computed, ref, watch } from "vue";

import { skillHubApi, toSkillHubError } from "./api";
import type {
  LocalSkillPreviewMode,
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

export const useSkillHubStore = defineStore("skill-hub", () => {
  const library = ref<SkillLibrary | null>(null);
  const skills = ref<SkillSummary[]>([]);
  const selectedId = ref<string | null>(null);
  const detail = ref<SkillDetail | null>(null);
  const preview = ref<SkillFilePreview | null>(null);
  const query = ref<SkillListQuery>({});
  const hasSnapshot = ref(false);
  const initialLoading = ref(false);
  const refreshing = ref(false);
  const configuring = ref(false);
  const scanning = ref(false);
  const detailLoading = ref(false);
  const previewLoading = ref(false);
  const initialError = ref<SkillHubError | null>(null);
  const refreshError = ref<SkillHubError | null>(null);
  const operationError = ref<SkillHubError | null>(null);
  const detailError = ref<SkillHubError | null>(null);
  const previewError = ref<SkillHubError | null>(null);
  const lastScanReport = ref<SkillScanReport | null>(null);
  const importPreview = ref<SkillImportPreviewPlan | null>(null);
  const migrationPreview = ref<SkillMigrationPreview | null>(null);
  const importPreviewMode = ref<LocalSkillPreviewMode>("copy");
  const migrations = ref<SkillMigrationSummary[]>([]);
  const migrationListOpen = ref(false);
  const migrationListLoading = ref(false);
  const migrationListError = ref<SkillHubError | null>(null);
  const migrationManaging = ref(false);
  const importPreviewOpen = ref(false);
  const importPreviewLoading = ref(false);
  const importPreviewExpired = ref(false);
  const importPreviewError = ref<SkillHubError | null>(null);
  const importPreviewSourcePath = ref("");
  const importConfirming = ref(false);
  const importConfirmed = ref(false);
  const importConfirmError = ref<SkillHubError | null>(null);
  type SnapshotSelection = { skillId: string; revisionId: string };
  const snapshotRequest = ref<SnapshotSelection | null>(null);
  const snapshotError = ref<
    (SnapshotSelection & { error: SkillHubError }) | null
  >(null);
  const restoreDialog = ref<{
    skillId: string;
    skillName: string;
    revisionId: string;
    operationId: string;
    action: "preview" | "resume" | "rollback";
  } | null>(null);
  const restorePlan = ref<SkillRestorePreview | null>(null);
  const restoreLoading = ref(false);
  const restoreRunning = ref(false);
  const restoreDone = ref(false);
  const restoreError = ref<SkillHubError | null>(null);
  let confirmationKey: string | null = null;
  const busy = computed(
    () =>
      configuring.value ||
      scanning.value ||
      importPreviewLoading.value ||
      importConfirming.value ||
      migrationManaging.value ||
      restoreRunning.value,
  );
  let latestLoadRequest = 0;
  let latestListRequest = 0;
  let latestDetailRequest = 0;
  let latestPreviewRequest = 0;
  let latestImportPreviewRequest = 0;

  async function load(): Promise<void> {
    const request = ++latestLoadRequest;
    const firstLoad = !hasSnapshot.value;
    if (firstLoad) initialLoading.value = true;
    else refreshing.value = true;
    if (firstLoad) initialError.value = null;
    else refreshError.value = null;
    try {
      const nextLibrary = await skillHubApi.getLibrary();
      if (request !== latestLoadRequest) return;
      if (!nextLibrary) {
        latestListRequest += 1;
        latestDetailRequest += 1;
        latestPreviewRequest += 1;
        detailLoading.value = false;
        previewLoading.value = false;
        library.value = null;
        skills.value = [];
        selectedId.value = null;
        detail.value = null;
        preview.value = null;
        hasSnapshot.value = true;
        return;
      }
      const listRequest = ++latestListRequest;
      const nextSkills = await skillHubApi.listSkills({ ...query.value });
      if (request !== latestLoadRequest || listRequest !== latestListRequest)
        return;
      const previousSelection = selectedId.value;
      const nextSelection = nextSkills.some(
        (item) => item.id === previousSelection,
      )
        ? previousSelection
        : (nextSkills[0]?.id ?? null);
      library.value = nextLibrary;
      skills.value = nextSkills;
      selectedId.value = nextSelection;
      hasSnapshot.value = true;
      if (nextSelection) await loadDetail(nextSelection);
      else {
        latestDetailRequest += 1;
        latestPreviewRequest += 1;
        detailLoading.value = false;
        previewLoading.value = false;
        detail.value = null;
        preview.value = null;
      }
    } catch (reason) {
      if (request !== latestLoadRequest) return;
      const error = toSkillHubError(reason);
      if (firstLoad) initialError.value = error;
      else refreshError.value = error;
    } finally {
      if (request === latestLoadRequest) {
        initialLoading.value = false;
        refreshing.value = false;
      }
    }
  }

  async function refreshList(nextQuery?: SkillListQuery): Promise<void> {
    if (nextQuery) query.value = { ...nextQuery };
    if (!library.value) return;
    // A filtered request that starts after a full refresh must own the final
    // collection snapshot, even if the older get-library call resolves later.
    latestLoadRequest += 1;
    const request = ++latestListRequest;
    refreshing.value = true;
    refreshError.value = null;
    try {
      const nextSkills = await skillHubApi.listSkills({ ...query.value });
      if (request !== latestListRequest) return;
      const nextSelection = nextSkills.some(
        (item) => item.id === selectedId.value,
      )
        ? selectedId.value
        : (nextSkills[0]?.id ?? null);
      skills.value = nextSkills;
      selectedId.value = nextSelection;
      if (nextSelection) await loadDetail(nextSelection);
      else {
        latestDetailRequest += 1;
        latestPreviewRequest += 1;
        detailLoading.value = false;
        previewLoading.value = false;
        detail.value = null;
        preview.value = null;
      }
    } catch (reason) {
      if (request === latestListRequest)
        refreshError.value = toSkillHubError(reason);
    } finally {
      if (request === latestListRequest) refreshing.value = false;
    }
  }

  async function loadDetail(id: string): Promise<void> {
    const changingSkill = detail.value?.id !== id;
    selectedId.value = id;
    const request = ++latestDetailRequest;
    latestPreviewRequest += 1;
    previewLoading.value = false;
    detailLoading.value = true;
    detailError.value = null;
    if (changingSkill) detail.value = null;
    preview.value = null;
    previewError.value = null;
    try {
      const nextDetail = await skillHubApi.getSkill(id);
      if (request !== latestDetailRequest || selectedId.value !== id) return;
      detail.value = nextDetail;
    } catch (reason) {
      if (request === latestDetailRequest && selectedId.value === id) {
        detailError.value = toSkillHubError(reason);
      }
    } finally {
      if (request === latestDetailRequest) detailLoading.value = false;
    }
  }

  async function configure(path: string): Promise<void> {
    if (busy.value) return;
    configuring.value = true;
    operationError.value = null;
    try {
      const previousLibraryId = library.value?.id;
      const nextLibrary = await skillHubApi.configureLibrary(path);
      if (nextLibrary.id !== previousLibraryId) {
        latestListRequest += 1;
        latestDetailRequest += 1;
        latestPreviewRequest += 1;
        detailLoading.value = false;
        previewLoading.value = false;
        skills.value = [];
        selectedId.value = null;
        detail.value = null;
        preview.value = null;
      }
      library.value = nextLibrary;
      hasSnapshot.value = true;
      await refreshList();
    } catch (reason) {
      operationError.value = toSkillHubError(reason);
    } finally {
      configuring.value = false;
    }
  }

  async function scan(): Promise<void> {
    if (busy.value || !library.value) return;
    scanning.value = true;
    operationError.value = null;
    try {
      lastScanReport.value = await skillHubApi.scanLibrary();
      await load();
    } catch (reason) {
      const error = toSkillHubError(reason);
      operationError.value = error;
      // A failed scan may have persisted a more specific library status such
      // as missing, permission_denied, or error. Re-query instead of leaving
      // the last healthy status visible.
      await load();
      operationError.value = error;
    } finally {
      scanning.value = false;
    }
  }

  async function previewFile(relativePath: string): Promise<void> {
    if (!selectedId.value) return;
    const skillId = selectedId.value;
    const request = ++latestPreviewRequest;
    previewLoading.value = true;
    previewError.value = null;
    preview.value = null;
    try {
      const nextPreview = await skillHubApi.previewFile(skillId, relativePath);
      if (request === latestPreviewRequest && selectedId.value === skillId) {
        preview.value = nextPreview;
      }
    } catch (reason) {
      if (request === latestPreviewRequest && selectedId.value === skillId) {
        previewError.value = toSkillHubError(reason);
      }
    } finally {
      if (request === latestPreviewRequest) previewLoading.value = false;
    }
  }

  function clearOperationError(): void {
    operationError.value = null;
  }

  async function previewLocalImport(
    path: string,
    mode: LocalSkillPreviewMode = "copy",
  ): Promise<void> {
    if (importConfirming.value) return;
    const request = ++latestImportPreviewRequest;
    const previousToken = importPreview.value?.planToken;
    importPreviewOpen.value = true;
    importPreviewLoading.value = true;
    importPreviewExpired.value = false;
    importPreviewError.value = null;
    importPreviewSourcePath.value = path;
    importPreviewMode.value = mode;
    importPreview.value = null;
    migrationPreview.value = null;
    importConfirmed.value = false;
    importConfirmError.value = null;
    confirmationKey = null;
    if (previousToken) {
      void skillHubApi
        .cancelImportPreview(previousToken)
        .catch(() => undefined);
    }
    try {
      if (mode === "migration") {
        const plan = await skillHubApi.previewLocalMigration(path);
        if (request === latestImportPreviewRequest && importPreviewOpen.value)
          migrationPreview.value = plan;
        return;
      }
      const plan = await skillHubApi.previewLocalImport(path);
      if (request !== latestImportPreviewRequest || !importPreviewOpen.value) {
        await skillHubApi
          .cancelImportPreview(plan.planToken)
          .catch(() => undefined);
        return;
      }
      importPreview.value = plan;
    } catch (reason) {
      if (request === latestImportPreviewRequest && importPreviewOpen.value) {
        importPreviewError.value = toSkillHubError(reason);
      }
    } finally {
      if (request === latestImportPreviewRequest) {
        importPreviewLoading.value = false;
      }
    }
  }

  async function changeImportPreviewMode(
    mode: LocalSkillPreviewMode,
  ): Promise<void> {
    if (
      !importPreviewOpen.value ||
      mode === importPreviewMode.value ||
      confirmationKey
    )
      return;
    await previewLocalImport(importPreviewSourcePath.value, mode);
  }

  async function closeImportPreview(): Promise<void> {
    if (importConfirming.value) return;
    latestImportPreviewRequest += 1;
    const token = importPreview.value?.planToken;
    importPreviewOpen.value = false;
    importPreviewLoading.value = false;
    importPreviewExpired.value = false;
    importPreviewError.value = null;
    importPreviewSourcePath.value = "";
    importPreview.value = null;
    migrationPreview.value = null;
    importConfirmed.value = false;
    importConfirmError.value = null;
    confirmationKey = null;
    if (token) {
      await skillHubApi.cancelImportPreview(token).catch(() => undefined);
    }
  }

  async function expireImportPreview(token: string): Promise<void> {
    // A confirmed request may already have consumed the preview. Keep the
    // same request key available for a retry of that operation.
    if (
      confirmationKey ||
      importPreviewMode.value !== "copy" ||
      importPreview.value?.planToken !== token
    )
      return;
    latestImportPreviewRequest += 1;
    importPreviewLoading.value = false;
    importPreviewExpired.value = true;
    await skillHubApi.cancelImportPreview(token).catch(() => undefined);
  }

  async function confirmImport(): Promise<void> {
    const plan = importPreview.value;
    if (
      !importPreviewOpen.value ||
      importPreviewMode.value !== "copy" ||
      !plan?.canConfirm ||
      plan.classification !== "new" ||
      importPreviewExpired.value ||
      importConfirming.value ||
      importConfirmed.value
    )
      return;
    importConfirming.value = true;
    importConfirmError.value = null;
    try {
      if (!confirmationKey) {
        confirmationKey = Array.from(
          crypto.getRandomValues(new Uint8Array(16)),
          (byte) => byte.toString(16).padStart(2, "0"),
        ).join("");
      }
      await skillHubApi.confirmImport(plan.planToken, confirmationKey);
      importConfirmed.value = true;
      await load();
    } catch (reason) {
      const error = toSkillHubError(reason);
      importConfirmError.value = error;
      if (error.code === "PLAN_EXPIRED" || error.code === "BASE_STALE")
        importPreviewExpired.value = true;
    } finally {
      importConfirming.value = false;
    }
  }

  async function confirmMigration(ownershipConfirmed: boolean): Promise<void> {
    const plan = migrationPreview.value;
    if (
      !ownershipConfirmed ||
      !importPreviewOpen.value ||
      importPreviewMode.value !== "migration" ||
      !plan?.canConfirmMigration ||
      plan.action === "blocked" ||
      importConfirming.value ||
      importConfirmed.value ||
      importPreviewExpired.value
    )
      return;
    importConfirming.value = true;
    importConfirmError.value = null;
    try {
      confirmationKey ??= crypto.randomUUID();
      await skillHubApi.confirmMigration(
        confirmationKey,
        importPreviewSourcePath.value,
        plan.migrationHash,
        true,
      );
      importConfirmed.value = true;
      await load();
    } catch (reason) {
      const error = toSkillHubError(reason);
      importConfirmError.value = error;
      if (error.code === "BASE_STALE" || error.code === "MIGRATION_ENDED")
        importPreviewExpired.value = true;
    } finally {
      importConfirming.value = false;
    }
  }

  async function loadMigrations(): Promise<void> {
    if (migrationListLoading.value) return;
    migrationListLoading.value = true;
    migrationListError.value = null;
    try {
      migrations.value = await skillHubApi.listMigrations();
    } catch (reason) {
      migrations.value = [];
      migrationListError.value = toSkillHubError(reason);
    } finally {
      migrationListLoading.value = false;
    }
  }

  async function openMigrationList(): Promise<void> {
    if (busy.value) return;
    migrationListOpen.value = true;
    await loadMigrations();
  }

  function closeMigrationList(): void {
    if (!migrationManaging.value) migrationListOpen.value = false;
  }

  async function manageMigration(
    id: string,
    action: SkillMigrationAction,
  ): Promise<void> {
    if (
      !migrationListOpen.value ||
      migrationManaging.value ||
      migrationListLoading.value ||
      !migrations.value.some((entry) => entry.id === id)
    )
      return;
    migrationManaging.value = true;
    let failure: SkillHubError | null = null;
    try {
      await skillHubApi.manageMigration(id, action);
    } catch (reason) {
      failure = toSkillHubError(reason);
    } finally {
      await loadMigrations();
      if (failure) migrationListError.value = failure;
      await load();
      migrationManaging.value = false;
    }
  }

  async function saveSnapshot(
    skillId: string,
    revisionId: string,
  ): Promise<void> {
    if (
      snapshotRequest.value ||
      detail.value?.id !== skillId ||
      detail.value.currentRevisionId !== revisionId ||
      !detail.value.canCreateSnapshot
    )
      return;
    snapshotRequest.value = { skillId, revisionId };
    snapshotError.value = null;
    try {
      await skillHubApi.saveSnapshot(skillId, revisionId);
      if (selectedId.value === skillId) await loadDetail(skillId);
    } catch (reason) {
      snapshotError.value = {
        skillId,
        revisionId,
        error: toSkillHubError(reason),
      };
    } finally {
      snapshotRequest.value = null;
    }
  }

  function closeRestore(): void {
    if (restoreRunning.value) return;
    restoreDialog.value = null;
    restorePlan.value = null;
    restoreLoading.value = false;
    restoreDone.value = false;
    restoreError.value = null;
  }

  watch(selectedId, (id) => {
    if (id !== restoreDialog.value?.skillId) closeRestore();
  });

  async function previewRestore(
    skillId: string,
    revisionId: string,
  ): Promise<void> {
    const selected = detail.value;
    if (
      restoreDialog.value ||
      snapshotRequest.value ||
      busy.value ||
      selected?.id !== skillId ||
      !selected.canCreateSnapshot ||
      selected.status !== "valid" ||
      selected.pendingRestore ||
      selected.currentRevisionId === revisionId ||
      !selected.revisions.some(
        (revision) =>
          revision.id === revisionId && revision.snapshotCreatedAt != null,
      )
    )
      return;

    const operationId = crypto.randomUUID();
    restoreDialog.value = {
      skillId,
      skillName: selected.name ?? selected.folder,
      revisionId,
      operationId,
      action: "preview",
    };
    restoreLoading.value = true;
    try {
      const plan = await skillHubApi.previewRestore(skillId, revisionId);
      if (restoreDialog.value?.operationId !== operationId) return;
      if (
        plan.skillId !== skillId ||
        plan.targetRevisionId !== revisionId ||
        plan.currentRevisionId !== selected.currentRevisionId
      ) {
        restoreError.value = {
          code: "BASE_STALE",
          message: "Skill 当前版本已变化，请重新预览。",
        };
        return;
      }
      restorePlan.value = plan;
    } catch (reason) {
      if (restoreDialog.value?.operationId === operationId)
        restoreError.value = toSkillHubError(reason);
    } finally {
      if (restoreDialog.value?.operationId === operationId)
        restoreLoading.value = false;
    }
  }

  function reviewPendingRestore(skillId: string, rollback: boolean): void {
    const selected = detail.value;
    const pending = selected?.pendingRestore;
    if (
      restoreDialog.value ||
      snapshotRequest.value ||
      busy.value ||
      selected?.id !== skillId ||
      !selected.canCreateSnapshot ||
      !pending ||
      (!rollback && pending.rollbackRequested)
    )
      return;
    restoreDialog.value = {
      skillId,
      skillName: selected.name ?? selected.folder,
      revisionId: rollback
        ? pending.beforeRevisionId
        : pending.targetRevisionId,
      operationId: pending.operationId,
      action: rollback ? "rollback" : "resume",
    };
  }

  async function confirmRestore(): Promise<void> {
    const request = restoreDialog.value;
    const plan = restorePlan.value;
    if (
      !request ||
      restoreRunning.value ||
      restoreDone.value ||
      restoreLoading.value ||
      selectedId.value !== request.skillId ||
      (request.action === "preview" && !plan) ||
      restoreError.value?.code === "BASE_STALE"
    )
      return;
    restoreRunning.value = true;
    restoreError.value = null;
    try {
      if (request.action === "preview" && plan) {
        await skillHubApi.confirmRestore(
          request.skillId,
          request.revisionId,
          plan.planHash,
          request.operationId,
        );
      } else {
        await skillHubApi.settleRestore(
          request.skillId,
          request.operationId,
          request.action === "rollback",
        );
      }
      restoreDone.value = true;
      await load();
    } catch (reason) {
      restoreError.value = toSkillHubError(reason);
      if (selectedId.value === request.skillId)
        await loadDetail(request.skillId);
    } finally {
      restoreRunning.value = false;
    }
  }

  return {
    library,
    skills,
    selectedId,
    detail,
    preview,
    query,
    hasSnapshot,
    initialLoading,
    refreshing,
    configuring,
    scanning,
    detailLoading,
    previewLoading,
    initialError,
    refreshError,
    operationError,
    detailError,
    previewError,
    lastScanReport,
    importPreview,
    migrationPreview,
    migrations,
    migrationListOpen,
    migrationListLoading,
    migrationListError,
    migrationManaging,
    importPreviewMode,
    importPreviewOpen,
    importPreviewLoading,
    importPreviewExpired,
    importPreviewError,
    importPreviewSourcePath,
    importConfirming,
    importConfirmed,
    importConfirmError,
    snapshotRequest,
    snapshotError,
    restoreDialog,
    restorePlan,
    restoreLoading,
    restoreRunning,
    restoreDone,
    restoreError,
    busy,
    load,
    refreshList,
    loadDetail,
    configure,
    scan,
    previewFile,
    previewLocalImport,
    changeImportPreviewMode,
    closeImportPreview,
    expireImportPreview,
    confirmImport,
    confirmMigration,
    openMigrationList,
    closeMigrationList,
    loadMigrations,
    manageMigration,
    saveSnapshot,
    previewRestore,
    reviewPendingRestore,
    confirmRestore,
    closeRestore,
    clearOperationError,
  };
});
