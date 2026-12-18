//! Two Macs and an Aeris Core between them.

use super::*;
use crate::database::initialize;

const ADMIN: &str = "test-administrator-token-1234";

fn mac() -> DatabaseState {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    initialize(&connection).unwrap();
    DatabaseState(Mutex::new(connection))
}

/// What a Core keeps, as far as these tests look.
#[derive(Default)]
struct Kept {
    seq: i64,
    records: Vec<(Value, i64)>,
    events: Vec<Value>,
}

impl Kept {
    /// The rules of Core that the app relies on.
    fn answer(&mut self, request: &str, body: Value) -> Value {
        match request {
            "GET /v1/me" => {
                let mut counts = json!({ "bot": 0, "thread": 0, "message": 0, "skill": 0 });
                for (record, _) in self.records.iter().filter(|(record, _)| record["deleted"] == false) {
                    let kind = record["kind"].as_str().unwrap();
                    counts[kind] = json!(counts[kind].as_i64().unwrap() + 1);
                }
                json!({ "member": { "id": "admin", "name": "Admin", "role": "admin" }, "counts": counts, "server": self as *const _ as usize, "version": "test" })
            }
            "POST /v1/sync" => {
                let since = body["since"].as_i64().unwrap();
                let (mut accepted, mut changes) = (Vec::new(), Vec::new());
                for change in body["changes"].as_array().unwrap() {
                    let known = self.records.iter().position(|(record, _)| record["kind"] == change["kind"] && record["id"] == change["id"]);
                    if known.is_some_and(|at| self.records[at].1 > change["base"].as_i64().unwrap()) {
                        continue;
                    }
                    self.seq += 1;
                    if let Some(at) = known {
                        self.records.remove(at);
                    }
                    self.records.push((change.clone(), self.seq));
                    accepted.push(json!({ "kind": change["kind"], "id": change["id"], "seq": self.seq }));
                }
                // In pages, as Core does it.
                let mut waiting = self.records.iter().filter(|(_, seq)| *seq > since && !accepted.iter().any(|item| item["seq"] == *seq));
                for (record, seq) in waiting.by_ref().take(500) {
                    changes.push(json!({ "kind": record["kind"], "id": record["id"], "seq": seq, "deleted": record["deleted"], "data": record["data"] }));
                }
                let more = waiting.next().is_some();
                let seq = if more { changes.last().unwrap()["seq"].clone() } else { json!(self.seq) };
                json!({ "seq": seq, "more": more, "accepted": accepted, "changes": changes })
            }
            "POST /v1/audit" => {
                self.events.extend(body["events"].as_array().unwrap().iter().map(|event| {
                    let mut event = event.clone();
                    event["source"] = json!("app");
                    event
                }));
                json!({})
            }
            "GET /v1/audit" => json!(self.events),
            other => panic!("unexpected {other}"),
        }
    }
}

async fn stand_in(listener: tokio::net::TcpListener) {
    use tokio::io::AsyncWriteExt;
    let mut kept = Box::new(Kept::default());
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut received = Vec::new();
        let mut wanted = None;
        while wanted.is_none_or(|wanted| received.len() < wanted) {
            let mut part = vec![0; 65_536];
            let read = socket.read(&mut part).await.unwrap();
            if read == 0 {
                break;
            }
            received.extend_from_slice(&part[..read]);
            if wanted.is_none() {
                if let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&received[..end]).to_lowercase();
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length: ")).and_then(|length| length.parse().ok()).unwrap_or(0);
                    wanted = Some(end + 4 + length);
                }
            }
        }
        let split = received.windows(4).position(|window| window == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&received[..split]).to_string();
        let body = serde_json::from_slice(&received[split + 4..]).unwrap_or(Value::Null);
        let (status, answer) = if head.contains(&format!("Bearer {ADMIN}")) {
            let request: Vec<&str> = head.split_whitespace().take(2).collect();
            let mut answer = kept.answer(&request.join(" "), body);
            if answer["server"].is_number() {
                answer["server"] = json!(answer["server"].to_string());
            }
            (200, answer)
        } else {
            (401, json!({ "error": "no" }))
        };
        let answer = answer.to_string();
        let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        let _ = socket.write_all(reply.as_bytes()).await;
    }
}

