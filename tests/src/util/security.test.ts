import { describe, expect, it } from "vitest";
import { parseIcons, withIcon } from "../../../src/util/customIcons";
import { nameTest } from "../../../src/util/selectGroup";
import { mobileUpdateDownloadUrl } from "../../../src/components/UpdatesPanel";

describe("security regressions", () => {
  it("matches pathological wildcard patterns in linear time without backtracking ReDoS", () => {
    const test = nameTest("a*a*a*a*a*a*a*a*a*a*b", false, false);
    expect(test).not.toBeNull();
    const t0 = performance.now();
    expect(test!("a".repeat(80) + "c")).toBe(false);
    expect(test!("a".repeat(80) + "b")).toBe(true);
    expect(performance.now() - t0).toBeLessThan(100);
  });

  it("rejects overly long regex patterns in selectGroup", () => {
    expect(nameTest("a".repeat(300), true, false)).toBeNull();
  });

  it("blocks base64 SVG data URIs and prototype keys in customIcons", () => {
    const svgB64 = "data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+PC9zdmc+";
    const parsed = parseIcons(
      JSON.stringify({
        "ext:png": { img: "data:image/png;base64,iVBORw0KGgo=" },
        "ext:svg": { img: svgB64 },
        __proto__: { app: "folder" },
        constructor: { app: "folder" },
        prototype: { app: "folder" },
      }),
    );
    expect(parsed["ext:png"]).toEqual({ img: "data:image/png;base64,iVBORw0KGgo=" });
    expect(parsed["ext:svg"]).toBeUndefined();
    expect(Object.prototype.hasOwnProperty.call(parsed, "__proto__")).toBe(false);
    expect(Object.prototype.hasOwnProperty.call(parsed, "constructor")).toBe(false);
    expect(Object.prototype.hasOwnProperty.call(parsed, "prototype")).toBe(false);
    expect(withIcon("", "__proto__", { app: "folder" })).toBe("");
  });

  it("enforces https and valid owner/repo in mobileUpdateDownloadUrl", () => {
    const httpInfo = {
      status: "available" as const,
      version: "1.0.0",
      sha: "abc",
      latest: {
        source: "release" as const,
        version: "2.0.0",
        runId: 0,
        artifactId: 0,
        sha: "def",
        branch: "main",
        createdAt: "",
        size: 10,
        name: "app.apk",
        downloadUrl: "http://evil.example/app.apk",
      },
      ready: null,
      failed: null,
      message: "",
      tokenSet: false,
      lastCheck: 0,
    };
    expect(mobileUpdateDownloadUrl(httpInfo, "owner/../../evil")).toBe(
      "https://github.com/enVIdPluginSuite/file-explorer/releases/latest",
    );
    expect(mobileUpdateDownloadUrl(httpInfo, "valid-owner/valid.repo")).toBe(
      "https://github.com/valid-owner/valid.repo/releases/latest",
    );
    const httpsInfo = {
      ...httpInfo,
      latest: { ...httpInfo.latest, downloadUrl: "https://github.com/o/r/releases/download/v2/app.apk" },
    };
    expect(mobileUpdateDownloadUrl(httpsInfo, "valid/repo")).toBe(
      "https://github.com/o/r/releases/download/v2/app.apk",
    );
  });
});
