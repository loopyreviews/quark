//! Signing in: first-run setup, login and logout, the password, invites and the device flow.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Duration;
use quark_model::user::DeviceStart;
use quark_model::{
    AcceptInvite, ApiError, AuditOutcome, ChangePassword, DeviceCode, DeviceDecision, DeviceGrant,
    DevicePoll, DeviceRequest, ErrorCode, IdKind, Invite, Login, Me, Role, Scope, Setup, Token,
    Violation, new_id,
};
use quark_store::{
    DeviceRow, DeviceStatus, InviteRow, NewDeviceCode, NewUser, UserChanges, UserRow,
};

use crate::api::invalid_field;
use crate::api::tokens::{mint, normalize_scopes};
use crate::api::users::{check_display_name, check_email, check_username};
use crate::audit::Caller;
use crate::auth::password::Passwords;
use crate::auth::{Credential, Reader, SessionOnly, secrets, session, setup};
use crate::error::{ApiResult, AppError, Body, Path};
use crate::state::AppState;

/// How long a device code works.
pub const DEVICE_TTL: Duration = Duration::minutes(10);
/// How long a client must wait between polls.
pub const DEVICE_INTERVAL: Duration = Duration::seconds(5);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/setup", post(do_setup))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
        .route("/auth/invites/accept", post(accept_invite))
        .route("/auth/invites/{token}", get(get_invite))
        .route("/auth/device", post(device_start))
        .route("/auth/device/token", post(device_poll))
        .route("/auth/device/approve", post(device_decide))
        .route("/auth/device/{user_code}", get(device_request))
}

/// The signed-in user, their usage, and the token when one was used.
pub async fn me_of(state: &AppState, user: &UserRow, token: Option<Token>) -> ApiResult<Me> {
    let view = state.user_view(user);
    let usage = crate::usage::summary(state, user, &view.policy).await?;
    Ok(Me {
        user: view,
        usage,
        token,
    })
}

fn with_cookies(cookies: [HeaderValue; 2], body: impl IntoResponse) -> Response {
    let [a, b] = cookies;
    (
        AppendHeaders([(header::SET_COOKIE, a), (header::SET_COOKIE, b)]),
        body,
    )
        .into_response()
}

fn wrong_login() -> AppError {
    ApiError::new(
        ErrorCode::Unauthenticated,
        "The username or password is not right.",
    )
    .hint("Check both and try again. An admin can send you a link to choose a new password.")
    .into()
}

fn too_many(wait: u64) -> AppError {
    AppError::rate_limited("There have been too many failed attempts.", wait)
}

async fn do_setup(
    State(state): State<AppState>,
    caller: Caller,
    door: session::Door,
    Body(req): Body<Setup>,
) -> ApiResult<Response> {
    let now = state.now();
    if let Some(wait) = state.limiter.login_wait(caller.ip.as_deref(), "setup", now) {
        return Err(too_many(wait));
    }
    if state.store.count_active_admins().await? > 0 {
        return Err(ApiError::conflict("Quark is already set up.")
            .hint("Sign in instead.")
            .into());
    }
    if !setup::check(&state, &req.setup_token).await? {
        state
            .limiter
            .login_failed(caller.ip.as_deref(), "setup", now);
        state
            .audit(
                &caller.actor(),
                "auth.setup",
                None,
                AuditOutcome::Denied,
                "Setup was refused: the setup token was not right.",
            )
            .await;
        return Err(
            ApiError::new(ErrorCode::Unauthenticated, "The setup token is not right.")
                .hint("It is printed in the server's log at startup, or set in QUARK_SETUP_TOKEN.")
                .into(),
        );
    }

    let username = req.username.trim().to_string();
    let mut violations = Vec::new();
    violations.extend(check_username(
        "username",
        &username,
        &state.config.namespace,
    ));
    let email = check_email("email", req.email.as_deref()).unwrap_or_else(|v| {
        violations.push(v);
        None
    });
    let display_name = check_display_name("display_name", req.display_name.as_deref(), &username)
        .unwrap_or_else(|v| {
            violations.push(v);
            String::new()
        });
    if let Err(e) = Passwords::check("password", &req.password) {
        violations.extend(e.violations);
    }
    if !violations.is_empty() {
        return Err(ApiError::validation(violations).into());
    }
    let hash = state.passwords.hash(&req.password).await?;

    let mut tx = state.store.begin().await?;
    if tx.count_active_admins().await? > 0 {
        return Err(ApiError::conflict("Quark is already set up.")
            .hint("Sign in instead.")
            .into());
    }
    let user = tx
        .insert_user(&NewUser {
            id: new_id(IdKind::User),
            username: username.clone(),
            email,
            display_name,
            role: Role::Admin,
            password_hash: Some(hash),
            overrides: Default::default(),
            now,
        })
        .await?;
    tx.kv_delete(setup::SETUP_TOKEN_KEY).await?;
    tx.commit().await?;

    let cookies = session::start(&state, &user, &caller, door).await?;
    let actor = caller.actor().as_user(&user.username);
    state
        .audit(
            &actor,
            "auth.setup",
            Some(&user.username),
            AuditOutcome::Ok,
            format!("{} set Quark up and became its first admin.", user.username),
        )
        .await;
    state
        .hub
        .changed("users", Some(&user.id), Some(&user.username));
    let me = me_of(&state, &user, None).await?;
    Ok(with_cookies(cookies, Json(me)))
}

