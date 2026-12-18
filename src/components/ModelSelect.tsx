import { CLAUDE_MODELS, modelLabel, providerModel } from "../models";
import type { Provider } from "../types";

type Props = {
  value: string;
  providers: Provider[];
  /** Set for a teammate: the app's default, offered as "same as the app". */
  appDefault?: string;
  onChange: (value: string) => void;
};

/** Every model there is: Claude Code's, then each provider's. */
export default function ModelSelect({ value, providers, appDefault, onChange }: Props) {
  const forBot = appDefault !== undefined;
  // A teammate's empty value means "the app's default", so Claude Code's own
  // default needs a name of its own there.
  const claudeValue = (model: string) => (forBot ? `claude:${model}` : model);
  const known = value === ""
    || CLAUDE_MODELS.some((model) => claudeValue(model.value) === value)
    || providers.some((provider) => provider.models.some((model) => providerModel(provider, model) === value));
  return (
    <select value={value} onChange={(e) => onChange(e.target.value)}>
      {forBot && <option value="">Same as the app ({modelLabel(appDefault, providers)})</option>}
      <optgroup label="Claude Code">
        {CLAUDE_MODELS.map((model) => <option key={model.value} value={claudeValue(model.value)}>{model.label}</option>)}
      </optgroup>
      {providers.map((provider) => (
        <optgroup key={provider.id} label={provider.name}>
          {provider.models.map((model) => <option key={model} value={providerModel(provider, model)}>{model}</option>)}
        </optgroup>
      ))}
      {!known && <option value={value}>{modelLabel(value, providers)}</option>}
    </select>
  );
}
