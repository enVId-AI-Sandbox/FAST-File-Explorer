import { useEffect, useMemo, useRef, useState } from "react";
import { applyRenames, useStore, type RenameProgressState } from "../store";
import { DEFAULT_RULES, PROBLEM_TEXT, planRenames, type RenameRules } from "../util/batchRename";
import { baseName } from "../util/path";
import { Select } from "./CustomSelect";

const QUICK_TOKENS: [string, string][] = [
  ["{name}", "Name"],
  ["{n}", "Counter"],
  ["{id}", "Unique ID"],
  ["{uuid}", "UUID"],
  ["{date}", "Date"],
  ["{time}", "Time"],
  ["{parent}", "Folder"],
];

/** The Rename dialog for several items at once, with a live preview. */
export function BatchRename() {
  const request = useStore((s) => s.batchRename);
  const [rules, setRules] = useState<RenameRules>(DEFAULT_RULES);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<RenameProgressState | null>(null);
  const first = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!request) return;
    setRules({ ...DEFAULT_RULES, idSeed: String(Date.now()), parentName: baseName(request.dir) });
    setBusy(false);
    setProgress(null);
    setTimeout(() => first.current?.select(), 0);
  }, [request]);

  const plans = useMemo(() => (request ? planRenames(request.items, rules, request.siblings) : []), [request, rules]);
  if (!request) return null;

  const insertToken = (tok: string) => {
    const el = first.current;
    if (!el) {
      set("template", `${rules.template}${tok}`);
      return;
    }
    const start = el.selectionStart ?? rules.template.length;
    const end = el.selectionEnd ?? start;
    const next = rules.template.slice(0, start) + tok + rules.template.slice(end);
    set("template", next);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(start + tok.length, start + tok.length);
    });
  };

  const changed = plans.filter((p) => p.changed);
  const problems = plans.filter((p) => p.problem).length;
  const close = () => {
    if (busy) return;
    useStore.setState({ batchRename: null });
  };
  const set = <K extends keyof RenameRules>(key: K, value: RenameRules[K]) => setRules((r) => ({ ...r, [key]: value }));
  const apply = async () => {
    if (busy || !changed.length || problems) return;
    setBusy(true);
    setProgress({ done: 0, total: changed.length, failed: 0, current: "" });
    try {
      await applyRenames(request.dir, plans, true, (p) => setProgress(p));
    } finally {
      setBusy(false);
      setProgress(null);
      useStore.setState({ batchRename: null });
    }
  };
  const remaining = progress ? Math.max(0, progress.total - progress.done) : 0;
  const pct = progress && progress.total > 0 ? Math.min(100, Math.round((progress.done / progress.total) * 100)) : 0;

  return (
    <div className="modal-backdrop" onMouseDown={close}>
      <div
        className="dialog batch-rename"
        role="dialog"
        aria-modal="true"
        aria-label="Rename items"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") close();
          if (e.key === "Enter" && !(e.target instanceof HTMLButtonElement)) void apply();
          e.stopPropagation();
        }}
      >
        <h3>Rename {request.items.length} items</h3>

        <label className="batch-field">
          <span>New name</span>
          <input ref={first} className="text-input" value={rules.template} spellCheck={false} onChange={(e) => set("template", e.target.value)} />
        </label>
        <div className="batch-tokens" role="group" aria-label="Insert pattern">
          {QUICK_TOKENS.map(([tok, desc]) => (
            <button key={tok} type="button" className="batch-token" title={`Insert ${desc} (${tok})`} onClick={() => insertToken(tok)}>
              +{tok}
            </button>
          ))}
          {(rules.template.includes("{id}") || rules.template.includes("{uuid}")) && (
            <button
              type="button"
              className="link-button"
              title="Generate fresh unique IDs"
              onClick={() => set("idSeed", `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`)}
            >
              New IDs
            </button>
          )}
        </div>
        <p className="batch-hint muted">
          Click a token above or type <code>{"{date}"}</code> / <code>{"{time}"}</code> / <code>{"{id}"}</code> / <code>{"{uuid}"}</code> / <code>{"{n}"}</code>. Extensions stay as they are.
        </p>

        <div className="batch-row">
          <label className="batch-field">
            <span>Find</span>
            <input className="text-input" value={rules.find} spellCheck={false} onChange={(e) => set("find", e.target.value)} />
          </label>
          <label className="batch-field">
            <span>Replace with</span>
            <input className="text-input" value={rules.replace} spellCheck={false} onChange={(e) => set("replace", e.target.value)} />
          </label>
          <label className="batch-check">
            <input type="checkbox" checked={rules.matchCase} onChange={(e) => set("matchCase", e.target.checked)} />
            Match case
          </label>
        </div>

        <div className="batch-row">
          <label className="batch-field narrow">
            <span>Start at</span>
            <input type="number" min={0} value={rules.start} onChange={(e) => set("start", Number(e.target.value) || 0)} />
          </label>
          <label className="batch-field narrow">
            <span>Digits</span>
            <input type="number" min={1} max={12} value={rules.digits} onChange={(e) => set("digits", Number(e.target.value) || 1)} />
          </label>
          <label className="batch-field">
            <span>Letters</span>
            <Select
              ariaLabel="Letters"
              value={rules.letters}
              options={[
                { value: "keep", label: "Leave as they are" },
                { value: "lower", label: "all lowercase" },
                { value: "upper", label: "ALL UPPERCASE" },
                { value: "title", label: "Each Word Capitalised" },
              ]}
              onChange={(v) => set("letters", v as RenameRules["letters"])}
            />
          </label>
        </div>

        <div className="batch-preview" role="list" aria-label="Preview">
          <div className="batch-preview-head" aria-hidden="true">
            <span>Original</span>
            <span />
            <span>New name</span>
          </div>
          {plans.map((p) => (
            <div key={p.from} className="batch-line" role="listitem" data-changed={p.changed || undefined} data-problem={p.problem || undefined}>
              <span className="batch-from" title={p.from}>{p.from}</span>
              <span className="batch-arrow" aria-hidden>→</span>
              <span className="batch-to" title={p.problem ? PROBLEM_TEXT[p.problem] : p.to}>{p.to || "(empty)"}</span>
              {p.problem && <span className="batch-problem">{PROBLEM_TEXT[p.problem]}</span>}
            </div>
          ))}
        </div>

        {busy && progress && (
          <div className="batch-progress" aria-live="polite">
            <div className="batch-progress-text">
              {progress.waiting ? (
                <span>Waiting for active transfer on these items…</span>
              ) : (
                <span>
                  Renaming {progress.done} of {progress.total} item{progress.total === 1 ? "" : "s"} ({remaining} remaining
                  {progress.failed ? `, ${progress.failed} failed` : ""})
                </span>
              )}
              {progress.current && !progress.waiting && (
                <span className="batch-progress-current muted" title={progress.current}>
                  {progress.current}
                </span>
              )}
            </div>
            <div
              className="batch-progress-track"
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={progress.total}
              aria-valuenow={progress.done}
            >
              <div className="batch-progress-fill" style={{ width: `${progress.waiting ? 100 : pct}%` }} data-waiting={progress.waiting || undefined} />
            </div>
          </div>
        )}

        <div className="dialog-buttons">
          <span className="batch-summary muted">
            {busy && progress
              ? progress.waiting
                ? "Waiting for transfer…"
                : `${progress.done} / ${progress.total} done`
              : problems
                ? `${problems} can't be renamed`
                : changed.length
                  ? `${changed.length} will change`
                  : "Nothing changes yet"}
          </span>
          <button className="secondary" disabled={busy} onClick={close}>Cancel</button>
          <button className="primary" disabled={busy || !changed.length || problems > 0} onClick={() => void apply()}>
            {busy && progress ? (progress.waiting ? "Waiting…" : `Renaming ${progress.done}/${progress.total}…`) : `Rename${changed.length ? ` ${changed.length}` : ""}`}
          </button>
        </div>
      </div>
    </div>
  );
}
