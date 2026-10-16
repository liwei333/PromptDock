export type SkillHubErrorCode =
  | "ROOT_UNVERIFIED"
  | "PATH_ESCAPE"
  | "ENTRY_MISSING"
  | "SKILL_INVALID"
  | "SKILL_NAME_CONFLICT"
  | "CONTENT_UPDATING"
  | "FILE_TOO_LARGE"
  | "FILE_LIMIT_EXCEEDED"
  | "PERMISSION_DENIED"
  | "SYMLINK_UNSUPPORTED"
  | "PREVIEW_UNAVAILABLE"
  | "NOT_FOUND"
  | "DATABASE_ERROR"
  | "UNKNOWN_ERROR";

export type SkillHubError = {
  code: SkillHubErrorCode | string;
  message: string;
  retryable?: boolean;
  operationId?: string;
  safeDetails?: unknown;
};

export type SkillLibraryStatus =
  "ready" | "missing" | "permission_denied" | "error" | "scanning";

export type SkillStatus =
  "valid" | "invalid" | "conflict" | "missing" | "updating";

export type SkillListQuery = {
  keyword?: string;
  statuses?: SkillStatus[];
};

export type SkillLibrary = {
  id: string;
  displayPath: string;
  canonicalPath: string;
  identity: string;
  status: SkillLibraryStatus;
  errorCode: string | null;
  errorMessage: string | null;
  validatedAt: number;
  lastSuccessfulScanAt: number | null;
  updatedAt: number;
};

export type SkillSummary = {
  id: string;
  folder: string;
  name: string | null;
  description: string | null;
  status: SkillStatus;
  errorCode: string | null;
  errorMessage: string | null;
  currentRevisionId: string | null;
  updatedAt: number;
};

export type SkillRevision = {
  id: string;
  manifestHash: string;
  origin: string;
  createdAt: number;
};

export type SkillFile = {
  relativePath: string;
  sha256: string;
  sizeBytes: number;
  executable: boolean;
  kind: string;
  previewable: boolean;
};

export type SkillDetail = {
  id: string;
  libraryId: string;
  folder: string;
  name: string | null;
  description: string | null;
  metadata: unknown;
  status: SkillStatus;
  errorCode: string | null;
  errorMessage: string | null;
  currentRevisionId: string | null;
  currentManifestHash: string | null;
  currentFiles: SkillFile[];
  revisions: SkillRevision[];
  firstSeenAt: number;
  lastSeenAt: number;
  updatedAt: number;
};

export type SkillScanReport = {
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
};

export type SkillFilePreview = {
  skillId: string;
  relativePath: string;
  sha256: string;
  sizeBytes: number;
  content: string;
};

export type SkillHubChangeEvent = {
  action: "configured" | "scanned" | string;
  libraryId: string;
  jobId?: string | null;
};
