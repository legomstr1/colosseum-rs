//! What players report from inside the game, as issues on GitHub
//! (docs/ONLINE.md, "Feedback").
//!
//! One [`Reports`] object takes every report. It limits how many are sent,
//! keeps the screenshots and opens the issue. The repository is public, so
//! an issue only links to its screenshot, which needs the site password.

use crate::{json_error, now, random_hex};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::*;

const ISSUES: &str = "https://api.github.com/repos/legomstr1/colosseum-rs/issues";
const MAX_TEXT: usize = 5000;
const MAX_TITLE: usize = 80;
const MAX_DETAIL: usize = 300;
/// In base64, which is how it's stored: a stored value can't pass 2 MB.
const MAX_PICTURE: usize = 1_900_000;
const MAX_BODY: usize = MAX_PICTURE + 50_000;
/// Reports taken in any hour, from everyone together. The issues are public
/// and opened in the owner's name, so a leaked password mustn't flood them.
const PER_HOUR: usize = 20;
const HOUR_MS: f64 = 3_600_000.0;
const RECENT: &str = "recent";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Bug,
    Idea,
}

#[derive(Deserialize)]
struct Report {
    kind: Kind,
    text: String,
    /// Which game and move the player was looking at, if any.
    #[serde(default)]
    game: String,
    /// A JPEG in base64.
    screenshot: Option<String>,
}

impl Report {
    fn check(&self) -> std::result::Result<(), &'static str> {
        let text = self.text.trim();
        if text.is_empty() {
            return Err("Say what it's about.");
        }
        if text.chars().count() > MAX_TEXT {
            return Err("That's too long. Keep it under 5,000 characters.");
        }
        match &self.screenshot {
            Some(s) if s.len() > MAX_PICTURE => Err("That picture is too big."),
            Some(s) if !STANDARD.decode(s).is_ok_and(|b| b.starts_with(&[0xff, 0xd8, 0xff])) => {
                Err("That picture can't be read.")
            }
            _ => Ok(()),
        }
    }

    /// The body of GitHub's "create an issue".
    fn issue(&self, browser: &str, picture: Option<&str>) -> Value {
        let text = self.text.trim();
        let mut body = plain(text);
        body.push_str("\n\n---\n");
        for (name, value) in [("Game", self.game.as_str()), ("Browser", browser)] {
            if !value.trim().is_empty() {
                body.push_str(&format!("**{name}:** {}  \n", plain(&clip(value, MAX_DETAIL))));
            }
        }
        if let Some(url) = picture {
            body.push_str(&format!("**Screenshot** (needs the site password): {url}  \n"));
        }
        let label = match self.kind {
            Kind::Bug => "bug",
            Kind::Idea => "enhancement",
        };
        let title = clip(text.lines().next().unwrap_or_default(), MAX_TITLE);
        json!({ "title": title, "body": body, "labels": [label, "from app"] })
    }
}

/// On one line, and cut at a word if it's long.
fn clip(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = text.char_indices().nth(most) else {
        return text;
    };
    let cut = &text[..end];
    format!("{}…", cut.rsplit_once(' ').map_or(cut, |(words, _)| words))
}

