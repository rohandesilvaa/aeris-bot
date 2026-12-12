<p align="center">
  <img src="docs/banner.svg" alt="Aeris Bot: a private team of AI teammates, as a native macOS app" width="100%">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/macOS-native_app-000000?logo=apple&logoColor=white" alt="Native macOS app">
  <img src="https://img.shields.io/badge/Tauri_2-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2">
  <img src="https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/React-20232A?logo=react&logoColor=61DAFB" alt="React">
  <img src="https://img.shields.io/badge/TypeScript-3178C6?logo=typescript&logoColor=white" alt="TypeScript">
  <img src="https://img.shields.io/badge/SQLite-003B57?logo=sqlite&logoColor=white" alt="SQLite">
  <img src="https://img.shields.io/badge/Claude_Code-D97757?logo=anthropic&logoColor=white" alt="Claude Code">
  <img src="https://img.shields.io/badge/tests-67_passing-2EA043" alt="67 tests passing">
</p>

**Aeris Bot** is a private team of AI teammates, as a macOS app. Built with Tauri, Rust, React, and SQLite. Every teammate thinks with Claude through the Claude Code CLI: it remembers what matters, asks other teammates for help, brings in parallel specialists for hard questions, uses your tools (Gmail, Outlook, GitHub and more) and never writes a file, sends an email or runs a command without your approval.

<p align="center">
  <img src="docs/demo.gif" alt="Demo: Aeris answers with four specialists working in parallel, then asks Guru for help and waits for approval before writing a file" width="100%">
  <br>
  <sub>Interface walkthrough recorded in the browser preview (<code>src/devMock.ts</code>), which simulates the replies. <a href="docs/demo.mp4">MP4 version</a>.</sub>
</p>

## Highlights

- **A team, not a chatbot.** Each teammate has its own role, instructions, threads and long-term memory. Group threads hold two to six teammates.
- **Parallel specialists.** Atlas (research), Vega (reasoning) and Nova (ideas) work at the same time, Argus reviews their notes, then the teammate writes the answer.
- **Real tools, with guard rails.** Gmail, Google Calendar and Drive, Outlook and OneDrive, GitHub, Canva, Vercel and your own MCP plugins. Every email, event, file write and shell command waits for your **Allow**.
- **Works while you're away.** Routines send a teammate the same request on a schedule. Commands never run in a routine, no email is sent, and file writes happen only if you turned that on for the routine.
- **Voice.** Speech is transcribed on the Mac by `whisper-server`; replies are read aloud by macOS voices, with a hologram face that shows whether the teammate is listening, working or replying.
- **Local first.** Chats, memory and settings live in a local SQLite database. Messages leave the Mac only to generate replies.

## By the numbers

| | |
|---|---|
| Rust core | ~7,200 lines in 19 modules, 51 Tauri commands |
| Interface | ~2,700 lines of React + TypeScript |
| Tests | **67 Rust unit tests, all passing** (`cargo test`) |
| Tool access levels | off · ask before every use · allowed, per plugin and connector |
| Specialists per hard question | 4 (3 in parallel + 1 reviewer) |

## Architecture

<img src="docs/architecture.svg" alt="Architecture: React interface and Rust core in a Tauri app, SQLite, workspace folder, whisper-server, Claude Code CLI, Anthropic Claude, MCP tool servers and approvals" width="100%">

<img src="docs/reply-flow.svg" alt="How a reply with Specialists is made: your message, Atlas, Vega and Nova in parallel, Argus reviews, the teammate writes the reply, Haiku updates memory" width="100%">

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/specialists.png" alt="Atlas, Vega and Nova working in parallel while Argus waits to review"><br><sub>Specialists working in parallel</sub></td>
    <td width="50%"><img src="docs/approval.png" alt="Aeris asks Guru for help and asks for approval before writing notes/networks.md"><br><sub>A handoff to Guru, then an approval before a file write</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/voice.png" alt="Voice mode with the hologram face"><br><sub>Voice mode with the hologram face</sub></td>
    <td width="50%"><img src="docs/plugins.png" alt="Plugins: Google, Microsoft, GitHub, Canva, Vercel, S&amp;P Global and your own MCP plugins"><br><sub>Accounts, connectors and your own MCP plugins</sub></td>
  </tr>
</table>

## What it does

