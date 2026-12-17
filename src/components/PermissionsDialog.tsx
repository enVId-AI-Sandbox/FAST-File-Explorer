// Editable Permissions window with live Unix/Windows ACL editing and an OS Security view escape hatch.

import { useEffect, useState } from "react";
import { api, type FilePermissions, type PermissionTriple, type UnixPermissions, type WindowsAce } from "../api";
import { useStore } from "../store";
import { maskAddresses } from "../util/path";
import { FileIcon, Icon } from "./Icons";

export const WIN_ACL_LEVELS = [
  { value: "full", label: "Full control" },
  { value: "modify", label: "Modify" },
  { value: "read_execute", label: "Read & execute" },
  { value: "read", label: "Read" },
  { value: "write", label: "Write" },
] as const;

export function mapAceLevelToOption(level: string): string {
  const lower = level.trim().toLowerCase();
  if (lower.includes("full")) return "full";
  if (lower.includes("modify")) return "modify";
  if (lower.includes("execute")) return "read_execute";
  if (lower.includes("write")) return "write";
  return "read";
}

export function computeUnixMode(u: UnixPermissions): number {
  const special = (u.setuid ? 0o4000 : 0) | (u.setgid ? 0o2000 : 0) | (u.sticky ? 0o1000 : 0);
  const triple = (t: PermissionTriple, shift: number) =>
    ((t.read ? 4 : 0) | (t.write ? 2 : 0) | (t.execute ? 1 : 0)) << shift;
  return special | triple(u.ownerBits, 6) | triple(u.groupBits, 3) | triple(u.otherBits, 0);
}

function formatSummaryText(p: FilePermissions): string {
  const lines = [`Name: ${p.name}`, `Path: ${p.path}`];
  if (p.owner) lines.push(`Owner: ${p.owner}`);
  if (p.group && p.group !== p.owner && !p.group.endsWith("\\None")) lines.push(`Group: ${p.group}`);
  if (p.readonly) lines.push("Attribute: Read-only");
  if (p.unix) {
    lines.push(`Mode: ${p.unix.modeText} (${p.unix.octal})`);
  }
  if (p.windows) {
    lines.push(`Inheritance: ${p.windows.inherited ? "Enabled" : "Disabled"}`);
    for (const e of p.windows.entries) {
      const origin = e.inherited ? "inherited" : "explicit";
      const scope = e.appliesTo ? ` · ${e.appliesTo}` : "";
      lines.push(`- ${e.account}: ${e.kind.toUpperCase()} ${e.level} (${origin}${scope})`);
    }
  }
  if (p.note) lines.push(`Note: ${p.note}`);
  return lines.join("\n");
}

