use std::sync::mpsc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tiny_http::{Header, Response, Server};
use url::Url;

use super::credentials::{google_client_id, google_client_secret};
use super::tokens::{expires_at_from_expires_in, save_tokens, StoredTokens};
use super::{open_url, scopes};

#[derive(Debug, serde::Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    scope: Option<String>,
    token_type: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct ChannelList {
    items: Option<Vec<ChannelItem>>,
}

#[derive(Debug, serde::Deserialize)]
struct ChannelItem {
    id: Option<String>,
    snippet: Option<ChannelSnippet>,
}

#[derive(Debug, serde::Deserialize)]
struct ChannelSnippet {
    title: Option<String>,
}

pub fn connect(token_path: &std::path::Path) -> Result<StoredTokens, String> {
    let client_id = google_client_id();
    if client_id.is_empty() {
        return Err(
            "YouTube sign-in isn't available in this build. Ask the Recordify maintainer to configure Google OAuth."
                .into(),
        );
    }
    let client_secret = google_client_secret();

    let (verifier, challenge) = pkce_pair();
    let state = random_url_safe(16);

    let server = Server::http("127.0.0.1:0").map_err(|e| format!("Couldn't start login helper: {e}"))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or_else(|| {
        "Couldn't bind a local login port.".to_owned()
    })?;
    let redirect_uri = format!("http://127.0.0.1:{port}/");

    let mut auth = Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    {
        let mut q = auth.query_pairs_mut();
        q.append_pair("client_id", &client_id);
        q.append_pair("redirect_uri", &redirect_uri);
        q.append_pair("response_type", "code");
        q.append_pair("scope", &scopes());
        q.append_pair("access_type", "offline");
        q.append_pair("prompt", "consent");
        q.append_pair("include_granted_scopes", "true");
        q.append_pair("code_challenge", &challenge);
        q.append_pair("code_challenge_method", "S256");
        q.append_pair("state", &state);
    }

    open_url(auth.as_str())?;

    let (tx, rx) = mpsc::channel::<Result<(String, String), String>>();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5 * 60);
        loop {
            if std::time::Instant::now() > deadline {
                let _ = tx.send(Err("YouTube sign-in timed out. Try Connect again.".into()));
                break;
            }
            let request = match server.recv_timeout(Duration::from_secs(1)) {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(e) => {
                    let _ = tx.send(Err(format!("Login helper failed: {e}")));
                    break;
                }
            };
            let url = format!("http://127.0.0.1{}" , request.url());
            let parsed = match Url::parse(&url) {
                Ok(u) => u,
                Err(_) => {
                    let _ = request.respond(Response::from_string("Bad request"));
                    continue;
                }
            };
            let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
            if let Some(err) = pairs.get("error") {
                let desc = pairs.get("error_description").cloned().unwrap_or_default();
                let body = html_page(
                    "Sign-in cancelled",
                    &format!("Google returned: {err} {desc}. You can close this tab."),
                );
                let _ = request.respond(Response::from_string(body).with_header(
                    Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap(),
                ));
                let _ = tx.send(Err("YouTube sign-in was cancelled.".into()));
                break;
            }
            let code = pairs.get("code").cloned();
            let returned_state = pairs.get("state").cloned();
            if returned_state.as_deref() != Some(state.as_str()) {
                let _ = request.respond(Response::from_string("Invalid state"));
                let _ = tx.send(Err("YouTube sign-in failed a security check. Try again.".into()));
                break;
            }
            let Some(code) = code else {
                let _ = request.respond(Response::from_string("Missing code"));
                continue;
            };
            let body = html_page(
                "Connected to YouTube",
                "You can close this tab and return to Recordify.",
            );
            let _ = request.respond(Response::from_string(body).with_header(
                Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap(),
            ));
            let _ = tx.send(Ok((code, redirect_uri)));
            break;
        }
    });

    let (code, redirect_uri) = rx
        .recv_timeout(Duration::from_secs(5 * 60 + 5))
        .map_err(|_| "YouTube sign-in timed out. Try Connect again.".to_owned())??;

    let mut form = vec![
        ("code", code),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code".into()),
        ("code_verifier", verifier),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret));
    }

    let client = http_client()?;
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(&form)
        .send()
        .map_err(|e| format!("Couldn't reach Google: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(format!("Google token exchange failed ({status}): {body}"));
    }
    let token: TokenResponse = response
        .json()
        .map_err(|e| format!("Couldn't parse Google token response: {e}"))?;
    let refresh = token
        .refresh_token
        .filter(|s| !s.is_empty())
        .or_else(|| {
            // Re-consent usually returns refresh; if not, keep previous.
            super::tokens::load_tokens(token_path).map(|t| t.refresh_token)
        })
        .ok_or_else(|| {
            "Google did not return a refresh token. Remove Recordify from your Google Account \
             permissions and connect again."
                .to_owned()
        })?;

    let mut stored = StoredTokens {
        access_token: token.access_token,
        refresh_token: refresh,
        expires_at: expires_at_from_expires_in(token.expires_in),
        token_type: token.token_type.unwrap_or_else(|| "Bearer".into()),
        scope: token.scope,
        channel_title: None,
        channel_id: None,
    };

    if let Ok((title, id)) = fetch_channel(&client, &stored.access_token) {
        stored.channel_title = Some(title);
        stored.channel_id = Some(id);
    }

    save_tokens(token_path, &stored)?;
    Ok(stored)
}

