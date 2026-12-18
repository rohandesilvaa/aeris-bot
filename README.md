<p align="center">
  <img src="docs/banner.svg" alt="Aeris Bot: a private team of AI teammates, on any model you choose. Open source, self-hosted, native macOS." width="100%">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache_2.0-8EDEFF" alt="Apache 2.0 licence"></a>
  <img src="https://img.shields.io/badge/version-0.7.0-8EDEFF" alt="Version 0.7.0">
  <img src="https://img.shields.io/badge/macOS-native_app-000000?logo=apple&logoColor=white" alt="Native macOS app">
  <img src="https://img.shields.io/badge/Tauri_2-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2">
  <img src="https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/React-20232A?logo=react&logoColor=61DAFB" alt="React">
  <img src="https://img.shields.io/badge/TypeScript-3178C6?logo=typescript&logoColor=white" alt="TypeScript">
  <img src="https://img.shields.io/badge/SQLite-003B57?logo=sqlite&logoColor=white" alt="SQLite">
  <img src="https://img.shields.io/badge/tests-100_passing-2EA043" alt="100 tests passing">
</p>

**Aeris Bot** is an open source macOS app that gives you a private team of AI teammates. Each one has its own role, memory and model: Claude, OpenAI, Gemini, OpenRouter, a model running on your own Mac, and more. They ask each other for help, bring in parallel specialists for hard questions, and use your tools (Gmail, Outlook, GitHub and others). No file is written, no email is sent and no command runs without your approval.

<p align="center">
  <img src="docs/demo.gif" alt="Demo: Aeris answers with specialists, asks Guru for help and waits for approval before writing a file; then a model provider is added, Guru gets a new model, and Aeris Core shows the team memory and activity" width="100%">
  <br>
  <sub>Recorded in the browser preview (<code>src/devMock.ts</code>), which simulates the replies. <a href="docs/demo.mp4">MP4 version</a>.</sub>
</p>

## New in 0.7

- **Any model.** Add the Claude API, OpenAI, Gemini, OpenRouter, Groq, DeepSeek, Mistral, Ollama, LM Studio, or any service with OpenAI's chat format, and choose a model for each teammate.
- **Aeris Core.** Connect a server you host to keep your devices in step, share a team memory and log what teammates do.
- **Keys in the Keychain.** Model keys never touch the app's database.
- **Open source** under the Apache License 2.0.

## Highlights

- **A team, not a chatbot.** Each teammate has its own role, instructions, threads and long-term memory. Group threads hold two to six teammates.
- **Any model, per teammate.** One teammate can think with Claude, the next with a model that runs on your Mac. Tools, skills and approvals work the same with each.
- **Parallel specialists.** Atlas (research), Vega (reasoning) and Nova (ideas) work at the same time, Argus reviews their notes, then the teammate writes the answer.
- **Real tools, with guard rails.** Gmail, Google Calendar and Drive, Outlook and OneDrive, GitHub, Canva, Vercel and your own MCP plugins. Every email, event, file write and shell command waits for your **Allow**.
- **Works while you're away.** Routines send a teammate the same request on a schedule. Commands never run in a routine, no email is sent, and file writes happen only if you turned that on for the routine.
- **Voice.** Speech is transcribed on the Mac by `whisper-server`; replies are read aloud by macOS voices, with a hologram face that shows whether the teammate is listening, working or replying.
- **Local first, yours to host.** Chats, memory and settings live in a SQLite database on your Mac. Nothing else is needed.

## Design

### Any model, the same teammate

<img src="docs/models.svg" alt="A teammate with its own instructions and memory runs on any one of Claude Code, the Claude API, OpenAI, a compatible provider or a local model. The model asks for a tool, you allow it, the result goes back to the model, until the reply is finished." width="100%">

### A reply with Specialists

<img src="docs/reply-flow.svg" alt="Your message goes to Atlas, Vega and Nova in parallel, Argus reviews their notes, the teammate writes the reply, and its memory is updated" width="100%">

### The app and Aeris Core

<img src="docs/core.svg" alt="The open source app keeps sign-ins, keys, plugin secrets, workspace files and routines on each Mac. Teammates, their memory, threads and skills are kept in step with Aeris Core, which also holds the team memory and an audit log." width="100%">

## Architecture

<img src="docs/architecture.svg" alt="On your Mac: a React interface and a Rust core in one Tauri app, with SQLite, the Keychain, a workspace folder and whisper-server. Replies come from the Claude Code CLI or the app's own model engine, which reaches Anthropic, other providers or local models. Tool servers and the optional Aeris Core are outside." width="100%">