async fn login(
    State(state): State<AppState>,
    caller: Caller,
    door: session::Door,
    Body(req): Body<Login>,
) -> ApiResult<Response> {
    let now = state.now();
    let account = req.login.trim().to_string();
    if state.store.count_active_admins().await? == 0 {
        return Err(
            ApiError::new(ErrorCode::SetupRequired, "Quark has no admin yet.")
                .hint("Create the first admin with the setup token from the server's log.")
                .into(),
        );
    }
    if let Some(wait) = state
        .limiter
        .login_wait(caller.ip.as_deref(), &account, now)
    {
        return Err(too_many(wait));
    }
    let user = if account.is_empty() {
        None
    } else {
        state.store.user_by_login(&account).await?
    };
    // The same work whether or not the account exists, so the answer's timing says nothing.
    let ok = state
        .passwords
        .verify(
            &req.password,
            user.as_ref().and_then(|u| u.password_hash.as_deref()),
        )
        .await;
    let Some(user) = user.filter(|_| ok) else {
        state
            .limiter
            .login_failed(caller.ip.as_deref(), &account, state.now());
        state
            .audit(
                &caller.actor(),
                "auth.login",
                None,
                AuditOutcome::Denied,
                "A sign-in failed: the username or password was not right.",
            )
            .await;
        return Err(wrong_login());
    };
    let actor = caller.actor().as_user(&user.username);
    if !user.is_active() {
        state
            .audit(
                &actor,
                "auth.login",
                Some(&user.username),
                AuditOutcome::Denied,
                format!(
                    "{} was refused sign-in: the account is disabled.",
                    user.username
                ),
            )
            .await;
        return Err(
            ApiError::new(ErrorCode::Unauthenticated, "This account is disabled.")
                .hint("Ask an admin to enable it.")
                .into(),
        );
    }
    state.limiter.login_succeeded(&account);
    let cookies = session::start(&state, &user, &caller, door).await?;
    state
        .audit(
            &actor,
            "auth.login",
            Some(&user.username),
            AuditOutcome::Ok,
            format!("{} signed in.", user.username),
        )
        .await;
    let me = me_of(&state, &user, None).await?;
    Ok(with_cookies(cookies, Json(me)))
}

async fn logout(
    State(state): State<AppState>,
    door: session::Door,
    SessionOnly(auth): SessionOnly,
) -> ApiResult<Response> {
    if let Credential::Session { hash, .. } = &auth.credential {
        state.store.delete_session(hash).await?;
    }
    state
        .audit(
            &auth.actor(),
            "auth.logout",
            Some(auth.username()),
            AuditOutcome::Ok,
            format!("{} signed out.", auth.username()),
        )
        .await;
    Ok(with_cookies(
        session::clear_cookies(door),
        StatusCode::NO_CONTENT,
    ))
}

async fn me(State(state): State<AppState>, Reader(auth): Reader) -> ApiResult<Json<Me>> {
    let token = match auth.token_id() {
        Some(id) => state.store.token_by_id(id).await?.map(|t| {
            let mut t = t.to_token();
            t.last_used_at = state.token_use.get(&t.id).or(t.last_used_at);
            t
        }),
        None => None,
    };
    Ok(Json(me_of(&state, &auth.user, token).await?))
}