/// A Core for one test: the real program when `AERIS_CORE_BIN` names it, so
/// both can be tested together, and otherwise the stand-in above.
async fn core() -> Remote {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let remote = Remote::new(&format!("http://{address}"), ADMIN).unwrap();
    let Some(program) = env::var_os("AERIS_CORE_BIN") else {
        tokio::spawn(stand_in(listener));
        return remote;
    };
    drop(listener);
    let data = env::temp_dir().join(format!("aeris-core-{}", Uuid::new_v4()));
    let mut child = Command::new(program)
        .env("AERIS_CORE_ADDR", &address)
        .env("AERIS_CORE_DATA", &data)
        .env("AERIS_CORE_ADMIN_TOKEN", ADMIN)
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if remote.call::<Value>(Method::GET, "/v1/me", None).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    remote
}

fn run(mac: &DatabaseState, query: &str) {
    mac.0.lock().unwrap().execute_batch(query).unwrap();
}

fn read(mac: &DatabaseState, query: &str) -> String {
    mac.0.lock().unwrap().query_row(query, [], |row| row.get::<_, String>(0)).optional().unwrap().unwrap_or_default()
}

fn count(mac: &DatabaseState, table: &str) -> i64 {
    mac.0.lock().unwrap().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
}

const WORK: &str = "
    INSERT INTO bots (id, name, instructions, created_at) VALUES ('guru', 'Guru', 'Be brief', 1);
    INSERT INTO skills (id, name, instructions, created_at) VALUES ('s', 'Notes', 'Steps', 1);
    INSERT INTO chats (id, title, created_at, updated_at, bot_id) VALUES ('t', 'Networks', 1, 1, 'guru'), ('empty', 'New chat', 1, 1, 'aeris');
    INSERT INTO messages (id, chat_id, role, content, created_at, bot_id) VALUES ('m1', 't', 'user', 'Hi', 2, ''), ('m2', 't', 'assistant', 'Hello', 3, 'guru');
    INSERT INTO agent_steps (message_id, position, agent, content) VALUES ('m2', 0, 'actions', 'Read plan.txt');";

#[tokio::test]
async fn a_second_mac_gets_the_whole_team_and_deletions_travel_back() {
    let (core, first, second) = (core().await, mac(), mac());
    let (mut here, mut there) = (Link::default(), Link::default());
    run(&first, WORK);
    // Titles change after the messages were sent, so the thread is newer.
    exchange(&first, &core, &mut here).await.unwrap();
    run(&first, "UPDATE chats SET title = 'Networks, week 1' WHERE id = 't'");
    exchange(&first, &core, &mut here).await.unwrap();

    assert!(exchange(&second, &core, &mut there).await.unwrap());
    assert_eq!(read(&second, "SELECT title FROM chats WHERE id = 't'"), "Networks, week 1");
    assert_eq!(read(&second, "SELECT content FROM messages WHERE id = 'm2'"), "Hello");
    assert_eq!(read(&second, "SELECT content FROM agent_steps"), "Read plan.txt");
    assert_eq!(read(&second, "SELECT instructions FROM skills"), "Steps");
    // It may not open files on this Mac until allowed here.
    assert_eq!(read(&second, "SELECT CAST(workspace_enabled AS TEXT) FROM bots WHERE id = 'guru'"), "0");
    assert_eq!(count(&second, "chats"), 1, "empty threads are not sent");

    // Nothing goes round in circles.
    assert!(!exchange(&second, &core, &mut there).await.unwrap());
    assert!(!exchange(&first, &core, &mut here).await.unwrap());

    run(&second, "DELETE FROM chats WHERE id = 't'; DELETE FROM skills;");
    exchange(&second, &core, &mut there).await.unwrap();
    assert!(exchange(&first, &core, &mut here).await.unwrap());
    assert_eq!((count(&first, "messages"), count(&first, "skills")), (0, 0));
    assert_eq!(count(&first, "chats"), 1, "the empty thread stays");
}