/// Shown on GitHub as it was typed: no formatting, pictures or HTML, and
/// nobody is notified by an `@name` or linked by a `#1`.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("  \n"),
            '@' | '#' => {
                out.push('\\');
                out.push(c);
                out.push('\u{200b}');
            }
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            // Four spaces' worth at the start of a line would make it code.
            '\t' => out.push(' '),
            c if c.is_ascii_punctuation()
                && !matches!(c, '\'' | '"' | ',' | '/' | ':' | '?' | ';' | '%') =>
            {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

fn token(env: &Env) -> Option<String> {
    let token = env.secret("GITHUB_TOKEN").ok()?.to_string();
    (!token.is_empty()).then_some(token)
}

/// `/api/feedback`, once the caller has shown the site password:
/// - `GET /api/feedback`: 200 if reports can be sent, so the page offers it.
/// - `POST /api/feedback {kind, text, game?, screenshot?}`: opens an issue.
/// - `GET /api/feedback/{id}.jpg`: a report's screenshot.
pub async fn route(req: Request, env: &Env) -> Result<Response> {
    let path = req.path();
    match (req.method(), path.strip_prefix("/api/feedback/")) {
        (Method::Get, None) if token(env).is_some() => {
            return Response::from_json(&json!({ "ok": true }));
        }
        (Method::Get, None) => return json_error(503, "the server has no GITHUB_TOKEN set"),
        (Method::Get, Some(_)) | (Method::Post, None) => {}
        _ => return json_error(405, "method not allowed"),
    }
    let size = req.headers().get("Content-Length")?;
    if size.and_then(|n| n.parse().ok()).is_some_and(|n: usize| n > MAX_BODY) {
        return json_error(413, "That picture is too big.");
    }
    let reports = env.durable_object("REPORTS")?.id_from_name("reports")?.get_stub()?;
    reports.fetch_with_request(req).await
}

fn picture_key(id: &str) -> String {
    format!("picture:{id}")
}

#[durable_object]
pub struct Reports {
    state: State,
    env: Env,
}

impl DurableObject for Reports {
    fn new(state: State, env: Env) -> Self {
        Reports { state, env }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        match req.path().strip_prefix("/api/feedback/") {
            Some(name) => self.picture(name).await,
            None => self.report(req).await,
        }
    }
}

impl Reports {
    async fn picture(&self, name: &str) -> Result<Response> {
        let stored: Option<String> = match name.strip_suffix(".jpg") {
            Some(id) => self.state.storage().get(&picture_key(id)).await?,
            None => None,
        };
        let Some(bytes) = stored.and_then(|s| STANDARD.decode(s).ok()) else {
            return json_error(404, "no such picture");
        };
        let mut res = Response::from_bytes(bytes)?;
        let headers = res.headers_mut();
        headers.set("Content-Type", "image/jpeg")?;
        headers.set("X-Content-Type-Options", "nosniff")?;
        headers.set("Cache-Control", "private, max-age=86400")?;
        Ok(res)
    }

    async fn report(&self, mut req: Request) -> Result<Response> {
        let Ok(report) = serde_json::from_str::<Report>(&req.text().await?) else {
            return json_error(400, "bad request");
        };
        if let Err(message) = report.check() {
            return json_error(422, message);
        }
        let Some(token) = token(&self.env) else {
            return json_error(503, "the server has no GITHUB_TOKEN set");
        };

        let storage = self.state.storage();
        let t = now();
        let mut recent: Vec<f64> = storage.get(RECENT).await?.unwrap_or_default();
        recent.retain(|&x| t - x < HOUR_MS);
        if recent.len() >= PER_HOUR {
            return json_error(429, "Too many reports just now. Try again in an hour.");
        }
        recent.push(t);
        storage.put(RECENT, &recent).await?;

        // Before the issue, which links to it.
        let mut picture = None;
        if let Some(data) = &report.screenshot {
            let id = random_hex();
            storage.put(&picture_key(&id), data).await?;
            picture = Some(id);
        }
        let origin = req.url()?.origin().ascii_serialization();
        let link = picture.as_ref().map(|id| format!("{origin}/api/feedback/{id}.jpg"));
        let browser = req.headers().get("User-Agent")?.unwrap_or_default();
        match self.open_issue(&token, &report.issue(&browser, link.as_deref())).await {
            Ok(201) => return Response::from_json(&json!({ "ok": true })),
            Ok(status) => console_error!("GitHub answered a report with {status}"),
            Err(e) => console_error!("couldn't send a report to GitHub: {e}"),
        }
        if let Some(id) = &picture {
            storage.delete(&picture_key(id)).await?;
        }
        json_error(502, "That couldn't be sent. Try again later.")
    }

    /// GitHub's status: 201 when the issue is open.
    async fn open_issue(&self, token: &str, issue: &Value) -> Result<u16> {
        // GITHUB_ISSUES points at a stand-in for GitHub while testing.
        let url = self.env.var("GITHUB_ISSUES").map_or_else(|_| ISSUES.into(), |v| v.to_string());
        let headers = Headers::new();
        headers.set("Authorization", &format!("Bearer {token}"))?;
        headers.set("Accept", "application/vnd.github+json")?;
        headers.set("Content-Type", "application/json")?;
        headers.set("User-Agent", "Impresario")?;
        headers.set("X-GitHub-Api-Version", "2022-11-28")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(issue.to_string().into()));
        let req = Request::new_with_init(&url, &init)?;
        Ok(Fetch::Request(req).send().await?.status_code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(value: Value) -> Report {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn becomes_an_issue() {
        let r = report(json!({ "kind": "bug", "text": "Dice vanish\nafter undo", "game": "online ABC123, move 7" }));
        let issue = r.issue("Safari (iPhone)", Some("https://x.test/api/feedback/a.jpg"));
        assert_eq!(issue["title"], "Dice vanish");
        assert_eq!(issue["labels"], json!(["bug", "from app"]));
        let body = issue["body"].as_str().unwrap();
        assert!(body.starts_with("Dice vanish  \nafter undo\n\n---\n**Game:** online ABC123, move 7  \n"));
        assert!(body.contains("**Browser:** Safari \\(iPhone\\)"));
        assert!(body.contains("https://x.test/api/feedback/a.jpg"));
    }

    #[test]
    fn an_idea_is_an_enhancement() {
        let issue = report(json!({ "kind": "idea", "text": "Sounds" })).issue("", None);
        assert_eq!(issue["labels"], json!(["enhancement", "from app"]));
        assert_eq!(issue["body"], "Sounds\n\n---\n");
    }

    #[test]
    fn says_only_what_was_typed() {
        assert_eq!(plain("@octocat #12"), "\\@\u{200b}octocat \\#\u{200b}12");
        assert_eq!(plain("![x](http://a) <img> `b`"), "\\!\\[x\\]\\(http://a\\) &lt;img\\> \\`b\\`");
    }

    #[test]
    fn long_titles_end_at_a_word() {
        let title = clip(&"lion ".repeat(30), MAX_TITLE);
        assert!(title.ends_with("lion…") && title.chars().count() <= MAX_TITLE + 1);
        assert_eq!(clip(&"é".repeat(90), 80).chars().count(), 81);
    }

    #[test]
    fn turns_down_what_it_cannot_use() {
        let text = |t: &str| report(json!({ "kind": "idea", "text": t })).check();
        assert!(text(" \n").is_err());
        assert!(text(&"a".repeat(MAX_TEXT + 1)).is_err());
        assert!(text("ok").is_ok());
        let picture = |s: String| report(json!({ "kind": "idea", "text": "a", "screenshot": s })).check();
        assert!(picture(STANDARD.encode([0xff, 0xd8, 0xff, 1])).is_ok());
        assert!(picture(STANDARD.encode("<svg>")).is_err());
        assert!(picture("not base64!".into()).is_err());
        assert!(picture("A".repeat(MAX_PICTURE + 1)).is_err());
    }
}
