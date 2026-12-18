import { FormEvent, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { LoaderCircle, Pencil, Plus, RefreshCw, Trash2, X } from "lucide-react";
import { relativeTime } from "../team";
import type { CoreEvent, CoreMember, CorePlan, CoreStatus, TeamMemory } from "../types";

type Tab = "connection" | "memory" | "members" | "activity";

const ACTIONS: Record<string, string> = {
  "tool.used": "used a tool",
  "approval.allowed": "was allowed to",
  "approval.declined": "was not allowed to",
  "approval.by_routine": "was allowed by the routine to",
  "approval.refused_in_routine": "was refused in a routine",
  "teammate.asked": "asked for help",
  "reply.finished": "replied",
  "reply.by_routine": "replied in a routine",
  "memory.added": "added a team memory",
  "memory.changed": "changed a team memory",
  "memory.deleted": "deleted a team memory",
  "member.added": "added a member",
  "member.removed": "removed a member",
  "member.token_renewed": "renewed a token",
  "license.set": "entered a licence",
};

/** The plan in a sentence. */
function planText(plan: CorePlan) {
  const until = new Date(plan.expires * 1000).toLocaleDateString();
  if (plan.state === "active") return `Licensed to ${plan.customer} until ${until}. ${plan.used} of ${plan.seats} places used.`;
  if (plan.state === "grace") return `The licence of ${plan.customer} ended on ${until}. Everything goes on for 14 days after that.`;
  if (plan.state === "ended") return `The licence of ${plan.customer} ended on ${until}. Other members are paused until it is renewed; nothing is deleted.`;
  return "Free for one person, on all of their devices. A licence key lets you invite others.";
}

const core = <T,>(request: Record<string, unknown>) => invoke<T>("core_request", { request });

/** Aeris Core: where the team's data lives besides this Mac, what the team
 * remembers together, who belongs to it, and what was done. */
export default function CoreDialog({ onClose }: { onClose: () => void }) {
  const [status, setStatus] = useState<CoreStatus | null>(null);
  const [tab, setTab] = useState<Tab>("connection");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [memories, setMemories] = useState<TeamMemory[] | null>(null);
  const [query, setQuery] = useState("");
  const [editing, setEditing] = useState<{ id: string | null; content: string } | null>(null);
  const [members, setMembers] = useState<CoreMember[] | null>(null);
  const [plan, setPlan] = useState<CorePlan | null>(null);
  /** The licence key being entered, or null while that is closed. */
  const [licenseKey, setLicenseKey] = useState<string | null>(null);
  const [newMember, setNewMember] = useState({ name: "", role: "member" });
  /** A token that was just made. It can't be shown again later. */
  const [made, setMade] = useState<{ name: string; token: string } | null>(null);
  const [events, setEvents] = useState<CoreEvent[] | null>(null);
  const [moreEvents, setMoreEvents] = useState(false);

  const connected = Boolean(status?.mode);
  const admin = status?.role === "admin";

  useEffect(() => {
    void invoke<CoreStatus>("core_status").then(setStatus).catch((cause) => setError(String(cause)));
  }, []);

  async function act(what: string, work: () => Promise<void>) {
    setBusy(what);
    setError("");
    try {
      await work();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy("");
    }
  }

  const loadMemories = (words: string) => act("memory", async () => setMemories(await core<TeamMemory[]>({ type: "memories", query: words })));
  const loadMembers = () => act("members", async () => {
    setPlan(await core<CorePlan>({ type: "license" }));
    setMembers(await core<CoreMember[]>({ type: "members" }));
  });
  const loadEvents = (before: number | null) => act("activity", async () => {
    const page = await core<CoreEvent[]>({ type: "audit", before });
    setEvents((current) => before === null ? page : [...(current ?? []), ...page]);
    setMoreEvents(page.length === 100);
  });

  function open(next: Tab) {
    setTab(next);
    setError("");
    setMade(null);
    setLicenseKey(null);
    if (next === "memory") void loadMemories(query);
    if (next === "members") void loadMembers();
    if (next === "activity") void loadEvents(null);
  }

  const connect = (event: FormEvent) => {
    event.preventDefault();
    void act("connect", async () => { setStatus(await invoke<CoreStatus>("core_connect", { url, token })); setToken(""); });
  };
  const runHere = (network: boolean) => act("here", async () => setStatus(await invoke<CoreStatus>("core_run_here", { network })));

  const tabs: Array<[Tab, string]> = [["connection", "Connection"], ["memory", "Team memory"], ...(admin ? [["members", "Members"] as [Tab, string]] : []), ["activity", "Activity"]];

  return (
    <div className="backdrop" role="presentation" onMouseDown={onClose}>
      <section className="dialog editor" role="dialog" aria-modal="true" aria-labelledby="core-title" onMouseDown={(event) => event.stopPropagation()}>
        <header className="dialog-head">
          <h2 id="core-title">Aeris Core</h2>
          <button className="icon-button" aria-label="Close" onClick={onClose}><X size={17} /></button>
        </header>

        {connected && (
          <div className="segmented core-tabs" role="tablist" aria-label="Aeris Core">
            {tabs.map(([id, label]) => <button key={id} role="tab" aria-selected={tab === id} className={tab === id ? "active" : ""} onClick={() => open(id)}>{label}</button>)}
          </div>
        )}

        {status && !connected && <>
          <p className="note">Aeris Core keeps your teammates, threads and skills in step across your devices, gives a team a shared memory, and logs what teammates do. You host it yourself. It is free for one person and needs a licence for more. Without it, everything stays in this Mac's own database.</p>
          {status.canRunHere && <><h3 className="library-title">On this Mac</h3>
          <ul className="library">
            <li>
              <span><strong>Run it here</strong><small className="wrap">Runs while the app is open. The quickest way to try it.</small></span>
              <button className="ghost compact" disabled={busy !== ""} onClick={() => void runHere(false)}>{busy === "here" ? <><LoaderCircle className="spin" size={13} /> Starting</> : "Start"}</button>
            </li>
          </ul></>}
          <h3 className="library-title">On a server</h3>
          <form className="form core-connect" onSubmit={connect}>
            <label className="wide">Address<input value={url} placeholder="https://core.example.com" spellCheck={false} onChange={(e) => setUrl(e.target.value)} /></label>
            <label className="wide">Access token<input type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} /></label>
            <p className="note wide">Works with Docker, Kubernetes or any other machine; Aeris Core comes with the steps. The token is kept in this Mac's Keychain. Your threads and what teammates remember will be copied to that server. Sign-ins, API keys, plugins and workspace files never are.</p>
            <footer className="dialog-actions wide"><button className="primary" disabled={busy !== "" || !url.trim() || !token.trim()}>{busy === "connect" ? <><LoaderCircle className="spin" size={14} /> Connecting</> : "Connect"}</button></footer>
          </form>
        </>}

        {status && connected && tab === "connection" && <>
          <div className={`connection ${status.lastError ? "offline" : "online"}`}>
            <span>{status.lastError ? "Not in step" : "In step"}</span>
            <small>{status.lastError || `Signed in as ${status.member}. Last synced ${status.lastSync ? relativeTime(status.lastSync) : "never"}${status.lastSync && relativeTime(status.lastSync) !== "now" ? " ago" : ""}.`}</small>
            <button className="ghost compact" disabled={busy !== ""} onClick={() => void act("sync", async () => setStatus(await invoke<CoreStatus>("core_sync_now")))}>
              {busy === "sync" ? <LoaderCircle className="spin" size={13} /> : <RefreshCw size={13} />} Sync now
            </button>
          </div>
          <ul className="library">
            <li><span><strong>{status.mode === "here" ? "Running on this Mac" : status.url}</strong><small className="wrap">{status.mode === "here" ? "Only while the app is open." : "Your own server."}{status.version && ` Version ${status.version}.`}</small></span></li>
            {status.mode === "here" && (
              <li>
                <span>
                  <strong>Let other devices connect</strong>
                  <small className="wrap">{status.network
                    ? <>They connect to <code>{status.networkUrl}</code>. Use your own token on your other devices, and one from Members for someone else. Traffic is not encrypted, so use it only on a network you trust.</>
                    : "Off. Only this Mac can reach it."}</small>
                </span>
                <button className="ghost compact" disabled={busy !== ""} onClick={() => void runHere(!status.network)}>{status.network ? "Turn off" : "Turn on"}</button>
              </li>
            )}
          </ul>
          {made && (
            <div className="core-token" role="status">
              <p>Your own token. Anyone who has it can do everything you can, so keep it to your devices.</p>
              <code>{made.token}</code>
            </div>
          )}
          <p className="note">Disconnecting deletes nothing, here or there.</p>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            {status.mode === "here" && status.network && !made && <button className="ghost" onClick={() => void act("token", async () => setMade({ name: "", token: await invoke<string>("core_own_token") }))}>Show my token</button>}
            <button className="ghost" disabled={busy !== ""} onClick={() => void act("leave", async () => setStatus(await invoke<CoreStatus>("core_disconnect")))}>Disconnect</button>
          </footer>
        </>}

        {connected && tab === "memory" && (editing ? <>
          <div className="form">
            <label className="wide">What everyone should know
              <textarea autoFocus rows={4} maxLength={2000} value={editing.content} placeholder="Invoices go to accounts@example.com by Friday noon." onChange={(e) => setEditing({ ...editing, content: e.target.value })} />
            </label>
            <p className="note wide">Every member, and every member's teammates, can find this. Leave out anything private.</p>
          </div>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            {editing.id && <button className="ghost danger" disabled={busy !== ""} onClick={() => void act("save", async () => { await core({ type: "deleteMemory", id: editing.id }); setEditing(null); await loadMemories(query); })}><Trash2 size={14} /> Delete</button>}
            <button className="ghost" onClick={() => { setEditing(null); setError(""); }}>Cancel</button>
            <button className="primary" disabled={busy !== "" || !editing.content.trim()} onClick={() => void act("save", async () => { await core({ type: "saveMemory", ...editing }); setEditing(null); await loadMemories(query); })}>Save</button>
          </footer>
        </> : <>
          <p className="note">Facts the whole team shares. Teammates look here by themselves when a message touches one, and ask you before they add to it.</p>
          <form className="core-search" onSubmit={(event) => { event.preventDefault(); void loadMemories(query); }}>
            <input aria-label="Search the team memory" value={query} placeholder="Search" onChange={(e) => setQuery(e.target.value)} />
            <button className="ghost compact" disabled={busy !== ""}>Search</button>
          </form>
          <ul className="library">
            {memories?.map((memory) => (
              <li key={memory.id}>
                <span><span className="core-text">{memory.content}</span><small>{memory.bot ? `${memory.bot}, for ${memory.author}` : memory.author} · {new Date(memory.updated_at).toLocaleDateString()}</small></span>
                <button className="icon-button" aria-label="Edit this memory" onClick={() => setEditing({ id: memory.id, content: memory.content })}><Pencil size={14} /></button>
              </li>
            ))}
            {memories?.length === 0 && <li className="library-empty">{query.trim() ? "Nothing matches." : "Nothing is shared yet."}</li>}
          </ul>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions"><button className="primary" onClick={() => { setError(""); setEditing({ id: null, content: "" }); }}><Plus size={14} /> Add a fact</button></footer>
        </>)}

        {connected && tab === "members" && <>
          <p className="note">Each member has their own teammates and threads and shares the team memory. Members can't see each other's threads, but whoever runs the server can read its database. A member connects with the token you give them.</p>
          {plan && (
            <div className={`form-row core-plan ${plan.state}`}>
              <span>{planText(plan)}</span>
              {!plan.fixed && licenseKey === null && <button className="ghost compact" onClick={() => setLicenseKey("")}>{plan.state === "free" ? "Enter a licence" : "Change licence"}</button>}
            </div>
          )}
          {licenseKey !== null && (
            <form className="core-search" onSubmit={(event) => { event.preventDefault(); void act("license", async () => { setPlan(await core<CorePlan>({ type: "setLicense", key: licenseKey })); setLicenseKey(null); }); }}>
              <input autoFocus aria-label="Licence key" value={licenseKey} placeholder="AERIS1.…" spellCheck={false} onChange={(e) => setLicenseKey(e.target.value)} />
              <button type="button" className="ghost compact" onClick={() => { setLicenseKey(null); setError(""); }}>Cancel</button>
              <button className="primary compact" disabled={busy !== "" || !licenseKey.trim()}>Use it</button>
            </form>
          )}
          {made && (
            <div className="core-token" role="status">
              <p>The token for {made.name}. It is shown only now, so pass it on safely.</p>
              <code>{made.token}</code>
              <button className="ghost compact" onClick={() => void navigator.clipboard.writeText(made.token).catch(() => setError("Could not copy. Select the token and copy it yourself."))}>Copy</button>
            </div>
          )}
          <ul className="library">
            {members?.map((member) => (
              <li key={member.id} className={member.active ? "" : "off"}>
                <span><strong>{member.name}</strong><small>{!member.active ? "Removed" : member.role === "admin" ? "Administrator" : "Member"}</small></span>
                {member.active && member.id !== "admin" && <>
                  <button className="ghost compact" disabled={busy !== ""} onClick={() => void act("token", async () => { const { token: fresh } = await core<{ token: string }>({ type: "renewToken", id: member.id }); setMade({ name: member.name, token: fresh }); })}>New token</button>
                  <button className="icon-button" aria-label={`Remove ${member.name}`} title="End their access" disabled={busy !== ""} onClick={() => void act("remove", async () => { await core({ type: "removeMember", id: member.id }); await loadMembers(); })}><Trash2 size={14} /></button>
                </>}
              </li>
            ))}
          </ul>
          {plan && plan.used < plan.seats && <form className="core-search" onSubmit={(event) => { event.preventDefault(); void act("add", async () => {
            const added = await core<{ token: string }>({ type: "addMember", ...newMember });
            setMade({ name: newMember.name, token: added.token });
            setNewMember({ name: "", role: "member" });
            await loadMembers();
          }); }}>
            <input aria-label="New member's name" value={newMember.name} maxLength={60} placeholder="New member's name" onChange={(e) => setNewMember({ ...newMember, name: e.target.value })} />
            <select aria-label="Role" value={newMember.role} onChange={(e) => setNewMember({ ...newMember, role: e.target.value })}>
              <option value="member">Member</option>
              <option value="admin">Administrator</option>
            </select>
            <button className="primary compact" disabled={busy !== "" || !newMember.name.trim()}>Add</button>
          </form>}
          {error && <div className="error-banner">{error}</div>}
        </>}

        {connected && tab === "activity" && <>
          <p className="note">{admin ? "What every member's teammates did and what changed on the server." : "What your teammates did."} Entries can't be changed or deleted. Messages themselves are not logged.</p>
          <ul className="library core-activity">
            {events?.map((event) => (
              <li key={event.number}>
                <span>
                  <span className="core-text"><strong>{event.source === "app" ? event.bot || "A teammate" : event.member}</strong> {ACTIONS[event.action] ?? event.action}: {event.detail}</span>
                  <small>{event.source === "app" && admin ? `${event.member} · ` : ""}{new Date(event.at).toLocaleString()}</small>
                </span>
              </li>
            ))}
            {events?.length === 0 && <li className="library-empty">Nothing yet.</li>}
          </ul>
          {error && <div className="error-banner">{error}</div>}
          {moreEvents && events && <footer className="dialog-actions"><button className="ghost" disabled={busy !== ""} onClick={() => void loadEvents(events[events.length - 1].number)}>Show older</button></footer>}
        </>}

        {!connected && error && <div className="error-banner">{error}</div>}
      </section>
    </div>
  );
}
