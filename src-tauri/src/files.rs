//! The workspace tools for models that do not run in Claude Code: the same
//! names and inputs as Claude Code's, kept inside the workspace folder.

use crate::claude_code::search_path;
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

const MAX_READ_CHARS: usize = 40_000;
const MAX_OUTPUT_CHARS: usize = 20_000;
const MAX_FILE_BYTES: u64 = 5_000_000;
const MAX_FOUND: usize = 200;
const COMMAND_TIME: Duration = Duration::from_secs(120);
/// Folders that are never worth searching.
const SKIPPED: [&str; 3] = [".git", "node_modules", "target"];

pub struct FileTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    /// The user approves each use.
    pub asks: bool,
}

pub const TOOLS: [FileTool; 6] = [
    FileTool {
        name: "Read",
        description: "Read a text file in the workspace folder.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "The file, relative to the workspace folder." },
                    "offset": { "type": "integer", "description": "The line to start from, counted from 1." },
                    "limit": { "type": "integer", "description": "How many lines to read." }
                },
                "required": ["file_path"]
            })
        },
        asks: false,
    },
    FileTool {
        name: "Glob",
        description: "List the files in the workspace folder whose path matches a pattern, such as **/*.md.",
        schema: || {
            json!({
                "type": "object",
                "properties": { "pattern": { "type": "string" } },
                "required": ["pattern"]
            })
        },
        asks: false,
    },
    FileTool {
        name: "Grep",
        description: "Find the lines in the workspace's text files that match a regular expression.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "A regular expression. Upper and lower case are treated the same." },
                    "glob": { "type": "string", "description": "Only look in files whose path matches this, such as *.md." }
                },
                "required": ["pattern"]
            })
        },
        asks: false,
    },
    FileTool {
        name: "Write",
        description: "Create a file in the workspace folder, or replace all of its content. The user approves it first.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "The file, relative to the workspace folder." },
                    "content": { "type": "string" }
                },
                "required": ["file_path", "content"]
            })
        },
        asks: true,
    },
    FileTool {
        name: "Edit",
        description: "Replace one piece of text in a file. old_string must appear in the file exactly once. The user approves it first.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "The file, relative to the workspace folder." },
                    "old_string": { "type": "string" },
                    "new_string": { "type": "string" }
                },
                "required": ["file_path", "old_string", "new_string"]
            })
        },
        asks: true,
    },
    FileTool {
        name: "Bash",
        description: "Run a shell command in the workspace folder. It is stopped after two minutes. The user approves it first.",
        schema: || {
            json!({
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            })
        },
        asks: true,
    },
];

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} is missing."))
}

/// The real place of `path` inside the workspace. Links and `..` are followed
/// first, so nothing can point out of the folder.
fn inside(workspace: &Path, path: &str) -> Result<PathBuf, String> {
    let outside = || format!("{path} is outside the workspace folder.");
    if path.trim().is_empty() {
        return Err("file_path is empty.".into());
    }
    let root = workspace.canonicalize().map_err(|error| format!("Could not open the workspace folder: {error}"))?;
    let wanted = root.join(path.trim());
    // Resolve the part that exists; what is still to be created comes after.
    let mut existing = wanted.as_path();
    let mut missing = Vec::new();
    let real = loop {
        // `symlink_metadata` also sees a link that leads nowhere. Writing
        // through one would create a file wherever it points.
        if existing.symlink_metadata().is_ok() {
            break existing.canonicalize().map_err(|_| outside())?;
        }
        match (existing.components().next_back(), existing.parent()) {
            (Some(Component::Normal(name)), Some(parent)) => {
                missing.push(name.to_os_string());
                existing = parent;
            }
            _ => return Err(outside()),
        }
    };
    if !real.starts_with(&root) {
        return Err(outside());
    }
    Ok(missing.into_iter().rev().fold(real, |path, name| path.join(name)))
}

fn cut(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}\n[Cut here: the rest is not shown.]", &text[..end]),
        None => text.to_string(),
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err("The file is too large to open.".into());
    }
    String::from_utf8(fs::read(path).map_err(|error| error.to_string())?).map_err(|_| "This is not a text file.".to_string())
}

/// Turns a file pattern into a regular expression over relative paths.
/// A pattern without a folder matches file names at any depth.
fn pattern(glob: &str) -> Result<Regex, String> {
    let glob = glob.trim().trim_start_matches("./");
    let mut expression = String::from(if glob.contains('/') { "^" } else { "^(?:.*/)?" });
    let mut rest = glob;
    let mut choices = 0;
    while let Some(character) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**/") {
            expression.push_str("(?:.*/)?");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("**") {
            expression.push_str(".*");
            rest = after;
        } else {
            match character {
                '*' => expression.push_str("[^/]*"),
                '?' => expression.push_str("[^/]"),
                '{' => {
                    choices += 1;
                    expression.push_str("(?:");
                }
                '}' if choices > 0 => {
                    choices -= 1;
                    expression.push(')');
                }
                ',' if choices > 0 => expression.push('|'),
                other => expression.push_str(&regex::escape(&other.to_string())),
            }
            rest = &rest[character.len_utf8()..];
        }
    }
    expression.push('$');
    Regex::new(&expression).map_err(|_| format!("{glob} is not a usable pattern."))
}