| | |
|---|---|
| Rust core | ~12,000 lines in 26 modules, 61 Tauri commands |
| Interface | ~3,900 lines of React, TypeScript and CSS |
| Tests | **100 Rust tests, all passing** (`cargo test`) |
| Ways to reach a model | Claude Code, the Claude API, OpenAI's Responses API, OpenAI's chat format |
| Tool access levels | off · ask before every use · allowed, per plugin and connector |

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/specialists.png" alt="Atlas, Vega and Nova are done and Argus is reviewing their notes"><br><sub>Specialists working on a question</sub></td>
    <td width="50%"><img src="docs/screenshots/approval.png" alt="Aeris asks Guru for help and asks for approval before writing notes/networks.md"><br><sub>A handoff to Guru, then an approval before a file write</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/models.png" alt="Adding a model provider: Claude API, OpenAI, Gemini, OpenRouter, Groq, DeepSeek, Mistral, Ollama, LM Studio or another service"><br><sub>Adding a model provider</sub></td>
    <td width="50%"><img src="docs/screenshots/core.png" alt="Aeris Core's activity log, with an approval that was declined"><br><sub>Aeris Core: what teammates did, and what was declined</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/voice.png" alt="Voice mode with the hologram face"><br><sub>Voice mode with the hologram face</sub></td>
    <td width="50%"><img src="docs/screenshots/plugins.png" alt="Plugins: Google, Microsoft, GitHub, Canva, Vercel, S&amp;P Global and your own MCP plugins"><br><sub>Accounts, connectors and your own MCP plugins</sub></td>
  </tr>
</table>

## What it does

- **Teammates.** Aeris, the chief of staff, is always there. Add your own teammates, each with a name, a role, a description of what it owns, and instructions for how it works.
- **Threads.** Each teammate has its own conversation threads, stored in a local SQLite database.
- **Memory.** After each reply a teammate updates a short list of lasting facts (preferences, projects, decisions). The list is carried into every thread with that teammate, and you can read, edit, or clear it.
- **Specialists.** Turn on "Specialists" for a message and four agents work first: Atlas (research, with the web), Vega (reasoning), and Nova (ideas) run in parallel, Argus reviews their notes, and the teammate writes the final reply. Their notes are saved with the reply.
- **Handoffs.** Any teammate can ask another for help with the `ask_teammate` tool. The other teammate answers with its own instructions and memory, and the question and answer are shown and saved with the reply.
- **Groups.** A group thread has two to six teammates. The first one leads and answers by default; `@name` chooses who answers, and several mentions answer in that order. Each teammate sees the whole thread, labelled by author.
- **Skills.** A shared library of saved procedures. Teammates see each skill's name and when to use it, and load the full steps with the `use_skill` tool when a task calls for it. "Save as skill" under a reply drafts one from the thread for you to review.
- **Routines.** A routine sends a teammate the same request on a schedule (hourly, daily, Monday to Friday, or weekly) and keeps the replies in one thread. Routines run while the app is open; a missed run is caught up once at the next start. Nobody is there to approve, so commands never run in a routine, and file writes go ahead only if you turned that on for the routine.
- **Plugins.** Add outside tool servers (MCP) by command or URL. Each plugin is off, asks before every use, or is allowed without asking. Plugins are used only for a teammate's own reply, and Claude Code's own MCP configuration is never loaded. Keys are stored unencrypted in the app's database.
- **Google.** Connect a Google account in Plugins and teammates can search and read your Gmail, send email, read your calendar and add events, find and read Drive files (Docs, Sheets, Slides, text files), and create new Docs and Sheets. Every email sent, event added and file created waits for your approval; existing files cannot be changed. You sign in with an OAuth client you create yourself in Google Cloud (the dialog lists the steps).
- **Microsoft.** Connect a Microsoft account for Outlook mail, the Outlook calendar and OneDrive, through Microsoft Graph, with the same approval rules. You sign in with an app you register yourself in Microsoft Entra. Office files in OneDrive are found but not read; plain text files are.
- **Connectors.** GitHub, Canva, Vercel and S&P Global are set up in the app and use each service's own tool server (MCP). Canva, Vercel and S&P Global sign in on the service's page in the browser; GitHub takes a personal access token. S&P Global needs a paid data subscription. A connected connector behaves like a plugin: off, ask before every use, or allowed.
- **Approvals in routines.** In a routine nothing that needs approval goes ahead, so no email is sent, no event added and no file created.
- **Where sign-ins are kept.** Model keys and the Aeris Core token are in the Mac's Keychain. Google, Microsoft and connector sign-ins are stored unencrypted in the app's database. The app talks to each service directly.
- **Workspace.** Teammates share one folder on this Mac (`~/Aeris Bot Workspace` by default). A teammate with workspace access can read files there freely; every file write and every shell command waits for your approval in the thread. Files outside the folder cannot be opened by the file tools. What a teammate did is listed above its reply.
- **Voice.** Speak to a teammate (transcribed on this Mac by `whisper-server`) and hear replies read by a macOS voice. A hologram face shows whether the teammate is listening, working, or replying.

## Models

Settings has the default model, and each teammate can have one of its own in its profile.

**Claude Code** is there from the start. The Rust backend runs `claude -p` and reads its JSON stream. A teammate's own reply runs in the workspace folder in Claude Code's restricted mode, with permission questions answered by the app. Specialists and memory updates run in an empty folder with no file or command tools.

