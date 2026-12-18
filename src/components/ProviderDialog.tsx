import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { LoaderCircle, Trash2, X } from "lucide-react";
import { PRESETS } from "../models";
import type { Provider, ProviderDraft } from "../types";

type Props = {
  /** The provider to change, or null to add one. */
  provider: Provider | null;
  onSaved: (provider: Provider | null) => void;
  onClose: () => void;
};

/** How many models are listed at once; the filter finds the rest. */
const SHOWN = 60;

/** Add a model provider, or change one: address, key, and which models to offer. */
export default function ProviderDialog({ provider, onSaved, onClose }: Props) {
  const [draft, setDraft] = useState<ProviderDraft | null>(provider && { id: provider.id, name: provider.name, kind: provider.kind, baseUrl: provider.baseUrl, key: "", models: provider.models });
  const [about, setAbout] = useState("");
  const [found, setFound] = useState<string[]>([]);
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState<"" | "finding" | "saving">("");
  const [error, setError] = useState("");

  async function act(what: "finding" | "saving", work: () => Promise<void>) {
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

  const find = () => act("finding", async () => {
    const models = await invoke<string[]>("find_models", { input: draft });
    setFound(models);
    if (models.length === 0) setError("The provider answered, but it lists no models. Type a model's name instead.");
  });
  const save = () => act("saving", async () => onSaved(await invoke<Provider>("save_provider", { input: draft })));
  const remove = () => act("saving", async () => {
    await invoke("delete_provider", { providerId: draft?.id });
    onSaved(null);
  });

  const wanted = filter.trim();
  // Chosen models stay visible even when the provider did not list them.
  const listed = draft ? [...new Set([...draft.models, ...found])].filter((model) => model.toLowerCase().includes(wanted.toLowerCase())) : [];
  const toggle = (model: string) => draft && setDraft({
    ...draft,
    models: draft.models.includes(model) ? draft.models.filter((item) => item !== model) : [...draft.models, model],
  });
  const addTyped = () => { if (wanted && draft && !draft.models.includes(wanted)) toggle(wanted); setFilter(""); };

  return (
    <div className="backdrop" role="presentation" onMouseDown={onClose}>
      <section className="dialog editor" role="dialog" aria-modal="true" aria-labelledby="provider-title" onMouseDown={(event) => event.stopPropagation()}>
        <header className="dialog-head">
          <h2 id="provider-title">{provider ? `Edit ${provider.name}` : "Add a model provider"}</h2>
          <button className="icon-button" aria-label="Close" onClick={onClose}><X size={17} /></button>
        </header>
        {!draft ? <>
          <p className="note">Choose where the models come from. Teammates keep their tools, skills and approvals with any of them.</p>
          <div className="preset-grid">
            {PRESETS.map((preset) => (
              <button key={preset.name || "other"} onClick={() => { setAbout(preset.about); setDraft({ name: preset.name, kind: preset.kind, baseUrl: preset.baseUrl, key: "", models: [] }); }}>
                <strong>{preset.name || "Another service"}</strong>
                <small>{preset.about}</small>
              </button>
            ))}
          </div>
        </> : <>
          {about && <p className="note">{about}</p>}
          <div className="form">
            <label>Name<input value={draft.name} maxLength={40} placeholder="My models" onChange={(e) => setDraft({ ...draft, name: e.target.value })} /></label>
            <label>Format
              <select value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value as ProviderDraft["kind"] })}>
                <option value="compatible">OpenAI's chat format</option>
                <option value="openai">OpenAI's Responses API</option>
                <option value="anthropic">The Claude API</option>
              </select>
            </label>
            <label className="wide">Address<input value={draft.baseUrl} placeholder="https://models.example.com/v1" spellCheck={false} onChange={(e) => setDraft({ ...draft, baseUrl: e.target.value })} /></label>
            <label className="wide">API key<input type="password" autoComplete="off" value={draft.key} placeholder={provider?.hasKey ? "Saved. Leave empty to keep it." : "Leave empty if the server needs none"} onChange={(e) => setDraft({ ...draft, key: e.target.value })} /></label>
            <p className="note wide">The key is kept in this Mac's Keychain. Messages to a teammate that uses this provider, and anything it reads for them, go to the address above.</p>
            <div className="form-row wide">
              <span>{draft.models.length === 0 ? "Choose the models to offer in the app." : `${draft.models.length} chosen.`}</span>
              <button className="ghost compact" disabled={busy !== "" || !draft.baseUrl.trim()} onClick={() => void find()}>
                {busy === "finding" ? <><LoaderCircle className="spin" size={13} /> Looking</> : "Find models"}
              </button>
            </div>
            <div className="model-picker wide">
              <div>
                <input aria-label="Filter models or type a model's name" value={filter} placeholder="Filter, or type a model's name" spellCheck={false}
                  onChange={(e) => setFilter(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); addTyped(); } }} />
                <button className="ghost compact" disabled={!wanted || draft.models.includes(wanted)} onClick={addTyped}>Add name</button>
              </div>
              {listed.length > 0 && (
                <ul>
                  {listed.slice(0, SHOWN).map((model) => (
                    <li key={model}><label className="check"><input type="checkbox" checked={draft.models.includes(model)} onChange={() => toggle(model)} /> {model}</label></li>
                  ))}
                  {listed.length > SHOWN && <li className="quiet">And {listed.length - SHOWN} more. Type to narrow the list.</li>}
                </ul>
              )}
            </div>
          </div>
          {error && <div className="error-banner">{error}</div>}
          <footer className="dialog-actions">
            {provider && <button className="ghost danger" disabled={busy !== ""} onClick={() => void remove()}><Trash2 size={14} /> Remove provider</button>}
            <button className="ghost" onClick={() => { if (provider) onClose(); else { setDraft(null); setFound([]); setError(""); setFilter(""); } }}>{provider ? "Cancel" : "Back"}</button>
            <button className="primary" disabled={busy !== "" || draft.models.length === 0 || !draft.name.trim()} onClick={() => void save()}>{provider ? "Save changes" : "Add provider"}</button>
          </footer>
        </>}
      </section>
    </div>
  );
}