/// Every file in the workspace, as paths relative to it. Links are not
/// followed.
fn all_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !SKIPPED.iter().any(|name| entry.file_name() == *name) {
                    folders.push(entry.path());
                }
            } else if kind.is_file() {
                if let Ok(relative) = entry.path().strip_prefix(root) {
                    found.push(relative.to_string_lossy().into_owned());
                }
            }
            if found.len() >= 50_000 {
                return found;
            }
        }
    }
    found.sort();
    found
}

fn listed(mut lines: Vec<String>, nothing: &str) -> String {
    if lines.is_empty() {
        return nothing.to_string();
    }
    let total = lines.len();
    lines.truncate(MAX_FOUND);
    if total > MAX_FOUND {
        lines.push(format!("[Only the first {MAX_FOUND} are shown.]"));
    }
    lines.join("\n")
}

fn read(workspace: &Path, input: &Value) -> Result<String, String> {
    let content = read_text(&inside(workspace, text(input, "file_path")?)?)?;
    let from = input.get("offset").and_then(Value::as_u64).unwrap_or(1).max(1) as usize - 1;
    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(u64::MAX) as usize;
    let selected: Vec<&str> = content.lines().skip(from).take(limit).collect();
    Ok(if content.is_empty() { "[The file is empty.]".into() } else { cut(&selected.join("\n"), MAX_READ_CHARS) })
}

fn search(workspace: &Path, input: &Value) -> Result<String, String> {
    let wanted = RegexBuilder::new(text(input, "pattern")?)
        .case_insensitive(true)
        .build()
        .map_err(|error| format!("The pattern can't be used: {error}"))?;
    let only = input.get("glob").and_then(Value::as_str).map(pattern).transpose()?;
    let mut lines = Vec::new();
    for file in all_files(workspace) {
        if only.as_ref().is_some_and(|only| !only.is_match(&file)) {
            continue;
        }
        let Ok(content) = read_text(&workspace.join(&file)) else {
            continue;
        };
        for (number, line) in content.lines().enumerate() {
            if wanted.is_match(line) {
                lines.push(format!("{file}:{}: {}", number + 1, line.trim().chars().take(300).collect::<String>()));
                if lines.len() > MAX_FOUND {
                    return Ok(listed(lines, ""));
                }
            }
        }
    }
    Ok(listed(lines, "Nothing matches."))
}

fn write(workspace: &Path, input: &Value) -> Result<String, String> {
    let path = inside(workspace, text(input, "file_path")?)?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    fs::write(&path, text(input, "content")?).map_err(|error| error.to_string())?;
    Ok("The file was written.".into())
}

fn edit(workspace: &Path, input: &Value) -> Result<String, String> {
    let path = inside(workspace, text(input, "file_path")?)?;
    let (old, new) = (text(input, "old_string")?, text(input, "new_string")?);
    let content = read_text(&path)?;
    match if old.is_empty() { 0 } else { content.matches(old).count() } {
        0 => Err("old_string is not in the file. Read the file again and copy the text exactly.".into()),
        1 => {
            fs::write(&path, content.replacen(old, new, 1)).map_err(|error| error.to_string())?;
            Ok("The file was changed.".into())
        }
        count => Err(format!("old_string is in the file {count} times. Include more of the text around it.")),
    }
}

/// Stops a command and everything it started when the run is dropped.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{id}")])
                .stderr(Stdio::null())
                .status();
        }
    }
}

async fn run(workspace: &Path, input: &Value) -> Result<String, String> {
    let command = text(input, "command")?;
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .current_dir(workspace)
        .env("PATH", search_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("Could not start the command: {error}"))?;
    let mut group = Group(child.id());
    let (mut out, mut err) = (child.stdout.take().ok_or("No output.")?, child.stderr.take().ok_or("No output.")?);
    let (mut printed, mut complained) = (Vec::new(), Vec::new());
    let finished = tokio::time::timeout(COMMAND_TIME, async {
        let (_, _, status) = tokio::join!(out.read_to_end(&mut printed), err.read_to_end(&mut complained), child.wait());
        status
    })
    .await;
    let status = match finished {
        Ok(status) => {
            group.0 = None;
            status.map_err(|error| error.to_string())?
        }
        Err(_) => return Err("The command was stopped after two minutes.".into()),
    };
    let mut report = cut(String::from_utf8_lossy(&printed).trim_end(), MAX_OUTPUT_CHARS);
    if !complained.is_empty() {
        report.push_str(&format!("\n[Errors]\n{}", cut(String::from_utf8_lossy(&complained).trim_end(), MAX_OUTPUT_CHARS)));
    }
    if !status.success() {
        return Err(format!("{report}\n[The command failed: {status}.]"));
    }
    Ok(if report.trim().is_empty() { "[The command finished and printed nothing.]".into() } else { report })
}

