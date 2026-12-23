import { afterEach, describe, expect, it } from "vitest";
import {
  configureFormat,
  extensionOf,
  formatCount,
  formatDate,
  formatDuration,
  formatEta,
  formatMemory,
  formatSize,
  kindOf,
  shortVersion,
  steadyFraction,
  typeLabel,
} from "../../../src/util/format";

afterEach(() => {
  configureFormat({ units: "decimal", dates: "system", clock: "auto" });
});

describe("formatting utilities", () => {
  it("formats decimal and binary byte units accurately", () => {
    configureFormat({ units: "decimal", dates: "system", clock: "auto" });
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(1500)).toBe("1.50 KB");
    expect(formatMemory(16 * 1024 ** 3)).toBe("16 GB");

    configureFormat({ units: "binary", dates: "system", clock: "auto" });
    expect(formatSize(1024)).toBe("1.00 KiB");
    expect(formatMemory(16 * 1024 ** 3)).toBe("16 GiB");
    expect(formatSize(-1)).toBe("");
  });

  it("formats dates, durations, ETAs, counts, and monotonic fractions", () => {
    configureFormat({ units: "decimal", dates: "iso", clock: "24" });
    const sample = new Date(2026, 4, 9, 14, 5).getTime();
    expect(formatDate(sample)).toBe("2026-05-09 14:05");
    expect(formatDate(null)).toBe("");

    expect(formatDuration(45)).toBe("45 sec");
    expect(formatDuration(125)).toBe("2 min 5 sec");
    expect(formatDuration(7500)).toBe("2 h 5 min");

    expect(formatEta(null)).toContain("Calculating");
    expect(formatEta(0.4)).toBe("Almost done");
    expect(formatCount(12345.4)).toBe("12,345");

    expect(steadyFraction(0.5, { phase: "running", fraction: 0.3 })).toBe(0.5);
    expect(steadyFraction(0.5, { phase: "done", fraction: 0.9 })).toBe(1);
  });

  it("classifies extensions, kinds, labels, and short versions", () => {
    expect(extensionOf("archive.tar.gz")).toBe("gz");
    expect(extensionOf("README")).toBe("");
    expect(kindOf("photo.PNG", false)).toBe("image");
    expect(kindOf("main.rs", false)).toBe("code");
    expect(kindOf("folder", true)).toBe("folder");
    expect(typeLabel("src", true)).toBe("File folder");
    expect(typeLabel("report.pdf", false)).toBe("PDF File");
    expect(shortVersion("44.0.0")).toBe("44.0");
    expect(shortVersion("42.3.1")).toBe("42.3.1");
  });
});
