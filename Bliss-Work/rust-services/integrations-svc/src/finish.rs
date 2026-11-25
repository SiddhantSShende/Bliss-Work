//! `_finish`: send the browser back to whichever client started the OAuth flow
//! (`app/routes/oauth_finish.py`).
//!
//! Web gets a plain 302 into the SPA. Desktop gets an HTML interstitial rather than a redirect:
//! browsers refuse to auto-navigate a 3xx into an unregistered custom scheme.

use axum::body::Body;
use axum::http::{HeaderValue, Response, StatusCode};

use crate::provider::oauth::browser_session_cookie_name;

/// The ONLY non-web return target. Stored by connect-start as a mode, never as a client URL.
pub const DESKTOP_RETURN: &str = "taskboard://oauth";
const DEFAULT_APP_PATH: &str = "/app/integrations";

pub fn app_url(web_origin: &str, suffix: &str) -> String {
    format!(
        "{}{DEFAULT_APP_PATH}{suffix}",
        web_origin.trim_end_matches('/')
    )
}

/// Python's `html.escape(s, quote=True)`.
pub fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Starlette's `RedirectResponse` location quoting: `quote(url, safe=":/%#?=@[]!$&'()*+,;")`.
pub fn starlette_quote_location(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for byte in url.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(char::from(byte));
            }
            b':' | b'/' | b'%' | b'#' | b'?' | b'=' | b'@' | b'[' | b']' | b'!' | b'$' | b'&'
            | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' => out.push(char::from(byte)),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub fn finish(
    web_origin: &str,
    redirect_after: Option<&str>,
    params: &str,
    state: Option<&str>,
) -> Response<Body> {
    let mut response = if redirect_after != Some(DESKTOP_RETURN) {
        let location = starlette_quote_location(&app_url(web_origin, params));
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::FOUND;
        if let Ok(value) = HeaderValue::from_str(&location) {
            response.headers_mut().insert("location", value);
        }
        response
            .headers_mut()
            .insert("content-length", HeaderValue::from_static("0"));
        response
    } else {
        let escaped = html_escape(&format!("{DESKTOP_RETURN}{params}"));
        let html = format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n\
<meta http-equiv=\"refresh\" content=\"0;url={escaped}\">\n\
<title>Returning to BlissWork…</title>\n\
<style>\n \
body{{font:16px/1.5 system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;\n       \
display:grid;place-items:center;min-height:100vh;margin:0;\n       \
background:#f7f7fb;color:#2a2440;text-align:center}}\n \
a{{color:#6d5bf0;font-weight:600}}\n\
</style></head>\n\
<body><main>\n  \
<h1>All set</h1>\n  \
<p>Returning you to BlissWork…</p>\n  \
<p><a href=\"{escaped}\">Open BlissWork</a></p>\n  \
<p style=\"color:#6b6580;font-size:14px\">You can close this tab.</p>\n\
</main></body></html>"
        );
        let mut response = Response::new(Body::from(html.clone()));
        *response.status_mut() = StatusCode::OK;
        let headers = response.headers_mut();
        headers.insert(
            "content-type",
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        if let Ok(value) = HeaderValue::from_str(&html.len().to_string()) {
            headers.insert("content-length", value);
        }
        response
    };
    if let Some(state) = state.filter(|s| !s.is_empty()) {
        // Starlette `delete_cookie(path="/ext", httponly=True, samesite="lax")`.
        // Starlette's `delete_cookie` stamps `expires` with the current time (RFC 1123, GMT).
        let cookie = format!(
            "{}=\"\"; expires={}; HttpOnly; Max-Age=0; Path=/ext; SameSite=lax",
            browser_session_cookie_name(state),
            chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT")
        );
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append("set-cookie", value);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_flow_is_a_302_into_the_spa_and_clears_the_session_cookie() {
        let response = finish("https://app.example/", None, "?connected=gmail", Some("st"));
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(
            response.headers()["location"],
            "https://app.example/app/integrations?connected=gmail"
        );
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        assert!(cookie.starts_with("bw_oauth_"));
        assert!(cookie.contains("Max-Age=0") && cookie.contains("Path=/ext"));
        assert!(
            !cookie.contains("1970"),
            "expires is the current time, as Starlette writes it"
        );
    }

    #[test]
    fn desktop_flow_is_an_interstitial_and_escapes_the_target() {
        let response = finish(
            "https://app.example",
            Some(DESKTOP_RETURN),
            "?error=a%22b",
            None,
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get("set-cookie").is_none());
    }

    #[test]
    fn a_client_supplied_return_value_can_never_become_a_redirect_target() {
        // Anything other than the exact desktop mode is a web redirect to OUR origin.
        let response = finish(
            "https://app.example",
            Some("https://evil.example/"),
            "?connected=gmail",
            None,
        );
        assert_eq!(response.status(), StatusCode::FOUND);
        assert!(
            response.headers()["location"]
                .to_str()
                .unwrap()
                .starts_with("https://app.example/")
        );
    }

    #[test]
    fn html_escape_matches_python() {
        assert_eq!(
            html_escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#x27;"
        );
    }
}
