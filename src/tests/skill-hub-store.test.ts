import { createPinia, setActivePinia } from "pinia";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  SkillDetail,
  SkillLibrary,
  SkillSummary,
} from "@/features/skill-hub/types";

const { skillHubApi } = vi.hoisted(() => ({
  skillHubApi: {
    getLibrary: vi.fn(),
    configureLibrary: vi.fn(),
    scanLibrary: vi.fn(),
    listSkills: vi.fn(),
    getSkill: vi.fn(),
    previewFile: vi.fn(),
  },
}));

vi.mock("@/features/skill-hub/api", async (importOriginal) => {
  const original =
    await importOriginal<typeof import("@/features/skill-hub/api")>();
  return { ...original, skillHubApi };
});

import { useSkillHubStore } from "@/features/skill-hub/store";

const library: SkillLibrary = {
  id: "library-1",
  displayPath: "/tmp/skills",
  canonicalPath: "/private/tmp/skills",
  identity: "dev:ino",
  status: "ready",
  errorCode: null,
  errorMessage: null,
  validatedAt: 10,
  lastSuccessfulScanAt: 20,
  updatedAt: 20,
};

const skill = (id: string): SkillSummary => ({
  id,
  folder: `folder-${id}`,
  name: `Skill ${id}`,
  description: `Description ${id}`,
  status: "valid",
  errorCode: null,
  errorMessage: null,
  currentRevisionId: `revision-${id}`,
  updatedAt: 20,
});

