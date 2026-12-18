import { mockIPC } from "@tauri-apps/api/mocks";

// Simulated backend for designing the interface in a plain browser
// (`pnpm dev`, then open the Vite URL). Never loaded inside the Tauri app.

type Sink = { onmessage: (event: Record<string, unknown>) => void };

const NOTES: Record<string, string> = {
  researcher: "- Tauri apps pair a Rust core with a web frontend.\n- Commands cross the bridge as JSON over IPC.\n- **Channels** stream data back without polling.",
  analyst: "- Step 1: the webview calls `invoke`.\n- Step 2: Rust runs the command on its async runtime.\n- Step 3: results return as a promise or a channel event.",
  creative: "- Think of it as a waiter between kitchen and table.\n- Risk: large payloads slow the bridge, so stream them.\n- Tip: keep secrets on the Rust side.",
  critic: "- Most reliable: the invoke and channel flow.\n- Gap: nobody mentioned permissions in `capabilities`.\n- The waiter analogy is fine for a short answer.",
};
const REPLY = "Tauri connects your interface to Rust through a small message bridge.\n\n1. The webview calls `invoke(\"command\")` with JSON arguments.\n2. Rust runs the matching command and returns a result.\n3. For long work, Rust streams events back over a **channel**.\n\n| Direction | Tool |\n|---|---|\n| UI to Rust | `invoke` |\n| Rust to UI | Channel events |\n\nKeep secrets on the Rust side, and list each command in `capabilities`.";

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function streamWords(text: string, send: (chunk: string) => void, delay: number) {
  for (const word of text.split(/(?<=\s)/)) {
    send(word);
    await wait(delay);
  }
}