#[tokio::test]
async fn memories_learned_on_both_macs_are_both_kept() {
    let (core, first, second) = (core().await, mac(), mac());
    let (mut here, mut there) = (Link::default(), Link::default());
    run(&first, "UPDATE bots SET memory = '- Teaches ICT'");
    run(&second, "UPDATE bots SET memory = '- Likes tea'");
    exchange(&first, &core, &mut here).await.unwrap();
    exchange(&second, &core, &mut there).await.unwrap();
    assert_eq!(read(&second, "SELECT memory FROM bots"), "- Teaches ICT\n- Likes tea");
    exchange(&second, &core, &mut there).await.unwrap();
    exchange(&first, &core, &mut here).await.unwrap();
    assert_eq!(read(&first, "SELECT memory FROM bots"), "- Teaches ICT\n- Likes tea");
    // A line removed on purpose stays removed.
    run(&first, "UPDATE bots SET memory = '- Likes tea'");
    exchange(&first, &core, &mut here).await.unwrap();
    exchange(&second, &core, &mut there).await.unwrap();
    assert_eq!(read(&second, "SELECT memory FROM bots"), "- Likes tea");
}

#[tokio::test]
async fn moving_to_another_core_takes_everything_along_and_deletes_nothing() {
    let (old, new, mac) = (core().await, core().await, mac());
    let mut link = Link::default();
    run(&mac, WORK);
    exchange(&mac, &old, &mut link).await.unwrap();
    exchange(&mac, &new, &mut link).await.unwrap();
    assert_eq!((count(&mac, "messages"), count(&mac, "bots")), (2, 2));
    let me: Value = new.call(Method::GET, "/v1/me", None).await.unwrap();
    assert_eq!(me["counts"], json!({ "bot": 2, "thread": 1, "message": 2, "skill": 1 }));
}

#[tokio::test]
async fn a_long_history_is_sent_and_received_in_full() {
    let (core, first, second) = (core().await, mac(), mac());
    run(&first, "INSERT INTO chats (id, title, created_at, updated_at) VALUES ('t', 'Long', 1, 1);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
        INSERT INTO messages (id, chat_id, role, content, created_at) SELECT 'm' || i, 't', 'user', 'Message ' || i, i FROM n;");
    exchange(&first, &core, &mut Link::default()).await.unwrap();
    exchange(&second, &core, &mut Link::default()).await.unwrap();
    assert_eq!(count(&second, "messages"), 1500);
}

#[tokio::test]
async fn events_are_delivered_once_and_only_while_connected() {
    let (core, mac) = (core().await, mac());
    record(&mac, "tool.used", "Ran `ls`", "Aeris", "t");
    assert_eq!(count(&mac, "core_events"), 0);
    let mut link = Link { mode: "server".into(), ..Link::default() };
    save(&mac, &link).unwrap();
    record(&mac, "tool.used", "Ran `ls`", "Aeris", "t");
    exchange(&mac, &core, &mut link).await.unwrap();
    assert_eq!(count(&mac, "core_events"), 0);
    let trail: Value = core.call(Method::GET, "/v1/audit", None).await.unwrap();
    assert_eq!((trail[0]["detail"].as_str(), trail[0]["source"].as_str()), (Some("Ran `ls`"), Some("app")));
}

#[tokio::test]
async fn nothing_is_lost_while_core_is_away() {
    let mac = mac();
    run(&mac, WORK);
    let away = Remote::new("http://127.0.0.1:9", ADMIN).unwrap();
    assert!(exchange(&mac, &away, &mut Link::default()).await.unwrap_err().contains("Could not reach"));
    let wrong = Remote { token: "nope".into(), ..core().await };
    assert!(exchange(&mac, &wrong, &mut Link::default()).await.unwrap_err().contains("token"));
    assert_eq!(count(&mac, "messages"), 2);
}
