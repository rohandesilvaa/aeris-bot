//! Signing in to an outside service in the browser: the app opens the
//! service's sign-in page and waits on a local port for the browser to come
//! back with a one-time code.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use uuid::Uuid;

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

pub fn open_in_browser(url: &str) -> Result<(), String> {
    std::process::Command::new("/usr/bin/open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open the browser: {error}"))
}

/// The proof sent with the sign-in page (`challenge`) and the secret that
/// later shows the code is being redeemed by the same app (`verifier`).
pub fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Reads the sign-in result from the request line the browser sends, such as
/// `GET /?state=abc&code=xyz HTTP/1.1`. `None` for any other request.
fn read_redirect(request_line: &str, state: &str) -> Option<Result<String, String>> {
    let path = request_line.split_whitespace().nth(1)?;
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let value = |key: &str| {
        url.query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    if let Some(problem) = value("error") {
        return Some(Err(if problem == "access_denied" {
            "The sign-in was cancelled.".to_string()
        } else {
            format!("The sign-in was not allowed: {}", value("error_description").unwrap_or(problem))
        }));
    }
    let code = value("code")?;
    if value("state").as_deref() != Some(state) {
        return Some(Err("The sign-in answer did not match this request. Try again.".into()));
    }
    Some(Ok(code))
}

/// Waits for the browser to come back and returns the code.
async fn wait_for_code(listener: TcpListener, state: &str, service: &str) -> Result<String, String> {
    loop {
        let (stream, _) = listener.accept().await.map_err(|error| error.to_string())?;
        let mut stream = BufReader::new(stream);
        let mut request_line = String::new();
        if stream.read_line(&mut request_line).await.is_err() {
            continue;
        }
        let outcome = read_redirect(&request_line, state);
        let page = match &outcome {
            Some(Ok(_)) => format!("{service} is connected. You can close this tab and go back to Aeris Bot."),
            Some(Err(_)) => "The sign-in did not finish. Go back to Aeris Bot to see why.".to_string(),
            // Browsers also ask for things like the page icon.
            None => String::new(),
        };
        let body = format!("<!doctype html><meta charset=\"utf-8\"><title>Aeris Bot</title><body style=\"font: 16px -apple-system, sans-serif; padding: 48px\">{page}</body>");
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.get_mut().write_all(response.as_bytes()).await;
        let _ = stream.get_mut().shutdown().await;
        if let Some(outcome) = outcome {
            return outcome;
        }
    }
}

/// A sign-in that has its local port open and is ready for the browser.
pub struct SignIn {
    listener: TcpListener,
    /// Where the service sends the browser back to.
    pub redirect: String,
    pub state: String,
    pub verifier: String,
    pub challenge: String,
}

impl SignIn {
    /// `host` is how the address is written (`127.0.0.1` or `localhost`,
    /// whichever the service expects) and `path` what follows the port.
    pub async fn begin(host: &str, path: &str) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|error| format!("Could not wait for the sign-in: {error}"))?;
        let port = listener.local_addr().map_err(|error| error.to_string())?.port();
        let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        Ok(Self {
            listener,
            redirect: format!("http://{host}:{port}{path}"),
            state: Uuid::new_v4().simple().to_string(),
            challenge: challenge_for(&verifier),
            verifier,
        })
    }

    /// Opens the sign-in page and waits for the code, up to five minutes.
    pub async fn finish(self, page: &str, service: &str) -> Result<String, String> {
        open_in_browser(page)?;
        tokio::time::timeout(SIGN_IN_TIMEOUT, wait_for_code(self.listener, &self.state, service))
            .await
            .map_err(|_| "Nobody finished the sign-in within five minutes. Try again.".to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_code_only_from_a_matching_sign_in_answer() {
        assert_eq!(read_redirect("GET /?state=s1&code=4%2Fabc HTTP/1.1", "s1"), Some(Ok("4/abc".into())));
        assert_eq!(read_redirect("GET /callback?code=x&state=s1 HTTP/1.1", "s1"), Some(Ok("x".into())));
        assert!(matches!(read_redirect("GET /?state=other&code=x HTTP/1.1", "s1"), Some(Err(_))));
        assert_eq!(read_redirect("GET /?error=access_denied HTTP/1.1", "s1"), Some(Err("The sign-in was cancelled.".into())));
        assert_eq!(read_redirect("GET /favicon.ico HTTP/1.1", "s1"), None);
    }

    #[test]
    fn the_browser_redirect_is_answered_and_gives_the_code() {
        let code = tauri::async_runtime::block_on(async {
            let sign_in = SignIn::begin("127.0.0.1", "/callback").await.unwrap();
            assert!(sign_in.redirect.starts_with("http://127.0.0.1:") && sign_in.redirect.ends_with("/callback"));
            assert_ne!(sign_in.challenge, sign_in.verifier);
            let address = sign_in.listener.local_addr().unwrap();
            let state = sign_in.state.clone();
            let browser = tokio::spawn(async move {
                let mut pages = Vec::new();
                for path in ["/favicon.ico".to_string(), format!("/callback?state={state}&code=the-code")] {
                    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
                    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
                    let mut page = String::new();
                    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut page).await.unwrap();
                    pages.push(page);
                }
                pages
            });
            let code = wait_for_code(sign_in.listener, &sign_in.state, "Canva").await;
            let pages = browser.await.unwrap();
            assert!(pages[1].starts_with("HTTP/1.1 200 OK") && pages[1].contains("Canva is connected"));
            code
        });
        assert_eq!(code, Ok("the-code".into()));
    }
}
