import { useEffect, useRef, useState } from "react";
import { api, type SavedServer, type Server, type ServerProtocol } from "../api";
import { useStore } from "../store";
import { useTerminal } from "../terminal/state";
import { pickFile, sshFolder } from "../util/pickFile";
import { rawRemoteLabel, splitRemote } from "../util/path";
import { freeLetters, migrateServerIcon } from "./driveActions";
import { Select } from "./CustomSelect";
import { Icon } from "./Icons";
import { toggleRememberSshLogins, toggleRememberSshPassphrase } from "./Locks";

export type ConnectProtocol = ServerProtocol | "smb";

export const PROTOCOLS: { id: ConnectProtocol; label: string; short: string; note: string }[] = [
  { id: "sftp", label: "SFTP (SSH)", short: "SFTP", note: "Encrypted file transfer" },
  { id: "ssh", label: "SSH", short: "SSH", note: "Files + shell access" },
  { id: "ftp", label: "FTP", short: "FTP", note: "Legacy unencrypted" },
  { id: "dav", label: "WebDAV", short: "WebDAV", note: "Nextcloud / HTTPS" },
  { id: "smb", label: "SMB Share", short: "SMB", note: "Windows / NAS network share (\\\\server\\share)" },
];

export const DEFAULT_PORT = (p: ConnectProtocol, tls: boolean) =>
  p === "ftp" ? 21 : p === "sftp" || p === "ssh" ? 22 : p === "smb" ? 445 : tls ? 443 : 80;

export function isValidServerPort(port: number): boolean {
  return Number.isInteger(port) && port > 0 && port < 65536;
}

interface Fields {
  protocol: ConnectProtocol;
  host: string;
  port: string;
  user: string;
  password: string;
  keyFile: string;
  tls: boolean;
  path: string;
  remember: boolean;
  name: string;
  driveLetter: string;
}

const EMPTY: Fields = { protocol: "sftp", host: "", port: "", user: "", password: "", keyFile: "", tls: true, path: "", remember: true, name: "", driveLetter: "" };

/** Read `sftp://user@host:2222/folder`, `smb://host/share`, or `\\host\share` into form fields. */
export function fieldsFromUrl(url: string): Partial<Fields> {
  const unc = /^\\\\([^\\]+)(?:\\(.*))?$/.exec(url.trim());
  if (unc) {
    return {
      protocol: "smb",
      tls: false,
      user: "",
      host: unc[1],
      port: "",
      path: (unc[2] ?? "").replace(/\\/g, "/"),
    };
  }
  const m = /^([a-z]+):\/\//i.exec(url);
  if (!m) return {};
  const scheme = m[1].toLowerCase();
  const { origin, path } = splitRemote(url);
  const authority = origin.slice(m[0].length);
  const at = authority.lastIndexOf("@");
  const user = at >= 0 ? authority.slice(0, at) : "";
  const hostport = at >= 0 ? authority.slice(at + 1) : authority;
  const colon = hostport.lastIndexOf(":");
  const hasPort = colon > 0 && /^\d+$/.test(hostport.slice(colon + 1));
  const protocol: ConnectProtocol =
    scheme === "ftp" ? "ftp" : scheme === "sftp" ? "sftp" : scheme === "ssh" ? "ssh" : scheme === "smb" ? "smb" : "dav";
  return {
    protocol,
    tls: scheme === "davs",
    user,
    host: hasPort ? hostport.slice(0, colon) : hostport,
    port: hasPort ? hostport.slice(colon + 1) : "",
    path: path === "/" ? "" : protocol === "smb" ? path.replace(/^\/+/, "") : path,
  };
}

function fieldsFromSaved(s: SavedServer): Partial<Fields> {
  return { protocol: s.protocol, host: s.host, port: s.port === DEFAULT_PORT(s.protocol, s.tls) ? "" : String(s.port), user: s.user, tls: s.tls, keyFile: s.keyFile ?? "", path: s.path, name: s.name };
}