function AceRow({
  ace,
  index,
  busy,
  onChangeLevel,
  onRemove,
}: {
  ace: WindowsAce;
  index: number;
  busy: boolean;
  onChangeLevel: (level: string) => void;
  onRemove: () => void;
}) {
  const [expanded, setExpanded] = useState(() => ace.level === "Special");
  const hasRights = ace.rights.length > 0;
  const levelVal = mapAceLevelToOption(ace.level);

  return (
    <div className="perm-ace" data-kind={ace.kind} data-expanded={expanded || undefined}>
      <div className="perm-ace-header">
        <button
          type="button"
          className="perm-ace-row"
          aria-expanded={hasRights ? expanded : undefined}
          onClick={() => hasRights && setExpanded((v) => !v)}
          disabled={!hasRights}
          title={hasRights ? "Click to show individual rights" : undefined}
        >
          <div className="perm-ace-who">
            <span className="perm-ace-name">
              {ace.name}
              {ace.domain && <span className="perm-ace-domain"> ({ace.domain})</span>}
            </span>
            <span className="perm-ace-meta">
              <span>{ace.inherited ? "Inherited" : "Explicit"}</span>
              {ace.appliesTo && <span> · {ace.appliesTo}</span>}
            </span>
          </div>
          <span className="perm-kind" data-kind={ace.kind}>
            {ace.kind === "deny" ? "Deny" : "Allow"}
          </span>
          {hasRights && <Icon name={expanded ? "expand" : "chevron"} size={10} />}
        </button>
        <div className="perm-ace-controls">
          <select
            className="perm-level-select"
            aria-label={`Access level for ${ace.name}`}
            value={ace.level === "Special" ? "" : levelVal}
            disabled={busy}
            onChange={(e) => e.target.value && onChangeLevel(e.target.value)}
          >
            {ace.level === "Special" && <option value="">Special</option>}
            {WIN_ACL_LEVELS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="icon-button perm-remove-btn"
            aria-label={`Remove ${ace.name}`}
            title={ace.inherited ? "Inherited entries come from parent folder" : `Remove explicit entry for ${ace.name}`}
            disabled={busy || ace.inherited}
            onClick={onRemove}
          >
            <Icon name="close" size={11} />
          </button>
        </div>
      </div>
      {expanded && hasRights && (
        <div className="perm-rights">
          {ace.rights.map((r) => (
            <span key={`${index}-${r}`} className="perm-right-chip">
              {r}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

export function PermissionsDialog() {
  const path = useStore((s) => s.permissionsFor);
  const [data, setData] = useState<FilePermissions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [newAccount, setNewAccount] = useState("");
  const [newKind, setNewKind] = useState<"allow" | "deny">("allow");
  const [newLevel, setNewLevel] = useState<string>("read_execute");

  useEffect(() => {
    setData(null);
    setError(null);
    setBusy(false);
    setCopied(false);
    setNewAccount("");
    if (!path) return;
    let alive = true;
    api
      .getPermissions(path)
      .then((res) => alive && setData(res))
      .catch((err) => alive && setError(String(err)));
    return () => {
      alive = false;
    };
  }, [path]);

  if (!path) return null;

  const close = () => useStore.setState({ permissionsFor: null });
  const copy = () => {
    if (!data) return;
    void navigator.clipboard.writeText(formatSummaryText(data)).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    });
  };

  const applyEdit = async (patch: {
    readonly?: boolean;
    unixMode?: number;
    winAccount?: string;
    winKind?: string;
    winLevel?: string;
  }) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const updated = await api.setPermissions({ path, ...patch });
      setData(updated);
      if (patch.winAccount && newAccount.trim() === patch.winAccount.trim()) {
        setNewAccount("");
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const openSystemView = async () => {
    setError(null);
    try {
      const opened = await api.openOsProperties([path], "Security");
      if (!opened) {
        setError("No native OS security window is available for this item.");
      }
    } catch (err) {
      setError(String(err));
    }
  };

  const toggleUnixBit = (role: "ownerBits" | "groupBits" | "otherBits", bit: "read" | "write" | "execute") => {
    if (!data?.unix) return;
    const nextUnix: UnixPermissions = {
      ...data.unix,
      [role]: { ...data.unix[role], [bit]: !data.unix[role][bit] },
    };
    void applyEdit({ unixMode: computeUnixMode(nextUnix) });
  };

  const toggleUnixSpecial = (flag: "setuid" | "setgid" | "sticky") => {
    if (!data?.unix) return;
    const nextUnix: UnixPermissions = { ...data.unix, [flag]: !data.unix[flag] };
    void applyEdit({ unixMode: computeUnixMode(nextUnix) });
  };

  const showGroup = data?.group && data.group !== data.owner && !data.group.endsWith("\\None");

  return (
    <div className="modal-backdrop" onMouseDown={close}>
      <div
        className="dialog permissions-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="Permissions"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") close();
          e.stopPropagation();
        }}
      >
        <div className="dialog-title-row">
          <Icon name="shield" size={16} />
          <h3>Permissions</h3>
          <span className="grow" />
          <button className="icon-button" aria-label="Close" onClick={close} autoFocus>
            <Icon name="close" />
          </button>
        </div>

        {!data && !error && <p className="muted">Reading permissions…</p>}
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}

        {data && (
          <div className="perm-body">
            <div className="perm-target">
              <FileIcon kind={data.isDir ? "folder" : "file"} name={data.name} size={24} />
              <div className="perm-target-text">
                <strong>{data.name}</strong>
                <span className="muted mono" title={data.path}>
                  {maskAddresses(data.path)}
                </span>
              </div>
              <label className="perm-readonly-toggle" title="Toggle read-only attribute">
                <input
                  type="checkbox"
                  checked={data.readonly}
                  disabled={busy}
                  onChange={() => void applyEdit({ readonly: !data.readonly })}
                />
                <span>Read-only</span>
              </label>
            </div>

            <dl className="perm-facts">
              {data.owner && (
                <div>
                  <dt>Owner</dt>
                  <dd>{data.owner}</dd>
                </div>
              )}
              {showGroup && (
                <div>
                  <dt>Group</dt>
                  <dd>{data.group}</dd>
                </div>
              )}
              {data.windows && (
                <div>
                  <dt>Inheritance</dt>
                  <dd>{data.windows.inherited ? "Inherited from parent folder" : "Disabled (explicit only)"}</dd>
                </div>
              )}
              {data.unix && (
                <div>
                  <dt>Mode</dt>
                  <dd className="mono">
                    {data.unix.modeText} ({data.unix.octal})
                    {data.unix.setuid ? " · setuid" : ""}
                    {data.unix.setgid ? " · setgid" : ""}
                    {data.unix.sticky ? " · sticky" : ""}
                  </dd>
                </div>
              )}
            </dl>

            {data.note && <p className="perm-note">{data.note}</p>}

            {data.windows && (
              <div className="perm-section">
                <div className="perm-section-head">
                  <span>Access ({data.windows.entries.length})</span>
                  <span className="muted">Edit level or add user/group</span>
                </div>
                {data.windows.entries.length === 0 ? (
                  <p className="muted">No access entries are present (no users have access).</p>
                ) : (
                  <div className="perm-list">
                    {data.windows.entries.map((ace, i) => (
                      <AceRow
                        key={`${ace.account}-${ace.kind}-${i}`}
                        ace={ace}
                        index={i}
                        busy={busy}
                        onChangeLevel={(winLevel) =>
                          void applyEdit({ winAccount: ace.account, winKind: ace.kind, winLevel })
                        }
                        onRemove={() =>
                          void applyEdit({ winAccount: ace.account, winKind: "remove", winLevel: "" })
                        }
                      />
                    ))}
                  </div>
                )}
                <form
                  className="perm-add-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (!newAccount.trim()) return;
                    void applyEdit({
                      winAccount: newAccount.trim(),
                      winKind: newKind,
                      winLevel: newLevel,
                    });
                  }}
                >
                  <input
                    className="perm-add-account"
                    type="text"
                    aria-label="User or group account"
                    placeholder="Add user or group (e.g. Users)"
                    value={newAccount}
                    disabled={busy}
                    onChange={(e) => setNewAccount(e.target.value)}
                  />
                  <select
                    aria-label="Access type"
                    value={newKind}
                    disabled={busy}
                    onChange={(e) => setNewKind(e.target.value as "allow" | "deny")}
                  >
                    <option value="allow">Allow</option>
                    <option value="deny">Deny</option>
                  </select>
                  <select
                    aria-label="Permission level"
                    value={newLevel}
                    disabled={busy}
                    onChange={(e) => setNewLevel(e.target.value)}
                  >
                    {WIN_ACL_LEVELS.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                  <button type="submit" className="secondary" disabled={busy || !newAccount.trim()}>
                    Apply
                  </button>
                </form>
              </div>
            )}

            {data.unix && (
              <div className="perm-section">
                <table className="perm-unix-table" aria-label="Unix permissions">
                  <thead>
                    <tr>
                      <th>Who</th>
                      <th>Read</th>
                      <th>Write</th>
                      <th>Execute</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(
                      [
                        ["Owner", "ownerBits", data.unix.ownerBits],
                        ["Group", "groupBits", data.unix.groupBits],
                        ["Others", "otherBits", data.unix.otherBits],
                      ] as const
                    ).map(([label, role, bits]) => (
                      <tr key={label}>
                        <td>{label}</td>
                        {(["read", "write", "execute"] as const).map((bit) => (
                          <td key={bit}>
                            <input
                              type="checkbox"
                              aria-label={`${label} ${bit}`}
                              checked={bits[bit]}
                              disabled={busy}
                              onChange={() => toggleUnixBit(role, bit)}
                            />
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
                <div className="perm-unix-special">
                  {(
                    [
                      ["setuid", "Set UID"],
                      ["setgid", "Set GID"],
                      ["sticky", "Sticky"],
                    ] as const
                  ).map(([flag, label]) => (
                    <label key={flag} className="perm-readonly-toggle">
                      <input
                        type="checkbox"
                        checked={data.unix![flag]}
                        disabled={busy}
                        onChange={() => toggleUnixSpecial(flag)}
                      />
                      <span>{label}</span>
                    </label>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}

        <div className="dialog-buttons perm-footer">
          <button
            type="button"
            className="secondary"
            onClick={() => void openSystemView()}
            disabled={busy}
            title="Open the native OS security / permissions window"
          >
            System view…
          </button>
          <span className="grow" />
          {data && (
            <button type="button" className="secondary" onClick={copy} disabled={busy}>
              {copied ? "Copied" : "Copy"}
            </button>
          )}
          <button type="button" className="primary" onClick={close}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}
