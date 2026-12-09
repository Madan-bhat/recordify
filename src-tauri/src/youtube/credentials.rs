//! App-owned Google OAuth credentials.
//!
//! End users only click "Sign in with Google". The Desktop OAuth client belongs to
//! Recordify and is supplied at build time (or via env for local/dev overrides):
//!
//! - `RECORDIFY_YOUTUBE_CLIENT_ID`
//! - `RECORDIFY_YOUTUBE_CLIENT_SECRET`
//!
//! Compile-time values are baked with `option_env!` so release builds from CI can
//! ship a working Sign-in button without exposing setup to users.

pub fn google_client_id() -> String {
    runtime_or_baked("RECORDIFY_YOUTUBE_CLIENT_ID", option_env!("RECORDIFY_YOUTUBE_CLIENT_ID"))
}

pub fn google_client_secret() -> String {
    runtime_or_baked(
        "RECORDIFY_YOUTUBE_CLIENT_SECRET",
        option_env!("RECORDIFY_YOUTUBE_CLIENT_SECRET"),
    )
}

pub fn is_configured() -> bool {
    !google_client_id().trim().is_empty()
}

fn runtime_or_baked(runtime_key: &str, baked: Option<&str>) -> String {
    if let Ok(value) = std::env::var(runtime_key) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    baked.unwrap_or("").trim().to_owned()
}
