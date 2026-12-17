//! The site's own `/api/*` routes: symbol index, Google sign-in and the account proxy.

use super::*;
use axum::body::Bytes;
use axum::extract::Query;
use axum::response::Redirect;

const SESSION_COOKIE: &str = "psx_session";
const STATE_COOKIE: &str = "psx_oauth_state";
const MAX_AGE: u64 = 60 * 60 * 24 * 90;

const ALLOWED: [&str; 27] = [
    "viewer", "portfolioView", "benchmark", "recordTransaction", "listPortfolios", "createPortfolio", "renamePortfolio", "deletePortfolio",
    "updateTransaction", "deleteTransaction", "listApiKeys", "createApiKey", "revokeApiKey", "searchSymbols", "symbolPreview", "listWatchlist",
    "setWatched", "digest", "analyze",
    "connectedApps", "disconnectApp", "myApps", "createApp", "rotateAppSecret", "setAppGoogleClients", "updateApp", "deleteApp",
];

/// Read one cookie from the request.
pub fn cookie(h: &HeaderMap, name: &str) -> Option<String> {
    let raw = h.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
}

fn set_cookie(name: &str, value: &str, max_age: u64, secure: bool) -> HeaderValue {
    let v = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}", if secure { "; Secure" } else { "" });
    HeaderValue::from_str(&v).unwrap_or(HeaderValue::from_static(""))
}

fn origin(h: &HeaderMap) -> String {
    let host = h.get("x-forwarded-host").or(h.get(header::HOST)).and_then(|v| v.to_str().ok()).unwrap_or("psxlens.com");
    let proto = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or(if host.starts_with("127.") || host.starts_with("localhost") { "http" } else { "https" });
    format!("{proto}://{host}")
}

/// Refuse a state-changing request another site's page sent.
pub fn cross_site(h: &HeaderMap) -> bool {
    if let Some(s) = h.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        return s != "same-origin" && s != "none";
    }
    let Some(o) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return false };
    let host = h.get("x-forwarded-host").or(h.get(header::HOST)).and_then(|v| v.to_str().ok()).unwrap_or("");
    o.split("://").nth(1).map(|x| x != host).unwrap_or(true)
}

/// Only same-site relative paths survive as a post-sign-in destination.
fn safe_next(n: Option<&str>) -> String {
    match n {
        Some(n) if n.starts_with('/') && !n.starts_with("//") && !n.contains('\\') => n.to_string(),
        _ => "/portfolio".into(),
    }
}

fn json_resp(status: StatusCode, v: &Value) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (status, h, v.to_string()).into_response()
}

