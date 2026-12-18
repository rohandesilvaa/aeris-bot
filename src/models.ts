import type { Bot, Provider, ProviderDraft } from "./types";

export const CLAUDE_MODELS = [
  { value: "", label: "Claude Code default" },
  { value: "opus", label: "Opus" },
  { value: "sonnet", label: "Sonnet" },
  { value: "haiku", label: "Haiku" },
];

/** Where the common services are, so nobody has to look the address up. */
export const PRESETS: Array<Pick<ProviderDraft, "name" | "kind" | "baseUrl"> & { keyless?: boolean; about: string }> = [
  { name: "Claude API", kind: "anthropic", baseUrl: "https://api.anthropic.com", about: "An API key from the Claude Console. Usage is billed there, apart from a Claude plan." },
  { name: "OpenAI", kind: "openai", baseUrl: "https://api.openai.com/v1", about: "An API key from OpenAI's platform." },
  { name: "Gemini", kind: "compatible", baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai", about: "An API key from Google AI Studio." },
  { name: "OpenRouter", kind: "compatible", baseUrl: "https://openrouter.ai/api/v1", about: "One key for models from many companies." },
  { name: "Groq", kind: "compatible", baseUrl: "https://api.groq.com/openai/v1", about: "An API key from Groq's console." },
  { name: "DeepSeek", kind: "compatible", baseUrl: "https://api.deepseek.com/v1", about: "An API key from DeepSeek's platform." },
  { name: "Mistral", kind: "compatible", baseUrl: "https://api.mistral.ai/v1", about: "An API key from Mistral's platform." },
  { name: "Ollama", kind: "compatible", baseUrl: "http://localhost:11434/v1", keyless: true, about: "Models on this Mac, so messages stay on it. Start Ollama and download a model first." },
  { name: "LM Studio", kind: "compatible", baseUrl: "http://localhost:1234/v1", keyless: true, about: "Models on this Mac, so messages stay on it. Start the server in LM Studio first." },
  { name: "", kind: "compatible", baseUrl: "", about: "Any service that accepts OpenAI's chat format, such as vLLM, LiteLLM, Azure or Amazon Bedrock." },
];

export const providerModel = (provider: Provider, model: string) => `p:${provider.id}:${model}`;

/** The provider and model a stored value stands for, or null for Claude Code. */
function parse(value: string): { id: string; model: string } | null {
  if (!value.startsWith("p:")) return null;
  const rest = value.slice(2);
  const at = rest.indexOf(":");
  return at < 0 ? null : { id: rest.slice(0, at), model: rest.slice(at + 1) };
}

/** Whether a stored model runs in Claude Code rather than at a provider. */
export const usesClaudeCode = (value: string) => parse(value) === null;

/** The model a teammate thinks with: its own, or else the app's default. */
export const modelOf = (bot: Bot, fallback: string) => bot.model || fallback;

export function modelLabel(value: string, providers: Provider[]): string {
  const chosen = parse(value);
  if (chosen) {
    const provider = providers.find((item) => item.id === chosen.id);
    return provider ? `${chosen.model} (${provider.name})` : "A removed model";
  }
  const name = value.replace(/^claude:/, "");
  const known = CLAUDE_MODELS.find((model) => model.value === name);
  return name ? `Claude ${known?.label ?? name}` : "Claude";
}
