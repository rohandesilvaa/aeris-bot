import { Pencil, Plus, X } from "lucide-react";
import type { ClaudeCodeInfo, ClaudeConfig, Provider, SystemVoice, VoiceConfig } from "../types";
import { pickVoice } from "../lib/speech";
import ModelSelect from "./ModelSelect";

type Props = {
  claude: ClaudeConfig;
  claudeInfo: ClaudeCodeInfo | null;
  onClaudeChange: (config: ClaudeConfig) => void;
  onCheckClaude: () => void;
  providers: Provider[];
  /** Opens a provider to change it, or null to add one. */
  onEditProvider: (provider: Provider | null) => void;
  userName: string;
  defaultUserName: string;
  onUserNameChange: (value: string) => void;
  instructions: string;
  defaultInstructions: string;
  onInstructionsChange: (value: string) => void;
  voices: SystemVoice[];
  speechVoice: string;
  onSpeechVoiceChange: (name: string) => void;
  readAloud: boolean;
  onReadAloudChange: (value: boolean) => void;
  onPlaySample: () => void;
  voice: VoiceConfig;
  onVoiceChange: (config: VoiceConfig) => void;
  workspaceDir: string;
  workspacePath: string;
  workspaceError: string;
  onWorkspaceDirChange: (path: string) => void;
  onOpenWorkspace: () => void;
  onClose: () => void;
};

export default function SettingsDrawer(props: Props) {
  const { claude, claudeInfo, voice } = props;
  const ready = Boolean(claudeInfo?.installed && claudeInfo.loggedIn);
  const bestVoice = pickVoice(props.voices, "");
  return (
    <div className="backdrop drawer" role="presentation" onMouseDown={props.onClose}>
      <section className="dialog settings" role="dialog" aria-modal="true" aria-labelledby="settings-title" onMouseDown={(event) => event.stopPropagation()}>
        <header className="dialog-head">
          <h2 id="settings-title">Settings</h2>
          <button className="icon-button" aria-label="Close settings" onClick={props.onClose}><X size={17} /></button>
        </header>
        <div className="form">
          <div className="form-section wide"><h3>You</h3><p>What your teammates call you.</p></div>
          <label className="wide">Your name
            <input value={props.userName} maxLength={40} placeholder={props.defaultUserName || "Your first name"} onChange={(e) => props.onUserNameChange(e.target.value)} />
          </label>

          <div className="form-section wide"><h3>Models</h3><p>What your teammates think with. Each teammate can also have a model of its own, in its profile.</p></div>
          <label className="wide">Default model
            <ModelSelect value={claude.model} providers={props.providers} onChange={(model) => props.onClaudeChange({ ...claude, model })} />
          </label>
          <ul className="library wide">
            {props.providers.map((provider) => (
              <li key={provider.id}>
                <span><strong>{provider.name}</strong><small>{provider.models.join(", ")}</small></span>
                <button className="icon-button" aria-label={`Edit ${provider.name}`} onClick={() => props.onEditProvider(provider)}><Pencil size={14} /></button>
              </li>
            ))}
            {props.providers.length === 0 && <li className="library-empty">Only Claude Code so far. Add the Claude API, OpenAI, Gemini, a model on this Mac, or any other service.</li>}
          </ul>
          <div className="form-row wide">
            <span>Keys are kept in the Keychain.</span>
            <button className="ghost compact" onClick={() => props.onEditProvider(null)}><Plus size={13} /> Add a provider</button>
          </div>

          <div className="form-section wide"><h3>Claude Code</h3><p>The Claude Code CLI on this Mac, signed in with your own Claude account.</p></div>
          <div className={`connection wide ${ready ? "online" : "offline"}`}>
            <span>{ready ? "Ready" : claudeInfo?.installed ? "Signed out" : claudeInfo ? "Not found" : "Checking"}</span>
            <small>{claudeInfo?.message ?? "Checking Claude Code…"}</small>
            <button className="ghost compact" onClick={props.onCheckClaude}>Check again</button>
          </div>
          <label className="wide">Claude Code CLI path
            <input value={claude.binaryPath} placeholder={claudeInfo?.path ?? "Found automatically"} onChange={(e) => props.onClaudeChange({ ...claude, binaryPath: e.target.value })} />
          </label>
          <p className="note wide">A message goes to the company whose model answers it, including anything a teammate reads from the workspace. With Claude Code, that is Anthropic.</p>

          <div className="form-section wide"><h3>Workspace</h3><p>One folder on this Mac that teammates share. They can read it freely; every file write and every command waits for your approval. Nothing outside it can be opened.</p></div>
          <label className="wide">Workspace folder
            <input value={props.workspaceDir} placeholder={props.workspacePath || "~/Aeris Bot Workspace"} onChange={(e) => props.onWorkspaceDirChange(e.target.value)} />
          </label>
          <div className="form-row wide">
            <span>{props.workspaceError || "Leave it empty to use the default folder in your home folder."}</span>
            <button className="ghost compact" onClick={props.onOpenWorkspace}>Show in Finder</button>
          </div>

          <div className="form-section wide"><h3>Aeris</h3><p>How your chief of staff behaves. Other teammates have their own instructions.</p></div>
          <label className="wide">Instructions
            <textarea rows={8} value={props.instructions || props.defaultInstructions} onChange={(e) => props.onInstructionsChange(e.target.value)} />
          </label>
          <div className="form-row wide">
            <span>Restores the instructions Aeris came with.</span>
            <button className="ghost compact" onClick={() => props.onInstructionsChange("")} disabled={!props.instructions}>Reset instructions</button>
          </div>

          <div className="form-section wide"><h3>Voice</h3><p>Replies are read by a macOS voice and your speech is transcribed by Whisper. Both run on this Mac, in English. Voices you download in System Settings appear here.</p></div>
          <label className="wide">Speaking voice
            <select value={props.speechVoice} onChange={(e) => props.onSpeechVoiceChange(e.target.value)}>
              <option value="">Best available{bestVoice ? ` (${bestVoice.name})` : ""}</option>
              {props.voices.map((item) => <option key={`${item.name} ${item.locale}`} value={item.name}>{item.name} ({item.locale.replace("_", "-")})</option>)}
            </select>
          </label>
          <div className="form-row wide">
            <label className="check"><input type="checkbox" checked={props.readAloud} onChange={(e) => props.onReadAloudChange(e.target.checked)} /> Read every reply aloud</label>
            <button className="ghost compact" onClick={props.onPlaySample}>Play a sample</button>
          </div>
          <label className="wide">whisper-cli path<input value={voice.whisperBinaryPath} onChange={(e) => props.onVoiceChange({ ...voice, whisperBinaryPath: e.target.value })} /></label>
          <label className="wide">Whisper model path<input value={voice.whisperModelPath} onChange={(e) => props.onVoiceChange({ ...voice, whisperModelPath: e.target.value })} /></label>
          <label className="wide">ffmpeg path<input value={voice.ffmpegPath} onChange={(e) => props.onVoiceChange({ ...voice, ffmpegPath: e.target.value })} /></label>
        </div>
      </section>
    </div>
  );
}