const detail = (id: string): SkillDetail => ({
  ...skill(id),
  libraryId: "library-1",
  metadata: { name: `Skill ${id}` },
  currentManifestHash: `hash-${id}`,
  currentFiles: [],
  revisions: [],
  firstSeenAt: 10,
  lastSeenAt: 20,
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  return { promise, reject, resolve };
}

describe("Skill Hub store", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
    skillHubApi.getLibrary.mockResolvedValue(library);
    skillHubApi.listSkills.mockResolvedValue([skill("one"), skill("two")]);
    skillHubApi.getSkill.mockImplementation(async (id: string) => detail(id));
  });

  it("loads a real snapshot and keeps a stable selection", async () => {
    const store = useSkillHubStore();
    await store.load();

    expect(store.library).toEqual(library);
    expect(store.skills.map(({ id }) => id)).toEqual(["one", "two"]);
    expect(store.selectedId).toBe("one");
    expect(store.detail?.id).toBe("one");
    expect(store.initialLoading).toBe(false);
    expect(store.hasSnapshot).toBe(true);

    store.selectedId = "two";
    await store.refreshList();
    expect(store.selectedId).toBe("two");
  });

  it("keeps the last successful library, list, selection and detail when refresh fails", async () => {
    const store = useSkillHubStore();
    await store.load();
    store.selectedId = "two";
    await store.loadDetail("two");
    skillHubApi.getLibrary.mockRejectedValueOnce({
      code: "PERMISSION_DENIED",
      message: "denied",
    });

    await store.load();

    expect(store.library).toEqual(library);
    expect(store.skills).toHaveLength(2);
    expect(store.selectedId).toBe("two");
    expect(store.detail?.id).toBe("two");
    expect(store.refreshError).toEqual({
      code: "PERMISSION_DENIED",
      message: "denied",
    });
    expect(store.initialError).toBeNull();
  });

  it("uses last-request-wins for list and detail responses", async () => {
    const store = useSkillHubStore();
    store.library = library;
    const oldList = deferred<SkillSummary[]>();
    const newList = deferred<SkillSummary[]>();
    skillHubApi.listSkills
      .mockReturnValueOnce(oldList.promise)
      .mockReturnValueOnce(newList.promise);

    const first = store.refreshList({ keyword: "old", statuses: [] });
    const second = store.refreshList({ keyword: "new", statuses: ["valid"] });
    newList.resolve([skill("new")]);
    await second;
    oldList.resolve([skill("old")]);
    await first;
    expect(store.skills.map(({ id }) => id)).toEqual(["new"]);
    expect(skillHubApi.listSkills).toHaveBeenLastCalledWith({
      keyword: "new",
      statuses: ["valid"],
    });

    const oldDetail = deferred<SkillDetail>();
    const newDetail = deferred<SkillDetail>();
    skillHubApi.getSkill
      .mockReturnValueOnce(oldDetail.promise)
      .mockReturnValueOnce(newDetail.promise);
    const firstDetail = store.loadDetail("old");
    const secondDetail = store.loadDetail("new");
    newDetail.resolve(detail("new"));
    await secondDetail;
    oldDetail.resolve(detail("old"));
    await firstDetail;
    expect(store.detail?.id).toBe("new");
  });

  it("coordinates event-style full loads with in-flight filtered list requests", async () => {
    const store = useSkillHubStore();
    store.library = library;
    const filtered = deferred<SkillSummary[]>();
    const fullRefresh = deferred<SkillSummary[]>();
    skillHubApi.listSkills
      .mockReturnValueOnce(filtered.promise)
      .mockReturnValueOnce(fullRefresh.promise);

    const first = store.refreshList({ keyword: "stale" });
    const second = store.load();
    await Promise.resolve();
    fullRefresh.resolve([skill("fresh")]);
    await second;
    filtered.resolve([skill("stale")]);
    await first;

    expect(store.skills.map(({ id }) => id)).toEqual(["fresh"]);
    expect(store.selectedId).toBe("fresh");
  });

  it("keeps a newer filtered request when an older full load is still reading the library", async () => {
    const store = useSkillHubStore();
    store.library = library;
    store.hasSnapshot = true;
    const staleLibrary = deferred<SkillLibrary | null>();
    const filtered = deferred<SkillSummary[]>();
    skillHubApi.getLibrary.mockReturnValueOnce(staleLibrary.promise);
    skillHubApi.listSkills.mockReturnValueOnce(filtered.promise);

    const olderLoad = store.load();
    const newerFilter = store.refreshList({ keyword: "newest" });
    filtered.resolve([skill("filtered")]);
    await newerFilter;
    staleLibrary.resolve(library);
    await olderLoad;

    expect(store.skills.map(({ id }) => id)).toEqual(["filtered"]);
    expect(skillHubApi.listSkills).toHaveBeenCalledOnce();
  });

  it("exposes configure and scan separately and blocks duplicate submissions", async () => {
    const store = useSkillHubStore();
    const configuring = deferred<SkillLibrary>();
    skillHubApi.configureLibrary.mockReturnValue(configuring.promise);
    const firstConfigure = store.configure("/tmp/skills");
    const duplicateConfigure = store.configure("/tmp/other");
    expect(skillHubApi.configureLibrary).toHaveBeenCalledOnce();
    configuring.resolve(library);
    await Promise.all([firstConfigure, duplicateConfigure]);

    const scanning = deferred<{
      jobId: string;
      validCount: number;
      invalidCount: number;
      conflictCount: number;
      missingCount: number;
      updatingCount: number;
      excludedCount: number;
      changedCount: number;
      unchangedCount: number;
      scannedAt: number;
    }>();
    skillHubApi.scanLibrary.mockReturnValue(scanning.promise);
    const firstScan = store.scan();
    const duplicateScan = store.scan();
    expect(skillHubApi.scanLibrary).toHaveBeenCalledOnce();
    scanning.resolve({
      jobId: "job-1",
      validCount: 2,
      invalidCount: 0,
      conflictCount: 0,
      missingCount: 0,
      updatingCount: 0,
      excludedCount: 0,
      changedCount: 2,
      unchangedCount: 0,
      scannedAt: 30,
    });
    await Promise.all([firstScan, duplicateScan]);
    expect(store.scanning).toBe(false);
    expect(store.lastScanReport?.jobId).toBe("job-1");
  });

  it("distinguishes an initial load failure from a later recoverable retry", async () => {
    const store = useSkillHubStore();
    skillHubApi.getLibrary.mockRejectedValueOnce({
      code: "DATABASE_ERROR",
      message: "database unavailable",
    });

    await store.load();
    expect(store.hasSnapshot).toBe(false);
    expect(store.initialError).toEqual({
      code: "DATABASE_ERROR",
      message: "database unavailable",
    });
    expect(store.refreshError).toBeNull();

    await store.load();
    expect(store.hasSnapshot).toBe(true);
    expect(store.library).toEqual(library);
    expect(store.initialError).toBeNull();
  });

  it("uses last-request-wins for file previews", async () => {
    const store = useSkillHubStore();
    await store.load();
    const oldPreview = deferred<{
      skillId: string;
      relativePath: string;
      sha256: string;
      sizeBytes: number;
      content: string;
    }>();
    const newPreview = deferred<{
      skillId: string;
      relativePath: string;
      sha256: string;
      sizeBytes: number;
      content: string;
    }>();
    skillHubApi.previewFile
      .mockReturnValueOnce(oldPreview.promise)
      .mockReturnValueOnce(newPreview.promise);

    const first = store.previewFile("old.md");
    const second = store.previewFile("new.md");
    newPreview.resolve({
      skillId: "one",
      relativePath: "new.md",
      sha256: "new",
      sizeBytes: 3,
      content: "new",
    });
    await second;
    oldPreview.resolve({
      skillId: "one",
      relativePath: "old.md",
      sha256: "old",
      sizeBytes: 3,
      content: "old",
    });
    await first;

    expect(store.preview?.relativePath).toBe("new.md");
    expect(store.preview?.content).toBe("new");
  });

  it("clears stale preview loading when selection invalidates an in-flight preview", async () => {
    const store = useSkillHubStore();
    await store.load();
    const stalePreview = deferred<{
      skillId: string;
      relativePath: string;
      sha256: string;
      sizeBytes: number;
      content: string;
    }>();
    skillHubApi.previewFile.mockReturnValueOnce(stalePreview.promise);

    const previewRequest = store.previewFile("old.md");
    expect(store.previewLoading).toBe(true);
    await store.loadDetail("two");
    expect(store.previewLoading).toBe(false);

    stalePreview.resolve({
      skillId: "one",
      relativePath: "old.md",
      sha256: "old",
      sizeBytes: 3,
      content: "old",
    });
    await previewRequest;
    expect(store.preview).toBeNull();
    expect(store.previewLoading).toBe(false);
  });

  it("re-queries the persisted library status after a failed scan", async () => {
    const store = useSkillHubStore();
    await store.load();
    skillHubApi.scanLibrary.mockRejectedValueOnce({
      code: "ENTRY_MISSING",
      message: "root moved",
    });
    skillHubApi.getLibrary.mockResolvedValueOnce({
      ...library,
      status: "missing",
      errorCode: "ENTRY_MISSING",
      errorMessage: "root moved",
    });

    await store.scan();

    expect(store.library?.status).toBe("missing");
    expect(store.operationError).toEqual({
      code: "ENTRY_MISSING",
      message: "root moved",
    });
    expect(store.scanning).toBe(false);
  });
});
