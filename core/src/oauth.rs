//! Signing in through the browser with Google and Microsoft: the authorization code flow with PKCE and a listener on
//! this computer (RFC 8252). The app's client ID comes from its settings; without one these ways are not offered.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::error::{Error, Reason, Result};
use crate::http;
use crate::provider::Provider;

/// The app as registered with the provider. Google gives desktop apps a secret that is not one: it ships in the app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
}

/// What a sign-in or a refresh gave.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access: String,
    /// Seconds since 1970.
    pub expires: i64,
    /// Microsoft sends a new one with each refresh; None means the old one goes on.
    pub refresh: Option<String>,
    /// Who signed in, which may not be who was asked.
    pub email: Option<String>,
}

struct Service {
    authorize: &'static str,
    token: &'static str,
    /// What the user is asked to allow.
    consent: &'static str,
    /// What the mail connections ask a token for.
    mail: &'static str,
    host: &'static str,
}

/// Lets a message leave through Microsoft Graph where the tenant switched SMTP off.
pub const GRAPH_SEND: &str = "https://graph.microsoft.com/Mail.Send";

fn service(provider: Provider) -> Option<Service> {
    match provider {
        Provider::Google => Some(Service {
            authorize: "https://accounts.google.com/o/oauth2/v2/auth",
            token: "https://oauth2.googleapis.com/token",
            consent: "openid email https://mail.google.com/",
            mail: "",
            host: "127.0.0.1",
        }),
        Provider::Microsoft => Some(Service {
            authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            token: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            consent: "openid email offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send https://graph.microsoft.com/Mail.Send",
            mail: "openid email offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send",
            // The only spelling Microsoft lets an app register without a fixed port.
            host: "localhost",
        }),
        _ => None,
    }
}

/// A sign-in that waits for the browser.
pub struct Pending {
    provider: Provider,
    app: App,
    listeners: Vec<TcpListener>,
    redirect: String,
    state: String,
    verifier: String,
    /// The page to open in the browser.
    pub url: String,
    cancelled: Arc<AtomicBool>,
}

/// What the browser shows when the sign-in is over.
#[derive(Clone, Debug)]
pub struct Page {
    pub done: String,
    pub failed: String,
}

/// How long someone may take to find their second factor.
const PATIENCE: Duration = Duration::from_secs(15 * 60);

impl Pending {
    pub fn start(provider: Provider, app: &App, email: &str) -> Result<Pending> {
        let service = service(provider).ok_or_else(|| Error::Refused("this provider has no sign-in in the browser".into()))?;
        let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = first.local_addr()?.port();
        // `localhost` is ::1 first in some browsers.
        let listeners: Vec<TcpListener> = [Some(first), TcpListener::bind((Ipv6Addr::LOCALHOST, port)).ok()].into_iter().flatten().collect();
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        let redirect = format!("http://{}:{port}", service.host);
        let (state, verifier) = (random(), random());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = Url::parse(service.authorize).expect("a constant URL");
        url.query_pairs_mut()
            .append_pair("client_id", &app.id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect)
            .append_pair("scope", service.consent)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("login_hint", email);
        if provider == Provider::Google {
            // Google gives a refresh token only on a consent it just asked for.
            url.query_pairs_mut().append_pair("access_type", "offline").append_pair("prompt", "consent");
        }
        Ok(Pending { provider, app: app.clone(), listeners, redirect, state, verifier, url: url.to_string(), cancelled: Arc::default() })
    }

    /// Setting the flag ends `wait` with a refusal.
    pub fn canceller(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }

