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
  | "PLAN_EXPIRED"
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
  snapshotCreatedAt?: number | null;
};

export type SkillFile = {
  relativePath: string;
  sha256: string;
  sizeBytes: number;
  executable: boolean;
  kind: string;
  previewable: boolean;
};

export type SkillRestorePreview = {
  skillId: string;
  currentRevisionId: string;
  targetRevisionId: string;
  currentManifestHash: string;
  targetManifestHash: string;
  planHash: string;
  added: string[];
  modified: string[];
  removed: string[];
};

export type PendingSkillRestore = {
  operationId: string;
  beforeRevisionId: string;
  targetRevisionId: string;
  rollbackRequested: boolean;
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
  canCreateSnapshot?: boolean;
  pendingRestore?: PendingSkillRestore | null;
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

export type SkillImportClassification =
  | "new"
  | "duplicate_content"
  | "name_conflict"
  | "folder_conflict"
  | "already_managed";

export type SkillImportSource = {
  displayPath: string;
  canonicalPath: string;
  identity: string;
  folder: string;
  name: string | null;
  description: string | null;
  manifestHash: string;
  fileCount: number;
  totalBytes: number;
  files: SkillFile[];
  metadata: unknown;
};

export type SkillImportTarget = {
  proposedFolder: string;
  existingSkillId: string | null;
  existingFolder: string | null;
  existingManifestHash: string | null;
};

export type SkillImportOwnership = {
  source: "external" | "managed" | string;
  target: "unoccupied" | "managed" | "occupied" | string;
  reason: string;
};

export type SkillImportDiffEntry = {
  relativePath: string;
  sourceSha256: string | null;
  targetSha256: string | null;
  sourceSizeBytes: number | null;
  targetSizeBytes: number | null;
  sourceExecutable: boolean | null;
  targetExecutable: boolean | null;
  sourceKind: string | null;
  targetKind: string | null;
  sourcePreviewable: boolean | null;
  targetPreviewable: boolean | null;
};

export type SkillImportDiff = {
  added: SkillImportDiffEntry[];
  modified: SkillImportDiffEntry[];
  removed: SkillImportDiffEntry[];
};

type SkillLocalPreview = {
  planHash: string;
  source: SkillImportSource;
  classification: SkillImportClassification;
  target: SkillImportTarget;
  ownership: SkillImportOwnership;
  diff: SkillImportDiff;
  warnings: string[];
  libraryId: string;
  libraryIdentity: string;
  baselineHash: string;
};

export type SkillImportPreviewPlan = SkillLocalPreview & {
  planToken: string;
  canConfirm?: boolean;
  expiresAt: number;
};

export type SkillMigrationPreview = SkillLocalPreview & {
  canConfirmMigration?: boolean;
  migrationHash: string;
  action: "publish_new" | "reuse_existing" | "blocked";
  blockReason: string | null;
  sourceParentPath: string | null;
  sourceParentIdentity: string | null;
  targetIdentity: string | null;
  requiresOwnershipConfirmation: boolean;
};

export type LocalSkillPreviewMode = "copy" | "migration";

export type ConfirmSkillImportResult = {
  operationId: string;
};

export type CancelSkillImportPreviewResult = {
  cancelled: boolean;
};

export type SkillMigrationAction = "resume" | "restore" | "end";

export type SkillMigrationSummary = {
  id: string;
  sourcePath: string | null;
  archivePath?: string | null;
  state:
    | "approved"
    | "central_verified"
    | "prepared"
    | "archived"
    | "restoring"
    | "restored";
  currentLibrary: boolean;
};

export interface SkillRelocationPlan {
  libraryId: string;
  originalPath: string;
  destinationParent: string;
  destinationPath: string;
  planHash: string;
  crossVolume?: {
    fileCount: number;
    directoryCount: number;
    totalBytes: number;
  };
}

export interface SkillRelocationStatus {
  supported: boolean;
  pending:
    (SkillRelocationPlan & { id: string; rollbackRequested: boolean }) | null;
}

export interface CodexRoot {
  id: string;
  workspaceId: string;
  agentId: string;
  canonicalPath: string;
  rootIdentity: string;
  status: "candidate";
  evidence: "directory_readable";
  adapterVersion: number;
  verifiedAt: number;
}

export interface CodexWorkspace {
  id: string;
  canonicalPath: string | null;
  identity: string | null;
}

export interface CodexInstallation {
  agentId: string;
  selectedPath: string;
  canonicalPath: string | null;
  bundleIdentity: string | null;
  executableIdentity: string | null;
  status: "supported" | "unsupported" | "failed";
  evidence: string;
  version: string | null;
  versionEvidence: string | null;
  adapterVersion: number;
  verifiedAt: number;
}

export interface CodexRegistry {
  registrationSupported: boolean;
  roots: CodexRoot[];
  workspaces: CodexWorkspace[];
  installations: CodexInstallation[];
}
