import { afterEach, beforeEach, vi } from "vitest";

type NodeProcessHooks = {
  on?: (event: string, listener: (...args: unknown[]) => void) => void;
  off?: (event: string, listener: (...args: unknown[]) => void) => void;
  stderr?: { write?: (chunk: string) => boolean };
};

let warnSpy: ReturnType<typeof vi.spyOn> | null = null;
let errorSpy: ReturnType<typeof vi.spyOn> | null = null;
let allowedMessages = 0;
let strictErrors: string[] = [];
let rejectionHandler: ((reason: unknown) => void) | null = null;
let exceptionHandler: ((err: unknown) => void) | null = null;

function nodeProc(): NodeProcessHooks | undefined {
  return (globalThis as { process?: NodeProcessHooks }).process;
}

export function emitStrictErrorLog(message: string): void {
  const line = `[STRICT-ERROR] ${message}`;
  const proc = nodeProc();
  if (proc?.stderr?.write) {
    proc.stderr.write(`${line}\n`);
  }
}

/**
 * Records a strict error from anywhere inside a test or harness helper so it
 * is logged and fails the enclosing test deterministically.
 */
export function recordStrictError(context: string, detail: unknown): void {
  const formatted = `${context}: ${detail instanceof Error ? detail.stack ?? detail.message : String(detail)}`;
  strictErrors.push(formatted);
  emitStrictErrorLog(formatted);
}

/**
 * Allows a single test to expect intentional `console.warn`/`console.error`
 * calls without triggering the zero-warning suite failure.
 */
export function allowConsoleMessages(count = 1): void {
  allowedMessages += Math.max(0, count);
}

beforeEach(() => {
  allowedMessages = 0;
  strictErrors = [];
  warnSpy = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => {
    emitStrictErrorLog(`console.warn: ${args.map(String).join(" ")}`);
  });
  errorSpy = vi.spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    emitStrictErrorLog(`console.error: ${args.map(String).join(" ")}`);
  });

  const proc = nodeProc();
  if (proc?.on) {
    rejectionHandler = (reason: unknown) => {
      recordStrictError("unhandledRejection", reason);
    };
    exceptionHandler = (err: unknown) => {
      recordStrictError("uncaughtException", err);
    };
    proc.on("unhandledRejection", rejectionHandler);
    proc.on("uncaughtException", exceptionHandler);
  }
});

afterEach(() => {
  const proc = nodeProc();
  if (proc?.off) {
    if (rejectionHandler) proc.off("unhandledRejection", rejectionHandler);
    if (exceptionHandler) proc.off("uncaughtException", exceptionHandler);
  }
  rejectionHandler = null;
  exceptionHandler = null;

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

  const totalConsole = warnings + errors;
  if (totalConsole > allowedMessages) {
    const msg = `Unexpected console warning/error (${totalConsole} emitted, ${allowedMessages} allowed):\n${samples.join("\n")}`;
    emitStrictErrorLog(msg);
    throw new Error(msg);
  }
  if (strictErrors.length > 0) {
    throw new Error(`Strict test failures recorded:\n${strictErrors.join("\n")}`);
  }
});
