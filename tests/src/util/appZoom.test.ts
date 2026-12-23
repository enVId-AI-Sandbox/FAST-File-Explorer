import { describe, expect, it, afterEach } from "vitest";
import { getAppZoom, toZoomCss } from "../../../src/util/appZoom";

describe("appZoom coordinate conversion", () => {
  const originalDocument = globalThis.document;

  afterEach(() => {
    if (originalDocument === undefined) {
      delete (globalThis as { document?: Document }).document;
    } else {
      globalThis.document = originalDocument;
    }
  });

  it("defaults to 1 when document is unavailable or unscaled", () => {
    expect(getAppZoom()).toBe(1);
    expect(toZoomCss(240)).toBe(240);
  });

  it("reads --app-zoom or style.zoom and divides visual viewport coordinates", () => {
    const props = new Map<string, string>([["--app-zoom", "0.75"]]);
    (globalThis as unknown as { document: unknown }).document = {
      documentElement: {
        style: {
          zoom: "0.75",
          getPropertyValue: (k: string) => props.get(k) ?? "",
        },
      },
    };
    expect(getAppZoom()).toBe(0.75);
    expect(toZoomCss(300)).toBe(400);

    props.set("--app-zoom", "1.5");
    expect(getAppZoom()).toBe(1.5);
    expect(toZoomCss(300)).toBe(200);
  });

  it("falls back safely on invalid zoom strings", () => {
    (globalThis as unknown as { document: unknown }).document = {
      documentElement: {
        style: {
          zoom: "0",
          getPropertyValue: () => "not-a-number",
        },
      },
    };
    expect(getAppZoom()).toBe(1);
    expect(toZoomCss(150, 0.5)).toBe(300);
  });
});
