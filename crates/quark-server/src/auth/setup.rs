//! First run: while no admin exists, the setup token lets one visitor create the first admin.
//!
//! The token comes from `QUARK_SETUP_TOKEN` or, when that is not set, is generated at each start
//! while setup is still required and logged that once. Only its hash is stored. Creating the first
//! admin deletes it, after which it is useless.

use crate::auth::secrets;
use crate::state::AppState;

/// The `kv` key holding the setup token's hash.
pub const SETUP_TOKEN_KEY: &str = "setup_token_hash";

/// Prepares the setup token for this start. Returns the token when it was generated, so it can be
/// logged.
pub async fn prepare(state: &AppState) -> anyhow::Result<Option<String>> {
    let now = state.now();
    if state.store.count_active_admins().await? > 0 {
        state.store.kv_delete(SETUP_TOKEN_KEY).await?;
        return Ok(None);
    }
    let (token, generated) = match &state.config.setup_token {
        Some(t) => (t.expose().to_string(), false),
        None => (secrets::opaque(), true),
    };
    state
        .store
        .kv_put(SETUP_TOKEN_KEY, &secrets::hash(&token), now)
        .await?;
    Ok(generated.then_some(token))
}

/// Whether `token` is the current setup token.
pub async fn check(state: &AppState, token: &str) -> anyhow::Result<bool> {
    let stored = state.store.kv_get(SETUP_TOKEN_KEY).await?;
    Ok(stored.is_some_and(|h| secrets::same(&h, &secrets::hash(token))))
}
