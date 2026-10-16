import { defineStore } from "pinia";
import { computed, ref } from "vue";

import { skillHubApi, toSkillHubError } from "./api";
import type {
  SkillDetail,
  SkillFilePreview,
  SkillHubError,
  SkillLibrary,
  SkillListQuery,
  SkillScanReport,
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
  const busy = computed(() => configuring.value || scanning.value);
  let latestLoadRequest = 0;
  let latestListRequest = 0;
  let latestDetailRequest = 0;
  let latestPreviewRequest = 0;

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
    busy,
    load,
    refreshList,
    loadDetail,
    configure,
    scan,
    previewFile,
    clearOperationError,
  };
});