/** Log in to an FTP, SFTP or WebDAV server and open it as a folder. */
export function ConnectServer() {
  const request = useStore((s) => s.connect);
  const picking = useStore((s) => !!s.picker);
  const home = useStore((s) => s.info?.home);
  const servers = useStore((s) => s.servers);
  const [f, setF] = useState<Fields>(EMPTY);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** A server key that has to be confirmed before logging in. */
  const [confirm, setConfirm] = useState<{ fingerprint: string; changed: boolean } | null>(null);
  const [saveLogin, setSaveLogin] = useState(false);
  const [savePassphrase, setSavePassphrase] = useState(false);
  const hostRef = useRef<HTMLInputElement>(null);
  const passRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!request) return;
    const st = useStore.getState();
    const allowLogin = !!st.settings?.rememberSshLogins;
    const allowPass = allowLogin && !!st.settings?.rememberSshPassphrase;
    let base: Partial<Fields> = request.saved ? fieldsFromSaved(request.saved) : request.url ? fieldsFromUrl(request.url) : {};
    if (!request.saved && request.url && base.host && base.protocol) {
      const defPort = DEFAULT_PORT(base.protocol, !!base.tls);
      const wantPort = base.port ? Number(base.port) : defPort;
      const match = st.servers.find(
        (sv) => sv.protocol === base.protocol && sv.host === base.host && sv.port === wantPort && sv.user === (base.user ?? ""),
      );
      if (match) base = { ...fieldsFromSaved(match), ...base, keyFile: match.keyFile ?? base.keyFile ?? "", name: match.name };
    }
    setF({ ...EMPTY, ...base, remember: !request.url || !!request.saved });
    setSaveLogin(allowLogin);
    setSavePassphrase(allowPass);
    setBusy(false);
    setError(request.message ?? null);
    setConfirm(null);
    if (!request.saved && request.url && allowLogin && (base.protocol === "ssh" || base.protocol === "sftp")) {
      void api.sshCredentialsLookup(request.url).then((cred) => {
        if (!cred) return;
        setF((cur) => (cur.keyFile ? cur : { ...cur, keyFile: cred.keyFile ?? "" }));
      }).catch(() => {});
    }
    setTimeout(() => (base.host ? passRef.current : hostRef.current)?.focus(), 0);
  }, [request]);

  // While a file is being chosen the form steps aside (keeping what was typed).
  if (!request || picking) return null;

  const set = <K extends keyof Fields>(key: K, value: Fields[K]) => setF((x) => ({ ...x, [key]: value }));
  const close = () => useStore.getState().closeConnect();
  const port = f.port.trim() ? Number(f.port) : DEFAULT_PORT(f.protocol, f.tls);
  const valid = f.host.trim().length > 0 && isValidServerPort(port);
  const plain = f.protocol === "ftp" || (f.protocol === "dav" && !f.tls);

  const connect = async (trust?: string) => {
    if (busy || !valid) return;
    setBusy(true);
    setError(null);
    const usesSshKey = f.protocol === "sftp" || f.protocol === "ssh";
    const server: Server = { protocol: f.protocol, host: f.host.trim(), port, user: f.user.trim(), password: f.password, keyFile: usesSshKey && f.keyFile.trim() ? f.keyFile.trim() : null, tls: f.protocol === "dav" && f.tls, trust: trust ?? null };
    try {
      const os = useStore.getState().info?.os;
      if (server.protocol === "smb" && os === "windows" && f.driveLetter) {
        const cleanShare = f.path.trim().replace(/\//g, "\\").replace(/^\\+/, "");
        const unc = `\\\\${server.host}${cleanShare ? `\\${cleanShare}` : ""}`;
        const mount = await api.networkMap(unc, f.driveLetter, server.user || undefined, server.password || undefined);
        useStore.getState().refreshDrives();
        close();
        if (mount) useStore.getState().navigate(mount);
        return;
      }
      const url = await api.remoteConnect(
        server,
        f.path.trim() || undefined,
        usesSshKey ? saveLogin : undefined,
        usesSshKey ? saveLogin && savePassphrase : undefined,
      );
      if (f.remember) {
        const previous = request.saved?.name;
        const entry: SavedServer = { name: f.name.trim() || rawRemoteLabel(url), protocol: server.protocol, host: server.host, port: server.port, user: server.user, tls: server.tls, keyFile: server.keyFile, path: f.path.trim() };
        useStore.getState().setServers(await api.serversSave(entry, previous));
        if (previous && previous !== entry.name) migrateServerIcon(previous, entry.name);
      }
      close();
      useStore.getState().navigate(url);
      if (server.protocol === "ssh") void useTerminal.getState().openForSsh(url);
    } catch (e) {
      const text = String(e instanceof Error ? e.message : e);
      if (text.startsWith("untrusted-host:")) setConfirm({ fingerprint: text.slice("untrusted-host:".length), changed: false });
      else if (text.startsWith("changed-host:")) setConfirm({ fingerprint: text.slice("changed-host:".length), changed: true });
      else setError(text);
      setBusy(false);
    }
  };

  if (confirm) {
    return (
      <div className="modal-backdrop" onMouseDown={close}>
        <div className="dialog connect-server" role="dialog" aria-modal="true" aria-label="Confirm the server" onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => (e.key === "Escape" && close(), e.stopPropagation())}>
          <h3>{confirm.changed ? "This server's identity has changed" : `Trust ${f.host.trim()}?`}</h3>
          <p className="dialog-message">
            {confirm.changed
              ? "This server presented a different key than the one you trusted before. That can happen after a reinstall, but it can also mean someone is intercepting the connection."
              : "This is the first time you connect to this server. Check that the fingerprint matches the one your server's owner gave you."}
          </p>
          <p className="connect-fingerprint"><code>{confirm.fingerprint}</code></p>
          <div className="dialog-buttons">
            <button className={confirm.changed ? "danger" : "primary"} onClick={() => void connect(confirm.fingerprint)} disabled={busy} autoFocus>
              {confirm.changed ? "Trust the new key" : "Trust and connect"}
            </button>
            <button onClick={close}>Cancel</button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="modal-backdrop" onMouseDown={close}>
      <div
        className="dialog connect-server"
        role="dialog"
        aria-modal="true"
        aria-label="Connect to server"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") close();
          if (e.key === "Enter" && !(e.target instanceof HTMLButtonElement)) void connect();
          e.stopPropagation();
        }}
      >
        <div className="cs-dialog-head">
          <div className="cs-dialog-title">
            <span className="cs-dialog-icon"><Icon name="network" size={18} /></span>
            <h3>Connect to server</h3>
          </div>
          <button type="button" className="icon-button" aria-label="Close" onClick={close}>
            <Icon name="close" size={16} />
          </button>
        </div>

        <div className="cs-proto-tabs" role="tablist" aria-label="Protocol">
          {PROTOCOLS.map((p) => (
            <button
              key={p.id}
              type="button"
              role="tab"
              aria-selected={f.protocol === p.id}
              className="cs-proto-tab"
              data-on={f.protocol === p.id || undefined}
              title={p.note}
              onClick={() => set("protocol", p.id)}
            >
              <strong>{p.short}</strong>
            </button>
          ))}
        </div>

        {servers.length > 0 && !request.saved && (
          <div className="cs-saved-strip" aria-label="Saved servers">
            {servers.slice(0, 6).map((sv) => (
              <button
                key={`${sv.protocol}-${sv.host}-${sv.port}-${sv.user}`}
                type="button"
                className="cs-saved-chip"
                onClick={() => setF((x) => ({ ...x, ...fieldsFromSaved(sv), remember: true }))}
              >
                <Icon name="network" size={12} />
                <span>{sv.name || sv.host}</span>
              </button>
            ))}
          </div>
        )}

        <div className="cs-section-card">
          <label className="batch-field">
            <span>Quick paste address</span>
            <input
              className="text-input"
              placeholder="sftp://me@files.example.com/photos, smb://nas/media, or \\\\nas\\share"
              spellCheck={false}
              autoCapitalize="none"
              autoCorrect="off"
              inputMode="url"
              onChange={(e) => {
                const v = e.target.value.trim();
                if (/^((s?ftp|ssh|davs?|smb):\/\/|\\\\)/i.test(v)) setF((x) => ({ ...x, ...fieldsFromUrl(v) }));
              }}
            />
          </label>
          {error && <p className="connect-error" role="alert">{error}</p>}

          <div className="batch-row cs-host-row">
            <label className="batch-field cs-host-field">
              <span>Server host or IP</span>
              <input ref={hostRef} className="text-input" value={f.host} placeholder="files.example.com" spellCheck={false} autoCapitalize="none" autoCorrect="off" inputMode="url" onChange={(e) => set("host", e.target.value)} />
            </label>
            <label className="batch-field narrow port cs-port-field">
              <span>Port</span>
              <input className="text-input" value={f.port} placeholder={String(DEFAULT_PORT(f.protocol, f.tls))} inputMode="numeric" onChange={(e) => set("port", e.target.value.replace(/\D/g, ""))} />
            </label>
          </div>
        </div>

        <div className="cs-section-card">
          <div className="batch-row">
            <label className="batch-field">
              <span>User name</span>
              <input className="text-input" value={f.user} placeholder={f.protocol === "ftp" ? "anonymous if empty" : "username"} spellCheck={false} autoCapitalize="none" autoCorrect="off" autoComplete="off" onChange={(e) => set("user", e.target.value)} />
            </label>
            <label className="batch-field">
              <span>{(f.protocol === "sftp" || f.protocol === "ssh") && f.keyFile ? "Key passphrase" : "Password"}</span>
              <input ref={passRef} className="text-input" type="password" value={f.password} autoComplete="off" onChange={(e) => set("password", e.target.value)} />
            </label>
          </div>

          {(f.protocol === "sftp" || f.protocol === "ssh") && (
            <label className="batch-field">
              <span>Private key file (optional)</span>
              <div className="key-row">
                <input className="text-input" value={f.keyFile} placeholder="~/.ssh/id_ed25519" spellCheck={false} onChange={(e) => set("keyFile", e.target.value)} />
                <button className="secondary"
                  type="button"
                  title="Hide this form, browse to the key file in the window, and come back"
                  onClick={() => void pickFile("Choose your private key file", sshFolder(home)).then((p) => p && set("keyFile", p))}
                >
                  Browse…
                </button>
              </div>
            </label>
          )}
          {f.protocol === "dav" && (
            <label className="check-row">
              <input type="checkbox" checked={f.tls} onChange={(e) => set("tls", e.target.checked)} /> Use a secure connection (HTTPS)
            </label>
          )}
          <label className="batch-field">
            <span>{f.protocol === "smb" ? "Share & subfolder (required)" : "Remote folder (optional)"}</span>
            <input className="text-input" value={f.path} placeholder={f.protocol === "dav" ? "/remote.php/dav/files/me" : f.protocol === "smb" ? "media or Documents/Work" : "/home/me"} spellCheck={false} onChange={(e) => set("path", e.target.value)} />
          </label>
          {f.protocol === "smb" && useStore.getState().info?.os === "windows" && (
            <label className="batch-field">
              <span>Drive letter (optional — leave blank for direct SMB browsing)</span>
              <Select
                ariaLabel="Drive letter"
                value={f.driveLetter}
                options={[
                  { value: "", label: "Direct SMB connection (no drive letter)" },
                  ...freeLetters(useStore.getState().drives).map((l) => ({ value: `${l}:`, label: `${l}:` })),
                ]}
                onChange={(v) => set("driveLetter", v)}
              />
            </label>
          )}
        </div>

        {plain && (
          <p className="connect-warning" role="note">
            {f.protocol === "ftp" ? "FTP is not encrypted: your password and files can be read by others on the network. Use SFTP when the server offers it." : "Without HTTPS your password and files can be read by others on the network."}
          </p>
        )}

        <div className="batch-row" style={{ alignItems: "end" }}>
          <label className="check-row" style={{ marginTop: 14 }}>
            <input type="checkbox" checked={f.remember} onChange={(e) => set("remember", e.target.checked)} /> Keep this address in the sidebar
          </label>
          {f.remember && (
            <label className="batch-field">
              <span>Name</span>
              <input className="text-input" value={f.name} placeholder={f.host.trim() || "My server"} onChange={(e) => set("name", e.target.value)} />
            </label>
          )}
        </div>
        {(f.protocol === "ssh" || f.protocol === "sftp") ? (
          <>
            <label className="check-row" style={{ marginTop: 8 }}>
              <input
                type="checkbox"
                checked={saveLogin}
                onChange={(e) => {
                  const want = e.target.checked;
                  if (!want) {
                    setSaveLogin(false);
                    setSavePassphrase(false);
                    return;
                  }
                  if (useStore.getState().settings?.rememberSshLogins) {
                    setSaveLogin(true);
                  } else {
                    void toggleRememberSshLogins(true).then((ok) => ok && setSaveLogin(true));
                  }
                }}
              />
              <span>Save SSH key location, username and server between sessions</span>
            </label>
            {saveLogin && (
              <label className="check-row" style={{ marginLeft: 20 }}>
                <input
                  type="checkbox"
                  checked={savePassphrase}
                  onChange={(e) => {
                    const want = e.target.checked;
                    if (!want) {
                      setSavePassphrase(false);
                      return;
                    }
                    if (useStore.getState().settings?.rememberSshPassphrase) {
                      setSavePassphrase(true);
                    } else {
                      void toggleRememberSshPassphrase(true).then((ok) => ok && setSavePassphrase(true));
                    }
                  }}
                />
                <span>Also save key passphrase / password between sessions</span>
              </label>
            )}
            {saveLogin && (
              <p className="connect-warning" role="note">
                Warning: saving SSH logins{savePassphrase ? " and passphrases" : ""} lets anyone on this account reconnect automatically. You can turn this off anytime in Settings → Privacy and locks.
              </p>
            )}
            <p className="batch-hint muted">
              {saveLogin
                ? savePassphrase
                  ? "Key path, username, server, and passphrase will be saved until you turn it off in Settings > Privacy and locks."
                  : "Key path, username, and server will be saved (passphrase is not saved). Manage or disable in Settings > Privacy and locks."
                : "Highly recommended to leave off. You can enable or disable saving SSH logins and passphrases in Settings > Privacy and locks."}{" "}
              <button
                type="button"
                className="link-button"
                onClick={() => {
                  close();
                  useStore.setState({ settingsSection: "Privacy and locks" });
                  useStore.getState().openSettings();
                }}
              >
                Open Settings
              </button>
            </p>
          </>
        ) : (
          <p className="batch-hint muted">The password is only used for this session. It is never saved.</p>
        )}

        <div className="dialog-buttons">
          <button className="primary" onClick={() => void connect()} disabled={!valid || busy}>{busy ? "Connecting…" : "Connect"}</button>
          <button onClick={close}>Cancel</button>
        </div>
      </div>
    </div>
  );
}