export function installDevMock() {
  const now = Date.now();
  const bots = [
    { id: "aeris", name: "Aeris", title: "Chief of staff", description: "Keeps the big picture and helps with anything.", instructions: "", memory: "- Rohan teaches Grade 10 ICT in Sinhala medium\n- Prefers short bullet-point answers", memoryEnabled: true, workspaceEnabled: true, model: "", createdAt: 0 },
    { id: "bot-guru", name: "Guru", title: "Lesson planner", description: "Plans Grade 10 ICT lessons and notes for Sinhala-medium classes.", instructions: "Write lesson notes as short bullet points.", memory: "", memoryEnabled: true, workspaceEnabled: true, model: "p:prov-1:llama3.3", createdAt: 1 },
  ];
  const chats = [
    { id: "chat-1", title: "How Tauri talks to Rust", createdAt: now, updatedAt: now, promptTokens: 1840, completionTokens: 320, botId: "aeris", members: [] as string[] },
    { id: "chat-2", title: "Plan my week around three priorities", createdAt: now - 1, updatedAt: now - 1, promptTokens: 0, completionTokens: 0, botId: "aeris", members: [] as string[] },
    { id: "chat-3", title: "Sinhala ICT lesson ideas", createdAt: now - 2, updatedAt: now - 2, promptTokens: 0, completionTokens: 0, botId: "bot-guru", members: [] as string[] },
  ];
  const messages = [
    { id: "m1", chatId: "chat-1", role: "user", content: "Explain how Tauri talks to Rust", createdAt: now },
    { id: "m2", chatId: "chat-1", role: "assistant", content: REPLY, createdAt: now + 1 },
  ];
  const skills: Array<Record<string, any>> = [
    { id: "skill-1", name: "Lesson notes", description: "Use when Rohan asks for notes for a new lesson.", instructions: "1. Ask for the topic if it is missing.\n2. Write objectives, key points, one activity, three questions.", createdAt: now },
  ];
  const routines: Array<Record<string, any>> = [
    { id: "routine-1", botId: "aeris", title: "Morning plan", prompt: "List today's three most important tasks.", schedule: "weekdays", time: "07:30", weekday: 0, enabled: true, allowWrites: false, chatId: null, lastRun: null, lastStatus: "", nextRun: now + 3_600_000 },
  ];
  const plugins: Array<Record<string, any>> = [
    { id: "plugin-1", name: "notes", kind: "command", target: "npx -y notes-server ~/Notes", secrets: "", access: "ask", createdAt: now },
  ];
  const providers: Array<Record<string, any>> = [
    { id: "prov-1", name: "Ollama", kind: "compatible", baseUrl: "http://localhost:11434/v1", models: ["llama3.3", "qwen3"], hasKey: false },
  ];
  const core: Record<string, any> = { mode: "", url: "", network: false, canRunHere: true, networkUrl: "", member: "", role: "", version: "0.1.0", lastSync: 0, lastError: "" };
  const members: Array<Record<string, any>> = [{ id: "admin", name: "Admin", role: "admin", created_at: now, active: true }];
  let plan = { state: "free", customer: "", seats: 1, used: 1, expires: 0, fixed: false };
  let memories: Array<Record<string, any>> = [{ id: "tm-1", content: "Term tests are in the second week of March.", author: "Nimal", bot: "Guru", updated_at: now }];
  const coreEvents = [
    { number: 4, at: now, member: "Admin", source: "app", action: "reply.finished", detail: "Claude Code: 2100 tokens read, 180 written", bot: "Aeris" },
    { number: 3, at: now - 60_000, member: "Admin", source: "app", action: "approval.declined", detail: "Run a command: rm -r drafts", bot: "Aeris" },
    { number: 2, at: now - 90_000, member: "Nimal", source: "app", action: "tool.used", detail: "Read notes/networks.md", bot: "Guru" },
    { number: 1, at: now - 99_000, member: "Admin", source: "server", action: "member.added", detail: "Nimal (member)", bot: "" },
  ];
  const google = { connected: false, email: "", clientId: "", hasSecret: false };
  const microsoft = { connected: false, email: "", clientId: "" };
  const connectors: Array<Record<string, any>> = [
    { id: "github", name: "GitHub", about: "Repositories, issues, pull requests and code.", note: "Create a fine-grained personal access token on GitHub, limited to the repositories and permissions you want teammates to have, and paste it here.", signIn: "token", tokenPage: "https://github.com", connected: false, access: "ask" },
    { id: "canva", name: "Canva", about: "Find, create and export designs and presentations.", note: "", signIn: "browser", tokenPage: "", connected: false, access: "ask" },
    { id: "vercel", name: "Vercel", about: "Projects, deployments, logs and Vercel's documentation.", note: "", signIn: "browser", tokenPage: "", connected: false, access: "ask" },
    { id: "spglobal", name: "S&P Global", about: "Company financials, market data and earnings transcripts.", note: "Needs a paid S&P Global (Kensho) data subscription. Without one the sign-in will not go through.", signIn: "browser", tokenPage: "", connected: false, access: "ask" },
  ];
  const listConnectors = () => connectors.map((connector) => ({ ...connector }));
  const waiting = new Map<string, (allow: boolean) => void>();
  mockIPC(async (command, payload) => {
    const args = (payload ?? {}) as Record<string, any>;
    switch (command) {
      case "list_chats": return [...chats];
      case "create_chat": { const chat = { ...chats[1], id: `chat-${Math.random()}`, title: "New chat", botId: args.botId ?? "aeris", members: [] }; chats.unshift(chat); return chat; }
      case "create_group": { const chat = { ...chats[1], id: `group-${Math.random()}`, title: args.title, botId: "group", members: args.members as string[] }; chats.unshift(chat); return { ...chat }; }
      case "list_bots": return bots.map((bot) => ({ ...bot }));
      case "create_bot": { const bot = { ...args.input, id: `bot-${Math.random()}`, createdAt: Date.now() }; bots.push(bot); return { ...bot }; }
      case "update_bot": { const bot = bots.find((item) => item.id === args.botId)!; Object.assign(bot, args.botId === "aeris" ? { memory: args.input.memory, memoryEnabled: args.input.memoryEnabled, model: args.input.model } : args.input); return { ...bot }; }
      case "delete_bot": { bots.splice(bots.findIndex((item) => item.id === args.botId), 1); return null; }
      case "get_chat_messages": return args.chatId === "chat-1" ? messages : [];
      case "get_agent_steps": return args.chatId === "chat-1"
        ? Object.entries(NOTES).map(([agent, content], position) => ({ messageId: "m2", agent, content, position }))
        : [];
      case "workspace_path": return args.configured || "/Users/rohan/Aeris Bot Workspace";
      case "open_workspace": return null;
      case "answer_approval": waiting.get(args.approvalId)?.(args.allow); waiting.delete(args.approvalId); return null;
      case "list_plugins": return plugins.map((plugin) => ({ ...plugin }));
      case "save_plugin": { const plugin = { createdAt: Date.now(), ...args.input, id: args.input.id ?? `plugin-${Math.random()}` }; const at = plugins.findIndex((item) => item.id === plugin.id); if (at >= 0) plugins[at] = plugin; else plugins.push(plugin); return null; }
      case "delete_plugin": plugins.splice(plugins.findIndex((item) => item.id === args.pluginId), 1); return null;
      case "test_plugin": await wait(1200); return { status: "connected", tools: ["list_notes", "add_note"] };
      case "list_skills": return skills.map((skill) => ({ ...skill }));
      case "save_skill": { const skill = { ...args.input, id: args.input.id ?? `skill-${Math.random()}`, createdAt: Date.now() }; const at = skills.findIndex((item) => item.id === skill.id); if (at >= 0) skills[at] = skill; else skills.push(skill); return { ...skill }; }
      case "delete_skill": skills.splice(skills.findIndex((item) => item.id === args.skillId), 1); return null;
      case "draft_skill": await wait(1200); return { name: "Explain a concept", description: "Use when Rohan asks how something works.", instructions: "1. Say what it is in one sentence.\n2. Give three numbered steps.\n3. End with a small table of [the key terms]." };
      case "list_routines": return routines.map((routine) => ({ ...routine }));
      case "save_routine": { const routine = { chatId: null, lastRun: null, lastStatus: "", nextRun: Date.now() + 3_600_000, ...args.input, id: args.input.id ?? `routine-${Math.random()}` }; const at = routines.findIndex((item) => item.id === routine.id); if (at >= 0) routines[at] = routine; else routines.push(routine); return null; }
      case "delete_routine": routines.splice(routines.findIndex((item) => item.id === args.routineId), 1); return null;
      case "run_routine_now": { const routine = routines.find((item) => item.id === args.routineId); if (routine) { routine.lastStatus = "Done"; routine.lastRun = Date.now(); routine.chatId = "chat-2"; } return null; }
      case "sync_settings": return null;
      case "list_providers": return providers.map((provider) => ({ ...provider }));
      case "find_models": await wait(900); if (!args.input.baseUrl.startsWith("http")) throw "Enter a full address, such as https://example.com."; return ["model-large", "model-medium", "model-small", "vendor/model-with-a-rather-long-name-for-a-narrow-list:free"];
      case "save_provider": { const { key, ...rest } = args.input; const provider = { ...rest, id: rest.id ?? `prov-${Math.random()}`, hasKey: Boolean(key) }; const at = providers.findIndex((item) => item.id === provider.id); if (at >= 0) providers[at] = provider; else providers.push(provider); return { ...provider }; }
      case "delete_provider": providers.splice(providers.findIndex((item) => item.id === args.providerId), 1); bots.forEach((bot) => { if (bot.model.startsWith(`p:${args.providerId}:`)) bot.model = ""; }); return null;
      case "core_status": return { ...core };
      case "core_connect": await wait(900); if (args.token === "wrong") throw "Aeris Core did not accept the access token."; return { ...Object.assign(core, { mode: "server", url: args.url, network: false, member: "Nimal", role: "member", lastSync: Date.now() }) };
      case "core_run_here": await wait(700); return { ...Object.assign(core, { mode: "here", url: "", network: args.network, networkUrl: args.network ? "http://rohans-mac.local:4700" : "", member: "Admin", role: "admin", lastSync: Date.now() }) };
      case "core_disconnect": return { ...Object.assign(core, { mode: "", url: "" }) };
      case "core_own_token": return "aeris_example_token_for_the_preview_only_0000000000000000";
      case "core_sync_now": await wait(700); core.lastSync = Date.now(); return { ...core };
      case "core_request": {
        const request = args.request as Record<string, any>;
        await wait(150);
        if (request.type === "license") return { ...plan, used: members.filter((member) => member.active).length };
        if (request.type === "setLicense") { if (!String(request.key).startsWith("AERIS1.")) throw "That is not a valid Aeris Core licence key."; plan = { ...plan, state: "active", customer: "Sunrise College", seats: 5, expires: Date.now() / 1000 + 31_536_000 }; return { ...plan }; }
        if (request.type === "members") return members.map((member) => ({ ...member }));
        if (request.type === "addMember") { members.push({ id: `m-${members.length + 1}`, name: request.name, role: request.role, created_at: Date.now(), active: true }); return { token: "aeris_example_token_for_the_preview_only_0000000000000000" }; }
        if (request.type === "removeMember") { members.find((member) => member.id === request.id)!.active = false; return {}; }
        if (request.type === "renewToken") return { token: "aeris_example_token_for_the_preview_only_0000000000000000" };
        if (request.type === "memories") return memories.filter((memory) => memory.content.toLowerCase().includes(String(request.query).toLowerCase()));
        if (request.type === "saveMemory") { const known = memories.find((memory) => memory.id === request.id); if (known) known.content = request.content; else memories.unshift({ id: `tm-${Math.random()}`, content: request.content, author: "Admin", bot: "", updated_at: Date.now() }); return {}; }
        if (request.type === "deleteMemory") { memories = memories.filter((memory) => memory.id !== request.id); return {}; }
        return coreEvents;
      }
      case "default_user_name": return "Rohan";
      case "google_status": return { ...google };
      case "open_google_setup": return null;
      case "google_connect": {
        await wait(1500);
        if (!String(args.clientId).endsWith(".apps.googleusercontent.com")) throw "The client ID should end with .apps.googleusercontent.com.";
        Object.assign(google, { connected: true, email: "you@gmail.com", clientId: args.clientId, hasSecret: true });
        return { ...google };
      }
      case "microsoft_status": return { ...microsoft };
      case "open_microsoft_setup": case "open_connector_token_page": return null;
      case "microsoft_connect": await wait(1500); Object.assign(microsoft, { connected: true, email: "you@outlook.com", clientId: args.clientId }); return { ...microsoft };
      case "microsoft_disconnect": Object.assign(microsoft, { connected: false, email: "" }); return { ...microsoft };
      case "list_connectors": return listConnectors();
      case "connect_connector": { await wait(1500); connectors.find((item) => item.id === args.connectorId)!.connected = true; return listConnectors(); }
      case "disconnect_connector": { connectors.find((item) => item.id === args.connectorId)!.connected = false; return listConnectors(); }
      case "set_connector_access": { connectors.find((item) => item.id === args.connectorId)!.access = args.access; return listConnectors(); }
      case "test_connector": await wait(1200); return { status: "connected", tools: ["list_projects", "list_deployments", "get_deployment", "search_docs"] };
      case "google_disconnect": Object.assign(google, { connected: false, email: "" }); return { ...google };
      case "list_voices": return [{ name: "Ava (Premium)", locale: "en_US" }, { name: "Samantha", locale: "en_US" }, { name: "Daniel", locale: "en_GB" }];
      case "speak": await wait(3000); return true;
      case "stop_speaking": return null;
      case "default_persona": return "Your name is Aeris. You are the chief of staff on Rohan's private AI team in the Aeris Bot app.";
      case "check_claude_code": return { installed: true, loggedIn: true, path: "/usr/local/bin/claude", message: "Claude Code ready" };
      case "stream_chat": {
        const { request, onEvent } = args as { request: Record<string, any>; onEvent: Sink };
        const base = { requestId: request.requestId, chatId: request.chatId };
        const emit = (event: Record<string, unknown>) => onEvent.onmessage({ ...base, ...event });
        const thread = chats.find((chat) => chat.id === request.chatId);
        if (thread?.members.length) {
          // Group thread: mentioned teammates answer in order, else the lead.
          const text = String(request.content).toLowerCase();
          const mentioned = thread.members.filter((id) => text.includes(`@${bots.find((bot) => bot.id === id)?.name.toLowerCase()}`));
          const responders = mentioned.length ? mentioned : [thread.members[0]];
          for (const [index, botId] of responders.entries()) {
            const messageId = index === 0 ? request.assistantMessageId : `m-${Math.random()}`;
            emit({ type: "message", messageId, agent: botId });
            await wait(600);
            await streamWords(`Here is my part, as ${bots.find((bot) => bot.id === botId)?.name}: start with what a network is, then LAN and WAN.`, (content) => emit({ type: "chunk", content }), 45);
          }
          emit({ type: "done", title: thread.title });
          return null;
        }
        if (/ask|guru/i.test(String(request.content)) && request.chatId !== "chat-3") {
          await wait(400);
          emit({ type: "handoff", agent: "bot-guru", status: "start", content: "Rohan needs a three-point outline for the first networks lesson." });
          await streamWords("- What a network is\n- LAN and WAN\n- A cable-making activity", (content) => emit({ type: "handoff", agent: "bot-guru", status: "chunk", content }), 60);
          emit({ type: "handoff", agent: "bot-guru", status: "done" });
        }
        if (request.teamMode) {
          const run = async (agent: string) => {
            emit({ type: "agent", agent, status: "start" });
            await streamWords(NOTES[agent], (content) => emit({ type: "agent", agent, status: "chunk", content }), 55);
            emit({ type: "agent", agent, status: "done" });
          };
          await wait(400);
          await Promise.all(["researcher", "analyst", "creative"].map(run));
          await run("critic");
        }
        // A message that mentions a file shows the workspace flow.
        if (/file|save|write/i.test(String(request.content))) {
          await wait(500);
          emit({ type: "tool", tool: "Glob", content: "Looked for files matching notes/*.md" });
          await wait(500);
          const approvalId = `approval-${Math.random()}`;
          emit({ type: "approval", approvalId, tool: "Write", content: "Write the file notes/networks.md", message: "# Networks\n\n- LAN: one building\n- WAN: many places" });
          const allowed = await new Promise<boolean>((resolve) => waiting.set(approvalId, resolve));
          emit({ type: "tool", tool: "Write", content: allowed ? "Wrote notes/networks.md" : "Not allowed: Wrote notes/networks.md" });
        }
        await wait(500);
        await streamWords(REPLY, (content) => emit({ type: "chunk", content }), 45);
        emit({ type: "usage", promptTokens: 2100, completionTokens: 180, tokensPerSecond: 42.5 });
        emit({ type: "done", title: String(request.content).slice(0, 42) });
        return null;
      }
      default: return null;
    }
  });
}