Sign in to Claude Code once in Terminal:

```bash
claude auth login
```

Memory updates use Haiku.

**Other providers** are added in Settings, under Models:

| Format | For |
|---|---|
| The Claude API | An API key from the Claude Console (official Rust SDK) |
| OpenAI's Responses API | OpenAI |
| OpenAI's chat format | Gemini, OpenRouter, Groq, DeepSeek, Mistral, Ollama, LM Studio, and any other service that accepts it |

With these the app runs the tool loop itself (`llm.rs`), with the same tools, plugins and approvals. Things to know:

- Keys are kept in the Mac's Keychain. Plain `http://` addresses are accepted only on this Mac and the local network.
- OpenAI and current Claude models search the web at the provider. Others can read a page by its address but not search, and are told so.
- Memory updates use the teammate's own model, so what you tell it goes to that provider only.
- A model that can't use tools still answers, and is told that it has none.
- Running Aeris Bot for other people on your own Claude plan is not allowed by [Anthropic's terms](https://code.claude.com/docs/en/legal-and-compliance). Each person signs in with their own account, or you use an API key.

Settings also holds the name teammates call you; left empty, it is the first name on your Mac account.

## Aeris Core

Aeris Core is a separate, closed-source program that you host yourself: on your Mac, in Docker, on Kubernetes or on any server. It is free for one person on all of their devices, and needs a licence for a team. Aeris Bot works fully without it.

Connected to one, the app:

- keeps teammates, their memory, threads and skills in step across your devices;
- shares a **team memory** between members: teammates look in it by themselves and ask you before they add to it;
- sends an **audit log** of what teammates did, what you allowed or declined, and which model answered. Messages are not in the log.

Open **Core** in the sidebar to connect to one by its address and a token. When the `aeris-core` program is on your Mac, the app can also start it for you. An app built from this source code does not include it.

Google, Microsoft and connector sign-ins, API keys, plugins, routines and workspace files are never sent. A teammate that arrives from another device has no access to this Mac's workspace folder until you turn it on here.

## Development

Requirements: Node.js 20+, Rust 1.94.1 or later, and the Claude Code CLI if you want to use it. Voice also needs `ffmpeg` and `whisper.cpp`.

```bash
pnpm install
```

```bash
./node_modules/.bin/tauri dev
```

To design the interface in a plain browser, run `./node_modules/.bin/vite` and open http://127.0.0.1:1420. Outside the Tauri window the app uses a simulated backend (`src/devMock.ts`).

Build the macOS app:

```bash
./node_modules/.bin/tauri build
```

The app is written to `src-tauri/target/release/bundle/macos/Aeris Bot.app`, with a disk image for installing it in `src-tauri/target/release/bundle/dmg/`. The build is not signed with an Apple developer certificate, so it is meant for the Mac it was built on.

## Data

The database is `aeris.sqlite3` in the app's Application Support directory, under the identifier `com.rohan.aeris-local`. Chats and memory stay on this Mac unless you connect Aeris Core. Messages are sent to the provider of the teammate's model to generate replies.

## Layout

| Path | What it holds |
|---|---|
| `src/App.tsx` | App state and the three-column layout |
| `src/components/` | Hologram face, teammate editor, settings, models, Aeris Core, specialists card |
| `src/models.ts` | Model choices and the known providers |
| `src-tauri/src/inference.rs` | The chat command and system prompts |
| `src-tauri/src/agents.rs` | The specialist team |
| `src-tauri/src/claude_code.rs` | Running the Claude Code CLI and reading its stream |
| `src-tauri/src/llm.rs` | Replies from other models, and their tool loop |
| `src-tauri/src/providers.rs`, `secrets.rs` | Model providers, and their keys in the Keychain |
| `src-tauri/src/files.rs`, `web.rs`, `mcp.rs` | Workspace tools, reading web pages and plugins for those models |
| `src-tauri/src/core_link.rs` | Sync, team memory and audit with Aeris Core |
| `src-tauri/src/memory.rs` | Long-term memory rules |
| `src-tauri/src/plugins.rs` | Plugins (MCP servers) and their access rules |
| `src-tauri/src/google.rs` | Google sign-in and the Gmail, Calendar and Drive tools |
| `src-tauri/src/microsoft.rs` | Microsoft sign-in and the Outlook and OneDrive tools |
| `src-tauri/src/connectors.rs` | Built-in connectors and signing in to their tool servers |
| `src-tauri/src/signin.rs`, `toolkit.rs` | Browser sign-in and shared tool helpers |
| `src-tauri/src/skills.rs` | The skills library and drafting a skill from a thread |
| `src-tauri/src/routines.rs` | Routines and their scheduler |
| `src-tauri/src/database.rs` | SQLite schema, teammates, threads |
| `src-tauri/src/voice.rs` | Local speech transcription |

## License

The source code here is open source under the [Apache License 2.0](LICENSE). The names Aeris Bot and Aeris Core and the logo are not part of that licence (see [NOTICE](NOTICE)), and Aeris Core has its own terms.