/// POST JSON to the account API, optionally as a session.
pub async fn account_post(path: &str, body: &Value, token: Option<&str>, extra: &[(&str, &str)]) -> Option<(StatusCode, Value)> {
    let mut req = client().post(format!("{}{}", api_base(), path)).header("content-type", "application/json").header("accept", "application/json").body(body.to_string());
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    if let Ok(k) = std::env::var("PSX_INTERNAL_KEY") {
        req = req.header("x-internal-key", k);
    }
    let r = req.send().await.ok()?;
    let st = StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let b = r.bytes().await.ok()?;
    Some((st, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}

/// `/api/symbols`: compact symbol index for the search palette.
pub async fn symbols() -> Response {
    let mut rows: Vec<Value> = Vec::new();
    let mut cursor = Some("0".to_string());
    let mut pages = 0;
    while let (Some(c), true) = (cursor.clone(), pages < 6) {
        pages += 1;
        let Some(r) = fetch(&format!("/v1/screener?limit=500&cursor={}", enc(&c)), 60).await else { break };
        let list = if r.at("matches").is_array() { r.at("matches") } else { r.at("data") };
        for x in list.rows() {
            rows.push(serde_json::json!({"s": x.at("symbol"), "n": x.at("name"), "sec": x.at("sector"), "p": x.at("price"), "c": x.at("change_pct").f().or(x.at("daily_change_pct").f())}));
        }
        cursor = r.at("next_cursor").as_str().map(String::from);
    }
    if rows.is_empty() {
        return json_resp(StatusCode::SERVICE_UNAVAILABLE, &serde_json::json!({"data": []}));
    }
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300, s-maxage=900, stale-while-revalidate=3600"));
    (StatusCode::OK, h, serde_json::json!({"data": rows}).to_string()).into_response()
}

/// Step 1 of Google sign-in.
pub async fn google_start(headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let Ok(client_id) = std::env::var("GOOGLE_CLIENT_ID") else {
        return json_resp(StatusCode::SERVICE_UNAVAILABLE, &serde_json::json!({"error": {"code": "NOT_CONFIGURED", "message": "Google sign-in is not configured"}}));
    };
    let mut buf = [0u8; 24];
    let _ = getrandom::fill(&mut buf);
    let state: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let next = safe_next(q.get("next").map(String::as_str));
    let o = origin(&headers);
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&prompt=select_account",
        enc(&client_id),
        enc(&format!("{o}/api/auth/google/callback")),
        enc("openid email profile"),
        state
    );
    let cookie_val = enc(&serde_json::json!({"state": state, "next": next}).to_string());
    let mut r = Redirect::temporary(&url).into_response();
    r.headers_mut().append(header::SET_COOKIE, set_cookie(STATE_COOKIE, &cookie_val, 600, o.starts_with("https")));
    r
}

fn unenc(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 0 && i + 2 <= b.len() - 1 + 0 {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn fail(o: &str, reason: &str) -> Response {
    let mut r = Redirect::temporary(&format!("{o}/portfolio?signin={reason}")).into_response();
    r.headers_mut().append(header::SET_COOKIE, set_cookie(STATE_COOKIE, "", 0, o.starts_with("https")));
    r
}

/// Step 2 of Google sign-in: exchange the code, verify the ID token, get a session.
pub async fn google_callback(headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let o = origin(&headers);
    let (Ok(cid), Ok(secret), Ok(link)) = (std::env::var("GOOGLE_CLIENT_ID"), std::env::var("GOOGLE_CLIENT_SECRET"), std::env::var("PSXLENS_LINK_SECRET")) else { return fail(&o, "not-configured") };
    let saved: Value = cookie(&headers, STATE_COOKIE).and_then(|c| serde_json::from_str(&unenc(&c)).ok()).unwrap_or(Value::Null);
    if q.contains_key("error") {
        return fail(&o, "cancelled");
    }
    let (Some(code), Some(st)) = (q.get("code"), saved.at("state").as_str()) else { return fail(&o, "state") };
    if q.get("state").map(String::as_str) != Some(st) {
        return fail(&o, "state");
    }
    let form = [("code", code.as_str()), ("client_id", cid.as_str()), ("client_secret", secret.as_str()), ("redirect_uri", &format!("{o}/api/auth/google/callback")), ("grant_type", "authorization_code")];
    let Ok(resp) = client().post("https://oauth2.googleapis.com/token").form(&form).send().await else { return fail(&o, "google") };
    if !resp.status().is_success() {
        return fail(&o, "google");
    }
    let tok: Value = resp.bytes().await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let Some(jwt) = tok.at("id_token").as_str() else { return fail(&o, "google") };
    let payload = jwt.split('.').nth(1).unwrap_or("");
    let claims: Value = {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
    };
    let iss_ok = matches!(claims.at("iss").st(), "https://accounts.google.com" | "accounts.google.com");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    if claims.at("aud").st() != cid || !iss_ok || claims.at("exp").f().unwrap_or(0.0) < now || claims.at("sub").st().is_empty() || claims.at("email").st().is_empty() || claims.at("email_verified").as_bool() != Some(true) {
        return fail(&o, "unverified");
    }
    let prev = cookie(&headers, SESSION_COOKIE);
    let body = serde_json::json!({"token": prev, "sub": claims.at("sub").st(), "email": claims.at("email").st()});
    let Some((s, j)) = account_post("/v1/me/oauth/google", &body, None, &[("x-link-secret", &link)]).await else { return fail(&o, "account") };
    let Some(token) = j.at("data").at("token").as_str().filter(|_| s.is_success()) else { return fail(&o, "account") };
    let mut r = Redirect::temporary(&format!("{o}{}", safe_next(saved.at("next").as_str()))).into_response();
    let secure = o.starts_with("https");
    r.headers_mut().append(header::SET_COOKIE, set_cookie(SESSION_COOKIE, token, MAX_AGE, secure));
    r.headers_mut().append(header::SET_COOKIE, set_cookie(STATE_COOKIE, "", 0, secure));
    r
}

/// Sign out on this device.
pub async fn logout(headers: HeaderMap) -> Response {
    if let Some(t) = cookie(&headers, SESSION_COOKIE) {
        let _ = account_post("/v1/me/signout", &Value::Object(Default::default()), Some(&t), &[]).await;
    }
    let mut r = json_resp(StatusCode::OK, &serde_json::json!({"data": {"signed_out": true}}));
    r.headers_mut().append(header::SET_COOKIE, set_cookie(SESSION_COOKIE, "", 0, origin(&headers).starts_with("https")));
    r
}

/// The browser's door to `/v1/me/app/{fn}`, with the session from the cookie.
pub async fn me_app(headers: HeaderMap, axum::extract::Path(func): axum::extract::Path<String>, body: Bytes) -> Response {
    if cross_site(&headers) {
        return json_resp(StatusCode::FORBIDDEN, &serde_json::json!({"error": {"code": "FORBIDDEN", "message": "cross-site request refused"}}));
    }
    if !ALLOWED.contains(&func.as_str()) {
        return json_resp(StatusCode::NOT_FOUND, &serde_json::json!({"error": {"code": "DATA_NOT_FOUND", "message": "unknown function"}}));
    }
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Object(Default::default()));
    let token = cookie(&headers, SESSION_COOKIE);
    if func == "viewer" && token.is_none() {
        return json_resp(StatusCode::OK, &serde_json::json!({"data": {"authenticated": false}}));
    }
    let Some((st, j)) = account_post(&format!("/v1/me/app/{func}"), &b, token.as_deref(), &[]).await else {
        return json_resp(StatusCode::BAD_GATEWAY, &serde_json::json!({"error": {"code": "SOURCE_UNAVAILABLE", "message": "the account service did not answer"}}));
    };
    let mut r = json_resp(st, &j);
    if st == StatusCode::UNAUTHORIZED && token.is_some() {
        r.headers_mut().append(header::SET_COOKIE, set_cookie(SESSION_COOKIE, "", 0, origin(&headers).starts_with("https")));
    }
    r
}

/// Link an AI-created account into the signed-in person's account.
pub async fn claim(headers: HeaderMap, body: Bytes) -> Response {
    let Some(t) = cookie(&headers, SESSION_COOKIE) else { return json_resp(StatusCode::UNAUTHORIZED, &serde_json::json!({"error": {"message": "sign in first"}})) };
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let key = b.at("api_key").st().to_string();
    match account_post("/v1/me/claim", &serde_json::json!({"api_key": key}), Some(&t), &[]).await {
        Some((s, j)) => json_resp(s, &j),
        None => json_resp(StatusCode::BAD_GATEWAY, &serde_json::json!({"error": {"message": "the account service did not answer"}})),
    }
}

/// The consent form posts here; approving redirects to the client with a code.
pub async fn approve(headers: HeaderMap, body: Bytes) -> Response {
    if cross_site(&headers) {
        return json_resp(StatusCode::FORBIDDEN, &serde_json::json!({"error": {"code": "FORBIDDEN", "message": "cross-site request refused"}}));
    }
    let form: HashMap<String, String> = String::from_utf8_lossy(&body).split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (unenc(&k.replace('+', " ")), unenc(&v.replace('+', " ")))).collect();
    let f = |k: &str| form.get(k).cloned().unwrap_or_default();
    let mut back = vec![];
    for k in ["client_id", "redirect_uri", "code_challenge", "code_challenge_method", "state"] {
        if !f(k).is_empty() {
            back.push(format!("{k}={}", enc(&f(k))));
        }
    }
    back.push("response_type=code".into());
    let back_url = |extra: &str| format!("/oauth/authorize?{}{extra}", back.join("&"));
    let Some(t) = cookie(&headers, SESSION_COOKIE) else { return Redirect::to(&back_url("")).into_response() };
    let scope: String = if f("scope").is_empty() { "portfolio:read".into() } else { f("scope").chars().take(200).collect() };
    let payload = serde_json::json!({
        "client_id": f("client_id"), "redirect_uri": f("redirect_uri"), "code_challenge": f("code_challenge"),
        "code_challenge_method": if f("code_challenge_method").is_empty() { "S256".into() } else { f("code_challenge_method") },
        "scope": scope, "state": if f("state").is_empty() { Value::Null } else { Value::String(f("state")) }
    });
    let res = account_post("/v1/me/oauth/approve", &payload, Some(&t), &[]).await;
    match res.as_ref().and_then(|(_, j)| j.at("data").at("redirect").as_str().map(String::from)) {
        Some(url) => Redirect::to(&url).into_response(),
        None => {
            let msg = res.as_ref().map(|(_, j)| j.at("message").st().to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| "could not approve".into());
            Redirect::to(&back_url(&format!("&error={}", enc(&msg)))).into_response()
        }
    }
}