async fn change_password(
    State(state): State<AppState>,
    SessionOnly(auth): SessionOnly,
    Body(req): Body<ChangePassword>,
) -> ApiResult<StatusCode> {
    let now = state.now();
    let ip = auth.caller.ip.clone();
    if let Some(wait) = state
        .limiter
        .login_wait(ip.as_deref(), auth.username(), now)
    {
        return Err(too_many(wait));
    }
    if !state
        .passwords
        .verify(&req.current, auth.user.password_hash.as_deref())
        .await
    {
        state
            .limiter
            .login_failed(ip.as_deref(), auth.username(), now);
        state
            .audit(
                &auth.actor(),
                "auth.password",
                Some(auth.username()),
                AuditOutcome::Denied,
                format!(
                    "{} tried to change their password with a wrong current one.",
                    auth.username()
                ),
            )
            .await;
        return Err(invalid_field(
            "current",
            "wrong_password",
            "The current password is not right.",
        ));
    }
    Passwords::check("new", &req.new)?;
    let hash = state.passwords.hash(&req.new).await?;
    let keep = match &auth.credential {
        Credential::Session { hash, .. } => Some(hash.clone()),
        Credential::Token { .. } => None,
    };
    let mut tx = state.store.begin().await?;
    tx.set_password_hash(&auth.user.id, &hash, now).await?;
    let ended = tx
        .delete_user_sessions(&auth.user.id, keep.as_deref())
        .await?;
    tx.commit().await?;
    state.limiter.login_succeeded(auth.username());
    state
        .audit(
            &auth.actor(),
            "auth.password",
            Some(auth.username()),
            AuditOutcome::Ok,
            format!(
                "{} changed their password, ending {ended} other session{}.",
                auth.username(),
                if ended == 1 { "" } else { "s" }
            ),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Why an invite cannot be used, as an error; `Ok` when it can.
fn usable(invite: Option<InviteRow>, now: chrono::DateTime<chrono::Utc>) -> ApiResult<InviteRow> {
    let Some(invite) = invite else {
        return Err(ApiError::not_found("invite like that")
            .hint("The link may have been replaced by a newer one. Ask an admin for a new link.")
            .into());
    };
    if invite.accepted_at.is_some() {
        return Err(ApiError::conflict("This invite was already used.")
            .hint("Sign in, or ask an admin for a new link.")
            .into());
    }
    if invite.expires_at <= now {
        return Err(ApiError::conflict("This invite has expired.")
            .hint("Ask an admin for a new link.")
            .into());
    }
    Ok(invite)
}

async fn get_invite(
    State(state): State<AppState>,
    caller: Caller,
    Path(token): Path<String>,
) -> ApiResult<Json<Invite>> {
    let now = state.now();
    if let Some(wait) = state.limiter.hit(
        "invite",
        caller.ip.as_deref().unwrap_or("-"),
        120,
        Duration::minutes(10),
        now,
    ) {
        return Err(AppError::rate_limited("Too many invite lookups.", wait));
    }
    let invite = usable(
        state.store.invite_by_hash(&secrets::hash(&token)).await?,
        now,
    )?;
    Ok(Json(invite.to_invite(None)))
}

async fn accept_invite(
    State(state): State<AppState>,
    caller: Caller,
    door: session::Door,
    Body(req): Body<AcceptInvite>,
) -> ApiResult<Response> {
    let now = state.now();
    let hash = secrets::hash(&req.token);
    let invite = usable(state.store.invite_by_hash(&hash).await?, now)?;
    let mut violations = Vec::new();
    if let Err(e) = Passwords::check("password", &req.password) {
        violations.extend(e.violations);
    }
    let user = state
        .store
        .user_by_id(&invite.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("invite like that"))?;
    let display_name = req
        .display_name
        .as_deref()
        .map(|d| check_display_name("display_name", Some(d), &user.username))
        .transpose()
        .unwrap_or_else(|v| {
            violations.push(v);
            None
        });
    if !violations.is_empty() {
        return Err(ApiError::validation(violations).into());
    }
    if !user.is_active() {
        return Err(ApiError::forbidden("This account is disabled.")
            .hint("Ask an admin to enable it.")
            .into());
    }
    let password_hash = state.passwords.hash(&req.password).await?;

    let mut tx = state.store.begin().await?;
    // Accepting is single-use even if two requests race past the check above.
    if tx.accept_invite(&hash, now).await?.is_none() {
        drop(tx);
        return Err(usable(state.store.invite_by_hash(&hash).await?, now)
            .err()
            .unwrap_or_else(|| ApiError::conflict("This invite was already used.").into()));
    }
    tx.set_password_hash(&user.id, &password_hash, now).await?;
    let user = if display_name.is_some() {
        tx.update_user(
            &user.id,
            &UserChanges {
                display_name,
                ..Default::default()
            },
            now,
        )
        .await?
    } else {
        user
    };
    // A password reset ends every session that the old password opened.
    tx.delete_user_sessions(&user.id, None).await?;
    tx.commit().await?;

    let cookies = session::start(&state, &user, &caller, door).await?;
    state
        .audit(
            &caller.actor().as_user(&user.username),
            "auth.invite_accept",
            Some(&user.username),
            AuditOutcome::Ok,
            format!(
                "{} accepted an invite from {} and set a password.",
                user.username, invite.created_by
            ),
        )
        .await;
    state
        .hub
        .changed("users", Some(&user.id), Some(&user.username));
    let me = me_of(&state, &user, None).await?;
    Ok(with_cookies(cookies, Json(me)))
}

fn check_client_name(name: &str) -> Result<String, Violation> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(Violation::new(
            "client_name",
            "invalid_client_name",
            "Name the client in 1 to 64 characters, like the machine's hostname.",
        ));
    }
    Ok(name.to_string())
}

