import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { LoaderCircle, Pencil, Plus, Trash2, X } from "lucide-react";
import type { Connector, GoogleStatus, MicrosoftStatus, Plugin, PluginDraft } from "../types";

const EMPTY: PluginDraft = { name: "", kind: "command", target: "", secrets: "", access: "ask" };

const STATUS_TEXT: Record<string, string> = {
  connected: "Connected",
  failed: "Could not connect",
  "needs-auth": "Needs sign-in",
  pending: "Still connecting",
  unknown: "No answer",
};

type Check = { status: string; tools: string[] } | { error: string } | "running";

/** A connection being set up in its own view of the dialog. */
type Setup =
  | { kind: "google"; clientId: string; clientSecret: string }
  | { kind: "microsoft"; clientId: string }
  | { kind: "token"; connector: Connector; token: string };

function checkText(check: Exclude<Check, "running">) {
  if ("error" in check) return check.error;
  const tools = check.tools.length ? `. ${check.tools.length} tools: ${check.tools.slice(0, 8).join(", ")}${check.tools.length > 8 ? "…" : ""}` : "";
  return `${STATUS_TEXT[check.status] ?? check.status}${tools}`;
}

/** Connected accounts, built-in connectors, and outside tool servers (MCP). */
export default function PluginsDialog({ onClose }: { onClose: () => void }) {
  const [plugins, setPlugins] = useState<Plugin[]>([]);
  const [connectors, setConnectors] = useState<Connector[]>([]);
  const [google, setGoogle] = useState<GoogleStatus | null>(null);
  const [microsoft, setMicrosoft] = useState<MicrosoftStatus | null>(null);
  const [editing, setEditing] = useState<PluginDraft | null>(null);
  const [setup, setSetup] = useState<Setup | null>(null);
  /** What is waiting for a sign-in in the browser: a connector id, or an account. */
  const [signingIn, setSigningIn] = useState("");
  const [checks, setChecks] = useState<Record<string, Check>>({});
  const [error, setError] = useState("");

  const load = () => invoke<Plugin[]>("list_plugins").then(setPlugins).catch((cause) => setError(String(cause)));
  useEffect(() => {
    void load();
    void invoke<Connector[]>("list_connectors").then(setConnectors).catch(() => {});
    void invoke<GoogleStatus>("google_status").then(setGoogle).catch(() => {});
    void invoke<MicrosoftStatus>("microsoft_status").then(setMicrosoft).catch(() => {});
  }, []);

  const act = async (work: () => Promise<unknown>) => {
    try {
      await work();
      setError("");
      await load();
    } catch (cause) {
      setError(String(cause));
    }
  };

  /** Runs a sign-in that waits on the browser, showing who is waiting. */
  async function signIn(who: string, work: () => Promise<void>) {
    setSigningIn(who);
    setError("");
    try {
      await work();
      setSetup(null);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setSigningIn("");
    }
  }

  const connect = (connector: Connector, token?: string) =>
    signIn(connector.id, async () => setConnectors(await invoke<Connector[]>("connect_connector", { connectorId: connector.id, token })));

  async function test(id: string, command: string, args: Record<string, string>) {
    setChecks((current) => ({ ...current, [id]: "running" }));
    try {
      const result = await invoke<{ status: string; tools: string[] }>(command, args);
      setChecks((current) => ({ ...current, [id]: result }));
    } catch (cause) {
      setChecks((current) => ({ ...current, [id]: { error: String(cause) } }));
    }
  }

  const checkLine = (id: string) => {
    const check = checks[id];
    if (!check || check === "running") return null;
    return <small className={"error" in check || check.status !== "connected" ? "bad" : "good"}>{checkText(check)}</small>;
  };
  const testButton = (id: string, command: string, args: Record<string, string>) => (
    <button className="ghost compact" disabled={checks[id] === "running"} onClick={() => void test(id, command, args)}>
      {checks[id] === "running" ? <><LoaderCircle className="spin" size={13} /> Testing</> : "Test"}
    </button>
  );
  const waiting = (who: string) => signingIn === who && <p className="note"><LoaderCircle className="spin" size={13} /> Waiting for you to sign in in the browser…</p>;
  const cancel = () => { setSetup(null); setEditing(null); setError(""); };

  const title = setup?.kind === "google" ? "Connect Google"
    : setup?.kind === "microsoft" ? "Connect Microsoft"
    : setup?.kind === "token" ? `Connect ${setup.connector.name}`
    : editing ? (editing.id ? "Edit plugin" : "Add a plugin") : "Plugins";

  return (
    <div className="backdrop" role="presentation" onMouseDown={onClose}>
      <section className="dialog editor" role="dialog" aria-modal="true" aria-labelledby="plugins-title" onMouseDown={(event) => event.stopPropagation()}>
        <header className="dialog-head">
          <h2 id="plugins-title">{title}</h2>
          <button className="icon-button" aria-label="Close" onClick={onClose}><X size={17} /></button>
        </header>
        {setup?.kind === "google" ? <>
          <p className="note">Google only lets an app read your mail and files through an access key that you create yourself. It is free and takes about five minutes, once.</p>
          <ol className="steps">
            <li>Open Google Cloud and create a project. <button className="link" onClick={() => void invoke("open_google_setup").catch((cause) => setError(String(cause)))}>Open Google Cloud</button></li>
            <li>Under "APIs &amp; Services", open "Library" and enable <strong>Gmail API</strong>, <strong>Google Calendar API</strong> and <strong>Google Drive API</strong>.</li>
            <li>Open "OAuth consent screen", choose "External", and fill in the app name and your email. Then under "Audience", choose <strong>Publish app</strong>. If the app stays in "Testing", Google signs you out every seven days.</li>
            <li>Under "Clients", create a client of type <strong>Desktop app</strong>. Copy its client ID and client secret here.</li>
            <li>Choose Connect and sign in. Google warns that the app is not verified, because it is your own: choose "Advanced", then continue, and tick every permission.</li>
          </ol>
          <div className="form">
            <label className="wide">Client ID<input autoFocus value={setup.clientId} placeholder="….apps.googleusercontent.com" onChange={(e) => setSetup({ ...setup, clientId: e.target.value })} /></label>
            <label className="wide">Client secret<input type="password" value={setup.clientSecret} placeholder={google?.hasSecret ? "Saved. Leave empty to keep it." : ""} onChange={(e) => setSetup({ ...setup, clientSecret: e.target.value })} /></label>
            <p className="note wide">Teammates can then read your mail, calendar and Drive files (Docs, Sheets, Slides). Every email they send, every event they add and every file they create waits for your approval; they cannot change or delete existing files. The sign-in is stored in the app's database on this Mac, not encrypted, and what a teammate reads is sent to the provider of its model as part of the conversation.</p>
          </div>
          {waiting("google")}
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            <button className="ghost" disabled={signingIn !== ""} onClick={cancel}>Cancel</button>
            <button className="primary" disabled={signingIn !== "" || !setup.clientId.trim()}
              onClick={() => void signIn("google", async () => setGoogle(await invoke<GoogleStatus>("google_connect", { clientId: setup.clientId, clientSecret: setup.clientSecret })))}>Connect</button>
          </footer>
        </> : setup?.kind === "microsoft" ? <>
          <p className="note">Microsoft only lets an app read your mail and files once you have registered it yourself. It is free and takes about five minutes, once.</p>
          <ol className="steps">
            <li>Open Microsoft Entra and choose "New registration". <button className="link" onClick={() => void invoke("open_microsoft_setup").catch((cause) => setError(String(cause)))}>Open Microsoft Entra</button></li>
            <li>Name it, and under "Supported account types" choose <strong>Accounts in any organizational directory and personal Microsoft accounts</strong>.</li>
            <li>Under "Redirect URI", choose the platform <strong>Public client/native (mobile &amp; desktop)</strong> and enter <code>http://localhost</code>. Then choose Register.</li>
            <li>Copy the <strong>Application (client) ID</strong> from the overview page here.</li>
            <li>Choose Connect, sign in, and accept the permissions.</li>
          </ol>
          <div className="form">
            <label className="wide">Application (client) ID<input autoFocus value={setup.clientId} placeholder="1a2b3c4d-0000-0000-0000-123456789abc" onChange={(e) => setSetup({ ...setup, clientId: e.target.value })} /></label>
            <p className="note wide">Teammates can then read your Outlook mail and calendar and find files in OneDrive. Every email they send and every event they add waits for your approval. Word, Excel and PowerPoint files are found but not read; plain text files are. If Microsoft says your account has no directory, it needs a free Azure account before an app can be registered.</p>
          </div>
          {waiting("microsoft")}
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            <button className="ghost" disabled={signingIn !== ""} onClick={cancel}>Cancel</button>
            <button className="primary" disabled={signingIn !== "" || !setup.clientId.trim()}
              onClick={() => void signIn("microsoft", async () => setMicrosoft(await invoke<MicrosoftStatus>("microsoft_connect", { clientId: setup.clientId })))}>Connect</button>
          </footer>
        </> : setup?.kind === "token" ? <>
          <p className="note">{setup.connector.note} <button className="link" onClick={() => void invoke("open_connector_token_page", { connectorId: setup.connector.id }).catch((cause) => setError(String(cause)))}>Open {setup.connector.name}</button></p>
          <div className="form">
            <label className="wide">Access token<input autoFocus type="password" value={setup.token} onChange={(e) => setSetup({ ...setup, token: e.target.value })} /></label>
            <p className="note wide">The token is stored in the app's database on this Mac, not encrypted. Teammates can do whatever the token allows, so give it only the permissions you need.</p>
          </div>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            <button className="ghost" onClick={cancel}>Cancel</button>
            <button className="primary" disabled={signingIn !== "" || !setup.token.trim()} onClick={() => void connect(setup.connector, setup.token)}>Connect</button>
          </footer>
        </> : editing ? <>
          <div className="form">
            <label>Name<input autoFocus value={editing.name} maxLength={30} placeholder="notes" onChange={(e) => setEditing({ ...editing, name: e.target.value })} /></label>
            <label>How it runs
              <select value={editing.kind} onChange={(e) => setEditing({ ...editing, kind: e.target.value as PluginDraft["kind"] })}>
                <option value="command">A command on this Mac</option>
                <option value="url">A server at a URL</option>
              </select>
            </label>
            <label className="wide">{editing.kind === "command" ? "Command" : "URL"}
              <input value={editing.target} placeholder={editing.kind === "command" ? "npx -y @modelcontextprotocol/server-memory" : "https://example.com/mcp"} onChange={(e) => setEditing({ ...editing, target: e.target.value })} />
            </label>
            <label className="wide">{editing.kind === "command" ? "Environment variables, one KEY=value per line" : "Headers, one Name=value per line"}
              <textarea rows={3} value={editing.secrets} placeholder={editing.kind === "command" ? "API_KEY=…" : "Authorization=Bearer …"} onChange={(e) => setEditing({ ...editing, secrets: e.target.value })} />
            </label>
            <label className="wide">When a teammate wants to use it
              <select value={editing.access} onChange={(e) => setEditing({ ...editing, access: e.target.value as PluginDraft["access"] })}>
                <option value="ask">Ask me each time</option>
                <option value="allow">Allow without asking</option>
                <option value="off">Keep it switched off</option>
              </select>
            </label>
            <p className="note wide">Keys you enter are stored in the app's database on this Mac, not encrypted. What a plugin returns is sent to the provider of the teammate's model as part of the conversation.</p>
          </div>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            {editing.id && <button className="ghost danger" onClick={() => void act(async () => { await invoke("delete_plugin", { pluginId: editing.id }); setEditing(null); })}><Trash2 size={14} /> Remove plugin</button>}
            <button className="ghost" onClick={cancel}>Cancel</button>
            <button className="primary" onClick={() => void act(async () => { await invoke("save_plugin", { input: editing }); setEditing(null); })}>Save plugin</button>
          </footer>
        </> : <>
          <p className="note">Connect the services your teammates should work with. Scheduled routines can only use the ones set to "Allow", because nobody is there to answer, and they never send email or add events.</p>
          <h3 className="library-title">Accounts</h3>
          <ul className="library">
            <li>
              <span>
                <strong>Google</strong>
                <small className={google?.connected ? "good" : ""}>{google?.connected ? `Connected as ${google.email}` : "Gmail, Calendar, and Drive with Docs, Sheets and Slides."}</small>
              </span>
              {google?.connected
                ? <button className="ghost compact" onClick={() => void invoke<GoogleStatus>("google_disconnect").then(setGoogle).catch((cause) => setError(String(cause)))}>Disconnect</button>
                : <button className="ghost compact" onClick={() => { setError(""); setSetup({ kind: "google", clientId: google?.clientId ?? "", clientSecret: "" }); }}>Connect</button>}
            </li>
            <li>
              <span>
                <strong>Microsoft</strong>
                <small className={microsoft?.connected ? "good" : ""}>{microsoft?.connected ? `Connected as ${microsoft.email}` : "Outlook mail, Outlook calendar and OneDrive."}</small>
              </span>
              {microsoft?.connected
                ? <button className="ghost compact" onClick={() => void invoke<MicrosoftStatus>("microsoft_disconnect").then(setMicrosoft).catch((cause) => setError(String(cause)))}>Disconnect</button>
                : <button className="ghost compact" onClick={() => { setError(""); setSetup({ kind: "microsoft", clientId: microsoft?.clientId ?? "" }); }}>Connect</button>}
            </li>
          </ul>
          <h3 className="library-title">Connectors</h3>
          <ul className="library">
            {connectors.map((connector) => (
              <li key={connector.id} className={connector.connected && connector.access === "off" ? "off" : ""}>
                <span>
                  <strong>{connector.name}</strong>
                  <small className="wrap">{signingIn === connector.id ? "Waiting for you to sign in in the browser…" : connector.connected ? "Connected" : `${connector.about}${connector.signIn === "browser" && connector.note ? ` ${connector.note}` : ""}`}</small>
                  {checkLine(connector.id)}
                </span>
                {connector.connected ? <>
                  <select aria-label={`Access for ${connector.name}`} value={connector.access}
                    onChange={(e) => void invoke<Connector[]>("set_connector_access", { connectorId: connector.id, access: e.target.value }).then(setConnectors).catch((cause) => setError(String(cause)))}>
                    <option value="ask">Ask each time</option>
                    <option value="allow">Allow</option>
                    <option value="off">Off</option>
                  </select>
                  {testButton(connector.id, "test_connector", { connectorId: connector.id })}
                  <button className="icon-button" aria-label={`Disconnect ${connector.name}`} title="Disconnect"
                    onClick={() => void invoke<Connector[]>("disconnect_connector", { connectorId: connector.id }).then(setConnectors).catch((cause) => setError(String(cause)))}><Trash2 size={14} /></button>
                </> : (
                  <button className="ghost compact" disabled={signingIn !== ""}
                    onClick={() => { setError(""); if (connector.signIn === "token") setSetup({ kind: "token", connector, token: "" }); else void connect(connector); }}>
                    {signingIn === connector.id ? <><LoaderCircle className="spin" size={13} /> Signing in</> : "Connect"}
                  </button>
                )}
              </li>
            ))}
          </ul>
          <h3 className="library-title">Your plugins</h3>
          <ul className="library">
            {plugins.map((plugin) => (
              <li key={plugin.id} className={plugin.access === "off" ? "off" : ""}>
                <span>
                  <strong>{plugin.name}</strong>
                  <small>{plugin.target}</small>
                  {checkLine(plugin.id)}
                </span>
                <select aria-label={`Access for ${plugin.name}`} value={plugin.access}
                  onChange={(e) => void act(() => invoke("save_plugin", { input: { ...plugin, access: e.target.value } }))}>
                  <option value="ask">Ask each time</option>
                  <option value="allow">Allow</option>
                  <option value="off">Off</option>
                </select>
                {testButton(plugin.id, "test_plugin", { pluginId: plugin.id })}
                <button className="icon-button" aria-label={`Edit ${plugin.name}`} onClick={() => setEditing({ ...plugin })}><Pencil size={14} /></button>
              </li>
            ))}
            {plugins.length === 0 && <li className="library-empty">None yet. Any other tool server (MCP) can be added by its command or URL.</li>}
          </ul>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            <button className="primary" onClick={() => setEditing({ ...EMPTY })}><Plus size={14} /> Add a plugin</button>
          </footer>
        </>}
      </section>
    </div>
  );
}