- **Teammates.** Aeris, the chief of staff, is always there. Add your own teammates, each with a name, a role, a description of what it owns, and instructions for how it works.
- **Threads.** Each teammate has its own conversation threads, stored in a local SQLite database.
- **Memory.** After each reply a teammate updates a short list of lasting facts (preferences, projects, decisions). The list is carried into every thread with that teammate, and you can read, edit, or clear it.
- **Specialists.** Turn on "Specialists" for a message and four agents work first: Atlas (research, with web search), Vega (reasoning), and Nova (ideas) run in parallel, Argus reviews their notes, and the teammate writes the final reply. Their notes are saved with the reply.
- **Handoffs.** Any teammate can ask another for help with the `ask_teammate` tool. The other teammate answers with its own instructions and memory, and the question and answer are shown and saved with the reply.
- **Groups.** A group thread has two to six teammates. The first one leads and answers by default; `@name` chooses who answers, and several mentions answer in that order. Each teammate sees the whole thread, labelled by author.
- **Skills.** A shared library of saved procedures. Teammates see each skill's name and when to use it, and load the full steps with the `use_skill` tool when a task calls for it. "Save as skill" under a reply drafts one from the thread for you to review.
- **Routines.** A routine sends a teammate the same request on a schedule (hourly, daily, Monday to Friday, or weekly) and keeps the replies in one thread. Routines run while the app is open; a missed run is caught up once at the next start. Nobody is there to approve, so commands never run in a routine, and file writes go ahead only if you turned that on for the routine.
- **Plugins.** Add outside tool servers (MCP) by command or URL. Each plugin is off, asks before every use, or is allowed without asking. Plugins are passed to Claude Code only for a teammate's own reply; Claude Code's own MCP configuration is never loaded. Keys are stored unencrypted in the app's database.
- **Google.** Connect a Google account in Plugins and teammates can search and read your Gmail, send email, read your calendar and add events, find and read Drive files (Docs, Sheets, Slides, text files), and create new Docs and Sheets. Every email sent, event added and file created waits for your approval; existing files cannot be changed. You sign in with an OAuth client you create yourself in Google Cloud (the dialog lists the steps).
- **Microsoft.** Connect a Microsoft account for Outlook mail, the Outlook calendar and OneDrive, through Microsoft Graph, with the same approval rules. You sign in with an app you register yourself in Microsoft Entra. Office files in OneDrive are found but not read; plain text files are.
- **Connectors.** GitHub, Canva, Vercel and S&P Global are set up in the app and use each service's own tool server (MCP). Canva, Vercel and S&P Global sign in on the service's page in the browser; GitHub takes a personal access token. S&P Global needs a paid data subscription. A connected connector behaves like a plugin: off, ask before every use, or allowed.
- **Approvals in routines.** In a routine nothing that needs approval goes ahead, so no email is sent, no event added and no file created.
- **Where sign-ins are kept.** All sign-ins and tokens are stored unencrypted in the app's database, and the app talks to each service directly.
- **Workspace.** Teammates share one folder on this Mac (`~/Aeris Bot Workspace` by default). A teammate with workspace access can read files there freely; every file write and every shell command waits for your approval in the thread. Files outside the folder cannot be opened by the file tools. What a teammate did is listed above its reply.
- **Voice.** Speak to a teammate (transcribed on this Mac by `whisper-server`) and hear replies read by a macOS voice. A hologram face shows whether the teammate is listening, working, or replying.

## Model

Claude Code is the only model provider. The Rust backend runs `claude -p` and reads its JSON stream. A teammate's own reply runs in the workspace folder in Claude Code's restricted mode, with permission questions answered by the app. Specialists and memory updates run in an empty folder with no file or command tools.

Sign in once in Terminal:

```bash
claude auth login
```

Choose the Claude model in Settings. Memory updates always use Haiku. Settings also holds the name teammates call you; left empty, it is the first name on your Mac account.

## Development

Requirements: Node.js 20+, Rust stable, and the Claude Code CLI. Voice also needs `ffmpeg` and `whisper.cpp`.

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

The database is `aeris.sqlite3` in the app's Application Support directory, under the identifier `com.rohan.aeris-local`. Chats and memory stay on this Mac. Messages are sent to Anthropic to generate replies.

## Layout

| Path | What it holds |
|---|---|
| `src/App.tsx` | App state and the three-column layout |
| `src/components/` | Hologram face, teammate editor, settings, specialists card |
| `src-tauri/src/inference.rs` | The chat command and system prompts |
| `src-tauri/src/agents.rs` | The specialist team |
| `src-tauri/src/claude_code.rs` | Running the Claude Code CLI and reading its stream |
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