async fn device_start(
    State(state): State<AppState>,
    caller: Caller,
    Body(req): Body<DeviceStart>,
) -> ApiResult<Json<DeviceCode>> {
    let now = state.now();
    if let Some(wait) = state.limiter.hit(
        "device",
        caller.ip.as_deref().unwrap_or("-"),
        30,
        Duration::minutes(10),
        now,
    ) {
        return Err(AppError::rate_limited(
            "Too many sign-in requests from this address.",
            wait,
        ));
    }
    let client_name = check_client_name(&req.client_name)
        .map_err(|v| AppError::from(ApiError::validation(vec![v])))?;
    let scopes = normalize_scopes(req.scopes);
    let device_code = secrets::opaque();
    let expires_at = now + DEVICE_TTL;
    let mut user_code = String::new();
    // Eight letters from twenty is 2.5e10 codes; a clash is rare, so a few draws always suffice.
    for attempt in 0..5 {
        user_code = secrets::user_code();
        let stored = state
            .store
            .insert_device_code(&NewDeviceCode {
                hash: secrets::hash(&device_code),
                user_code: user_code.clone(),
                client_name: client_name.clone(),
                scopes: scopes.clone(),
                created_at: now,
                expires_at,
            })
            .await;
        match stored {
            Ok(()) => break,
            Err(e) if e.conflict_field() == Some("user_code") && attempt < 4 => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let shown = secrets::display_user_code(&user_code);
    Ok(Json(DeviceCode {
        device_code,
        verification_url: state.config.link(&format!("/device?code={shown}")),
        user_code: shown,
        expires_in: DEVICE_TTL.num_seconds() as u64,
        interval: DEVICE_INTERVAL.num_seconds() as u64,
    }))
}

async fn device_poll(
    State(state): State<AppState>,
    caller: Caller,
    Body(req): Body<DevicePoll>,
) -> ApiResult<Json<DeviceGrant>> {
    let now = state.now();
    let hash = secrets::hash(&req.device_code);
    let Some(device) = state.store.device_by_hash(&hash).await? else {
        return Err(ApiError::not_found("device code like that")
            .hint("Start signing in again.")
            .into());
    };
    if let Some(last) = device.polled_at
        && now - last < DEVICE_INTERVAL
    {
        let wait = (DEVICE_INTERVAL - (now - last)).num_seconds().max(1) as u64;
        return Err(AppError::rate_limited(
            format!(
                "Poll no faster than every {} seconds.",
                DEVICE_INTERVAL.num_seconds()
            ),
            wait,
        ));
    }
    state.store.mark_device_polled(&hash, now).await?;
    if device.is_expired(now) {
        return Ok(Json(DeviceGrant::Expired));
    }
    match device.status {
        DeviceStatus::Pending => Ok(Json(DeviceGrant::Pending)),
        DeviceStatus::Denied => Ok(Json(DeviceGrant::Denied)),
        DeviceStatus::Used => Ok(Json(DeviceGrant::Expired)),
        DeviceStatus::Approved => collect(&state, &caller, &device).await,
    }
}

/// Mints the token of an approved request. Marking the request used and creating the token are
/// one transaction, so the token is handed out once.
async fn collect(
    state: &AppState,
    caller: &Caller,
    device: &DeviceRow,
) -> ApiResult<Json<DeviceGrant>> {
    let now = state.now();
    let Some(user_id) = device.user_id.as_deref() else {
        return Ok(Json(DeviceGrant::Denied));
    };
    let mut tx = state.store.begin().await?;
    if !tx.mark_device_used(&device.hash).await? {
        return Ok(Json(DeviceGrant::Expired));
    }
    let Some(user) = tx.user_by_id(user_id).await?.filter(UserRow::is_active) else {
        tx.commit().await?;
        return Ok(Json(DeviceGrant::Denied));
    };
    let token = mint(
        &mut tx,
        &user,
        &device.client_name,
        device.scopes.clone(),
        None,
        now,
        true,
    )
    .await?;
    tx.commit().await?;
    state
        .audit(
            &caller.actor().as_user(&user.username),
            "token.create",
            Some(&token.token.id),
            AuditOutcome::Ok,
            format!(
                "{} signed in {} from the command line; it got the token \"{}\".",
                user.username, device.client_name, token.token.name
            ),
        )
        .await;
    Ok(Json(DeviceGrant::Approved {
        token,
        username: user.username,
    }))
}

/// A pending, unexpired request by its user code, or the reason there is none.
async fn pending(state: &AppState, user_code: &str) -> ApiResult<DeviceRow> {
    let code = secrets::normalize_user_code(user_code);
    let Some(device) = state.store.device_by_user_code(&code).await? else {
        return Err(ApiError::not_found("sign-in request with that code")
            .hint("Check the code the command line shows, or start again.")
            .into());
    };
    if device.is_expired(state.now()) {
        return Err(ApiError::conflict("This code has expired.")
            .hint("Start signing in again from the command line.")
            .into());
    }
    if device.status != DeviceStatus::Pending {
        return Err(ApiError::conflict("This code was already answered.").into());
    }
    Ok(device)
}

async fn device_request(
    State(state): State<AppState>,
    SessionOnly(_auth): SessionOnly,
    Path(user_code): Path<String>,
) -> ApiResult<Json<DeviceRequest>> {
    let device = pending(&state, &user_code).await?;
    Ok(Json(DeviceRequest {
        user_code: secrets::display_user_code(&device.user_code),
        client_name: device.client_name,
        scopes: device.scopes,
        expires_at: device.expires_at,
    }))
}

async fn device_decide(
    State(state): State<AppState>,
    SessionOnly(auth): SessionOnly,
    Body(req): Body<DeviceDecision>,
) -> ApiResult<StatusCode> {
    let device = pending(&state, &req.user_code).await?;
    if req.approve && device.scopes.contains(&Scope::Admin) && !auth.user.is_admin() {
        state
            .audit(
                &auth.actor(),
                "auth.device_approve",
                Some(&device.client_name),
                AuditOutcome::Denied,
                format!(
                    "{} could not approve a sign-in asking for the admin scope.",
                    auth.username()
                ),
            )
            .await;
        return Err(ApiError::forbidden(
            "This sign-in asks for the admin scope, which only admins can grant.",
        )
        .hint("Deny it, and sign in again without the admin scope.")
        .into());
    }
    let decided = state
        .store
        .decide_device_code(&device.user_code, &auth.user.id, req.approve, state.now())
        .await?;
    if decided.is_none() {
        return Err(ApiError::conflict("This code was already answered or has expired.").into());
    }
    let (action, verb) = if req.approve {
        ("auth.device_approve", "approved")
    } else {
        ("auth.device_deny", "denied")
    };
    state
        .audit(
            &auth.actor(),
            action,
            Some(&device.client_name),
            AuditOutcome::Ok,
            format!(
                "{} {verb} the command-line sign-in of {}.",
                auth.username(),
                device.client_name
            ),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}