/// Does what a tool call asks. Approval comes first and is the caller's job.
pub async fn call(workspace: &Path, tool: &str, input: &Value) -> Result<String, String> {
    if tool == "Bash" {
        return run(workspace, input).await;
    }
    let (workspace, tool, input) = (workspace.to_path_buf(), tool.to_string(), input.clone());
    tauri::async_runtime::spawn_blocking(move || match tool.as_str() {
        "Read" => read(&workspace, &input),
        "Glob" => {
            let wanted = pattern(text(&input, "pattern")?)?;
            let files = all_files(&workspace).into_iter().filter(|file| wanted.is_match(file)).collect();
            Ok(listed(files, "No files match."))
        }
        "Grep" => search(&workspace, &input),
        "Write" => write(&workspace, &input),
        "Edit" => edit(&workspace, &input),
        other => Err(format!("There is no tool named {other}.")),
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("aeris-files-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(path.join("work/notes")).unwrap();
            fs::write(path.join("secret.txt"), "secret").unwrap();
            fs::write(path.join("work/notes/lan.md"), "# LAN\nOne building\nTwo cables\n").unwrap();
            Self(path)
        }

        fn work(&self) -> PathBuf {
            self.0.join("work")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn nothing_outside_the_workspace_can_be_opened() {
        let folder = Folder::new();
        let work = folder.work();
        std::os::unix::fs::symlink(&folder.0, work.join("up")).unwrap();
        std::os::unix::fs::symlink(folder.0.join("new.txt"), work.join("dangling")).unwrap();
        let outside = folder.0.join("secret.txt").display().to_string();
        for path in ["../secret.txt", "up/secret.txt", "notes/../../secret.txt", "nowhere/../../secret.txt", outside.as_str(), ""] {
            assert!(call(&work, "Read", &json!({ "file_path": path })).await.is_err(), "{path}");
            assert!(call(&work, "Write", &json!({ "file_path": path, "content": "x" })).await.is_err(), "{path}");
        }
        assert!(call(&work, "Write", &json!({ "file_path": "dangling", "content": "x" })).await.is_err());
        assert!(!folder.0.join("new.txt").exists());
        assert_eq!(fs::read_to_string(folder.0.join("secret.txt")).unwrap(), "secret");
        let found = call(&work, "Grep", &json!({ "pattern": "secret" })).await.unwrap();
        assert_eq!(found, "Nothing matches.");
    }

    #[tokio::test]
    async fn reads_finds_writes_and_edits() {
        let folder = Folder::new();
        let work = folder.work();
        let part = call(&work, "Read", &json!({ "file_path": "notes/lan.md", "offset": 2, "limit": 1 })).await.unwrap();
        assert_eq!(part, "One building");
        let full = work.join("notes/lan.md").display().to_string();
        assert!(call(&work, "Read", &json!({ "file_path": full })).await.is_ok());
        call(&work, "Write", &json!({ "file_path": "plans/week one/mon.txt", "content": "a a b" })).await.unwrap();
        assert!(call(&work, "Edit", &json!({ "file_path": "plans/week one/mon.txt", "old_string": "a", "new_string": "c" })).await.unwrap_err().contains("2 times"));
        call(&work, "Edit", &json!({ "file_path": "plans/week one/mon.txt", "old_string": "b", "new_string": "$0" })).await.unwrap();
        assert_eq!(fs::read_to_string(work.join("plans/week one/mon.txt")).unwrap(), "a a $0");
        assert_eq!(call(&work, "Glob", &json!({ "pattern": "*.md" })).await.unwrap(), "notes/lan.md");
        assert_eq!(call(&work, "Glob", &json!({ "pattern": "**/*.{txt,md}" })).await.unwrap(), "notes/lan.md\nplans/week one/mon.txt");
        assert_eq!(call(&work, "Grep", &json!({ "pattern": "CABLES?$", "glob": "notes/*" })).await.unwrap(), "notes/lan.md:3: Two cables");
    }

    #[tokio::test]
    async fn runs_commands_in_the_workspace_and_reports_failures() {
        let folder = Folder::new();
        let work = folder.work();
        assert_eq!(call(&work, "Bash", &json!({ "command": "ls notes" })).await.unwrap(), "lan.md");
        let failed = call(&work, "Bash", &json!({ "command": "echo oops >&2; exit 3" })).await.unwrap_err();
        assert!(failed.contains("oops") && failed.contains('3'));
    }
}
