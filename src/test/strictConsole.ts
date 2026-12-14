import { afterEach, beforeEach, vi } from "vitest";

let warnSpy: ReturnType<typeof vi.spyOn> | null = null;
let errorSpy: ReturnType<typeof vi.spyOn> | null = null;
let allowedMessages = 0;

/**
 * Allows a single test to expect intentional `console.warn`/`console.error`
 * calls without triggering the zero-warning suite failure.
 */
export function allowConsoleMessages(count = 1): void {
  allowedMessages += Math.max(0, count);
}

beforeEach(() => {
  allowedMessages = 0;
  warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
  errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  const warnings = warnSpy ? warnSpy.mock.calls.length : 0;
  const errors = errorSpy ? errorSpy.mock.calls.length : 0;
  const samples = [
    ...(warnSpy?.mock.calls ?? []).map((args: unknown[]) => `warn: ${args.map(String).join(" ")}`),
    ...(errorSpy?.mock.calls ?? []).map((args: unknown[]) => `error: ${args.map(String).join(" ")}`),
  ];

  warnSpy?.mockRestore();
  errorSpy?.mockRestore();
  warnSpy = null;
  errorSpy = null;

  const total = warnings + errors;
  if (total > allowedMessages) {
    throw new Error(
      `Unexpected console warning/error (${total} emitted, ${allowedMessages} allowed):\n${samples.join("\n")}`,
    );
  }
});