pub fn refresh_access_token(
    tokens: &StoredTokens,
    token_path: &std::path::Path,
) -> Result<StoredTokens, String> {
    let client_id = google_client_id();
    if client_id.is_empty() {
        return Err("YouTube sign-in isn't available in this build.".into());
    }
    let mut form = vec![
        ("client_id", client_id),
        ("grant_type", "refresh_token".into()),
        ("refresh_token", tokens.refresh_token.clone()),
    ];
    let secret = google_client_secret();
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    let client = http_client()?;
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(&form)
        .send()
        .map_err(|e| format!("Couldn't refresh YouTube login: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(format!(
            "YouTube login expired ({status}). Disconnect and connect again. {body}"
        ));
    }
    let token: TokenResponse = response
        .json()
        .map_err(|e| format!("Couldn't parse refresh response: {e}"))?;
    let mut next = tokens.clone();
    next.access_token = token.access_token;
    next.expires_at = expires_at_from_expires_in(token.expires_in);
    if let Some(scope) = token.scope {
        next.scope = Some(scope);
    }
    if let Some(refresh) = token.refresh_token.filter(|s| !s.is_empty()) {
        next.refresh_token = refresh;
    }
    save_tokens(token_path, &next)?;
    Ok(next)
}

pub fn ensure_access_token(token_path: &std::path::Path) -> Result<StoredTokens, String> {
    let tokens = super::tokens::load_tokens(token_path)
        .ok_or_else(|| "Sign in with Google in Settings first.".to_owned())?;
    if tokens.access_valid() {
        return Ok(tokens);
    }
    refresh_access_token(&tokens, token_path)
}

fn fetch_channel(client: &reqwest::blocking::Client, access_token: &str) -> Result<(String, String), String> {
    let response = client
        .get("https://www.googleapis.com/youtube/v3/channels")
        .query(&[("part", "snippet"), ("mine", "true")])
        .bearer_auth(access_token)
        .send()
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("channels.list failed: {}", response.status()));
    }
    let list: ChannelList = response.json().map_err(|e| e.to_string())?;
    let item = list
        .items
        .and_then(|mut items| items.pop())
        .ok_or_else(|| "No YouTube channel on this Google account.".to_owned())?;
    let id = item.id.unwrap_or_default();
    let title = item
        .snippet
        .and_then(|s| s.title)
        .unwrap_or_else(|| "YouTube".into());
    Ok((title, id))
}

pub fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(format!("Recordify/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

fn pkce_pair() -> (String, String) {
    let verifier = random_url_safe(32);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());
    (verifier, challenge)
}

fn random_url_safe(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn html_page(title: &str, message: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:-apple-system,system-ui,sans-serif;background:#111;color:#eee;\
         display:grid;place-items:center;min-height:100vh;margin:0}}\
         main{{max-width:28rem;padding:2rem;border:1px solid #333;border-radius:12px;background:#1a1a1a}}\
         h1{{font-size:1.25rem;margin:0 0 .75rem}}p{{margin:0;color:#bbb;line-height:1.5}}</style></head>\
         <body><main><h1>{title}</h1><p>{message}</p></main></body></html>"
    )
}
