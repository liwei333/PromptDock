// @ts-expect-error -- Vitest executes with Node while the app tsconfig intentionally excludes Node globals.
import { readFileSync } from "node:fs";
// @ts-expect-error -- Vitest executes with Node while the app tsconfig intentionally excludes Node globals.
import { resolve } from "node:path";

import { describe, expect, it } from "vitest";

const globalCss = readFileSync(resolve("src/styles/global.css"), "utf8");
const mainWindow = readFileSync(resolve("src/windows/MainWindow.vue"), "utf8");
const page = readFileSync(
  resolve("src/features/skill-hub/SkillHubPage.vue"),
  "utf8",
);
const detail = readFileSync(
  resolve("src/features/skill-hub/components/SkillHubDetailPane.vue"),
  "utf8",
);
const importPreview = readFileSync(
  resolve("src/features/skill-hub/components/SkillImportPreviewDialog.vue"),
  "utf8",
);
const featureSources = [
  page,
  detail,
  importPreview,
  readFileSync(resolve("src/features/skill-hub/api.ts"), "utf8"),
  readFileSync(resolve("src/features/skill-hub/store.ts"), "utf8"),
].join("\n");

describe("Skill Hub A1 static UI contract", () => {
  it("keeps one shared rail and a viewport-bounded fixed list/detail workbench", () => {
    expect(mainWindow.match(/<WorkbenchIconRail\b/g)).toHaveLength(1);
    expect(mainWindow).toContain(
      "v-show=\"!home && activeModule === 'prompts'\"",
    );
    expect(mainWindow).toContain(
      "v-if=\"!home && activeModule === 'skill-hub'\"",
    );
    expect(globalCss).toMatch(
      /\.skill-hub-main-area\s*\{[^}]*grid-template-rows:\s*auto auto minmax\(0, 1fr\)/s,
    );
    expect(globalCss).toMatch(
      /\.skill-library-workbench\s*\{[^}]*grid-template-columns:\s*minmax\(320px, 41fr\) minmax\(430px, 59fr\)/s,
    );
    expect(globalCss).toMatch(
      /@media \(max-width: 1180px\)[\s\S]*?\.skill-library-workbench\s*\{[^}]*grid-template-columns:/s,
    );
    expect(globalCss).toMatch(
      /\.skill-import-dialog\s*\{[^}]*width:\s*min\(880px, calc\(100vw - 32px\)\)[^}]*max-height:\s*calc\(100vh - 32px\)/s,
    );
  });

  it("contains no executable HTML rendering, browser persistence, or network client", () => {
    expect(featureSources).not.toMatch(/v-html/);
    expect(featureSources).not.toMatch(/localStorage|sessionStorage/);
    expect(featureSources).not.toMatch(
      /\bfetch\s*\(|\baxios\b|new\s+WebSocket|new\s+EventSource/,
    );
    expect(detail).toContain("<pre>{{ preview.content }}</pre>");
  });
});