    /// Waits for the browser to come back and trades its code for tokens.
    pub fn wait(self, page: &Page) -> Result<Tokens> {
        let code = self.code(page)?;
        let service = service(self.provider).expect("checked in start");
        let mut form = vec![("client_id", self.app.id.as_str()), ("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &self.redirect), ("code_verifier", &self.verifier)];
        if !self.app.secret.is_empty() {
            form.push(("client_secret", &self.app.secret));
        }
        if !service.mail.is_empty() {
            form.push(("scope", service.mail));
        }
        let tokens = exchange(service.token, &form)?;
        if tokens.refresh.is_none() {
            return Err(Error::SignInAgain(Reason::NoPermission.into()));
        }
        Ok(tokens)
    }

    fn code(&self, page: &Page) -> Result<String> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            for listener in &self.listeners {
                let Ok((stream, _)) = listener.accept() else { continue };
                if let Some(answer) = self.visit(stream, page) {
                    return answer;
                }
            }
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(Error::SignIn(Reason::Cancelled.into()));
            }
            if Instant::now() > deadline {
                return Err(Error::SignIn(Reason::NoBrowser.into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Answers one request; None when it was not the redirect, such as one for an icon.
    fn visit(&self, mut stream: TcpStream, page: &Page) -> Option<Result<String>> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        while !request.windows(2).any(|end| end == b"\r\n") && request.len() < 64 << 10 {
            match stream.read(&mut chunk) {
                Ok(read) if read > 0 => request.extend(&chunk[..read]),
                _ => break,
            }
        }
        let request = String::from_utf8_lossy(&request);
        let target = request.lines().next()?.strip_prefix("GET ")?.split(' ').next()?.to_string();
        let url = Url::parse("http://localhost").ok()?.join(&target).ok()?;
        let get = |name: &str| url.query_pairs().find(|(own, _)| own == name).map(|(_, value)| value.to_string());
        // Only the page this sign-in opened knows the state; anything else on this computer is turned away.
        if get("state").as_deref() != Some(&self.state) {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return None;
        }
        let answer = match (get("code"), get("error")) {
            (Some(code), None) => Ok(code),
            (_, error) => Err(Error::SignIn(get("error_description").or(error).unwrap_or_default().into())),
        };
        let text = crate::html::escape(if answer.is_ok() { &page.done } else { &page.failed });
        let body = format!(
            "<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\"><title>BetterLetter</title><style>body{{font:16px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:90vh;margin:0}}</style><p>{text}"
        );
        let _ = stream.write_all(
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
        );
        Some(answer)
    }
}

/// A fresh access token. `scope` None asks for the mail connections' own.
pub fn refresh(provider: Provider, app: &App, refresh_token: &str, scope: Option<&str>) -> Result<Tokens> {
    let service = service(provider).ok_or_else(|| Error::SignInAgain("this provider has no sign-in in the browser".into()))?;
    let mut form = vec![("client_id", app.id.as_str()), ("grant_type", "refresh_token"), ("refresh_token", refresh_token)];
    if !app.secret.is_empty() {
        form.push(("client_secret", &app.secret));
    }
    let scope = scope.unwrap_or(service.mail);
    if !scope.is_empty() {
        form.push(("scope", scope));
    }
    exchange(service.token, &form)
}

fn exchange(url: &str, form: &[(&str, &str)]) -> Result<Tokens> {
    let (status, body) = http::post_form(url, form)?;
    tokens(status, &body, now())
}

fn tokens(status: u16, body: &str, now: i64) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct Answer {
        access_token: Option<String>,
        expires_in: Option<i64>,
        refresh_token: Option<String>,
        id_token: Option<String>,
        error: Option<String>,
        error_description: Option<String>,
    }
    let answer: Answer = serde_json::from_str(body).map_err(|_| if status >= 500 { Error::Offline(Reason::Status(status).into()) } else { Error::Protocol(Reason::Status(status).into()) })?;
    if let Some(access) = answer.access_token {
        // A minute early, so that a token does not end on its way to the server.
        let expires = now + answer.expires_in.unwrap_or(3600) - 60;
        return Ok(Tokens { access, expires, refresh: answer.refresh_token, email: answer.id_token.as_deref().and_then(email_of) });
    }
    let error = answer.error.unwrap_or_default();
    // Microsoft's text goes on with trace numbers after the first line.
    let said = answer.error_description.and_then(|text| text.lines().next().map(str::to_string)).unwrap_or_else(|| error.clone()).into();
    Err(match error.as_str() {
        "invalid_grant" | "interaction_required" | "consent_required" | "login_required" => Error::SignInAgain(said),
        "temporarily_unavailable" | "server_error" => Error::Offline(said),
        _ if status >= 500 || status == 429 => Error::Offline(said),
        _ => Error::SignIn(said),
    })
}

/// The address in an ID token. It came straight from the provider over TLS, so its signature needs no check.
fn email_of(id_token: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Claims {
        email: Option<String>,
        preferred_username: Option<String>,
    }
    let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?.trim_end_matches('=')).ok()?).ok()?;
    claims.email.or(claims.preferred_username).filter(|email| crate::address::valid(email))
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// 32 random bytes as text, for the PKCE verifier and the state.
fn random() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(url: &str, query: &str) -> String {
        let redirect = Url::parse(url).unwrap().query_pairs().find(|(name, _)| name == "redirect_uri").unwrap().1.to_string();
        let port = Url::parse(&redirect).unwrap().port().unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(format!("GET /?{query} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    fn page() -> Page {
        Page { done: "Gotowe".into(), failed: "Nie udało się".into() }
    }

    #[test]
    fn takes_the_code_only_with_the_right_state() {
        let pending = Pending::start(Provider::Microsoft, &App { id: "app".into(), secret: String::new() }, "jan@outlook.com").unwrap();
        let url = Url::parse(&pending.url).unwrap();
        let get = |name: &str| url.query_pairs().find(|(own, _)| own == name).unwrap().1.to_string();
        assert!(get("redirect_uri").starts_with("http://localhost:") && get("scope").contains("SMTP.Send"));
        assert_eq!((get("client_id").as_str(), get("code_challenge_method").as_str(), get("login_hint").as_str()), ("app", "S256", "jan@outlook.com"));
        assert_eq!(get("code_challenge"), URL_SAFE_NO_PAD.encode(Sha256::digest(pending.verifier.as_bytes())));
        let (page_url, state) = (pending.url.clone(), pending.state.clone());
        let browser = std::thread::spawn(move || (visit(&page_url, "code=evil&state=wrong"), visit(&page_url, &format!("code=4%2F0A&state={state}"))));
        assert_eq!(pending.code(&page()), Ok("4/0A".into()));
        let (evil, good) = browser.join().unwrap();
        assert!(evil.starts_with("HTTP/1.1 404") && good.contains("Gotowe"));
    }

    #[test]
    fn a_refusal_in_the_browser_and_a_cancel_end_the_wait() {
        let start = || Pending::start(Provider::Google, &App { id: "app".into(), secret: "s".into() }, "jan@gmail.com").unwrap();
        let pending = start();
        let (url, state) = (pending.url.clone(), pending.state.clone());
        let browser = std::thread::spawn(move || visit(&url, &format!("error=access_denied&state={state}")));
        assert_eq!(pending.code(&page()), Err(Error::SignIn("access_denied".into())));
        assert!(browser.join().unwrap().contains("Nie uda"));
        let pending = start();
        pending.canceller().store(true, Ordering::Relaxed);
        assert_eq!(pending.code(&page()), Err(Error::SignIn(Reason::Cancelled.into())));
    }

    #[test]
    fn reads_what_the_token_server_answers() {
        let claims = URL_SAFE_NO_PAD.encode(r#"{"preferred_username":"jan@outlook.com"}"#);
        let good = tokens(200, &format!(r#"{{"access_token":"a","expires_in":3600,"refresh_token":"r","id_token":"h.{claims}.s"}}"#), 1000).unwrap();
        assert_eq!((good.access.as_str(), good.expires, good.refresh.as_deref(), good.email.as_deref()), ("a", 4540, Some("r"), Some("jan@outlook.com")));
        assert_eq!(tokens(400, r#"{"error":"invalid_grant","error_description":"AADSTS70000: gone.\r\nTrace ID: 1"}"#, 0).err(), Some(Error::SignInAgain("AADSTS70000: gone.".into())));
        assert!(matches!(tokens(401, r#"{"error":"invalid_client"}"#, 0), Err(Error::SignIn(_))));
        assert!(matches!(tokens(503, "<html>", 0), Err(Error::Offline(_))));
    }
}
