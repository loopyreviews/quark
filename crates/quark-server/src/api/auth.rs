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
    AcceptInvite, ApiError, AuditOutcome, ChangeEmail, ChangePassword, ConfirmEmail,
    ConfirmedEmail, DeviceCode, DeviceDecision, DeviceGrant, DevicePoll, DeviceRequest,
    EmailChange, ErrorCode, ForgotPassword, IdKind, Invite, InviteKind, Login, Me, PendingEmail,
    Role, Scope, Setup, Token, Violation, new_id,
};
use quark_store::{
    DeviceRow, DeviceStatus, InviteRow, NewDeviceCode, NewEmailChange, NewUser, UserChanges,
    UserRow,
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
/// How long a reset link someone asked for by email works.
pub const RESET_TTL: Duration = Duration::hours(1);
/// How long the link that confirms a new address works.
pub const EMAIL_CHANGE_TTL: Duration = Duration::minutes(30);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/setup", post(do_setup))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
        .route("/auth/password/forgot", post(forgot_password))
        .route(
            "/auth/email",
            post(change_email).delete(cancel_email_change),
        )
        .route("/auth/email/confirm", post(confirm_email))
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
    let pending_email = state
        .store
        .email_change_of_user(&user.id, state.now())
        .await?
        .map(|c| PendingEmail {
            email: c.new_email,
            expires_at: c.expires_at,
        });
    Ok(Me {
        user: view,
        usage,
        token,
        pending_email,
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
            // The first admin gives their own address with the setup token in hand.
            email_confirmed: true,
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
    // A password reset ends every session that the old password opened, and any change of
    // address that was waiting.
    tx.delete_user_sessions(&user.id, None).await?;
    if invite.kind == InviteKind::Reset {
        tx.cancel_email_change(&user.id).await?;
    }
    tx.commit().await?;
    if invite.kind == InviteKind::Reset
        && state.mail.is_on()
        && let Some(to) = &user.email
    {
        let letter =
            quark_mail::password_changed_letter(&crate::mail::site(&state), &user.username);
        crate::mail::send_later(&state, to.clone(), letter, "password changed");
    }

    let cookies = session::start(&state, &user, &caller, door).await?;
    state
        .audit(
            &caller.actor().as_user(&user.username),
            "auth.invite_accept",
            Some(&user.username),
            AuditOutcome::Ok,
            match invite.kind {
                InviteKind::Invite => format!(
                    "{} accepted an invite from {} and set a password.",
                    user.username, invite.created_by
                ),
                InviteKind::Reset => format!(
                    "{} chose a new password with a reset link from {}, ending their other sessions.",
                    user.username, invite.created_by
                ),
            },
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

fn email_off() -> AppError {
    ApiError::not_configured("This server does not send email.")
        .hint("Ask an admin for a link to choose a new password.")
        .into()
}

/// `POST /auth/password/forgot`: mails a reset link when the account can have one. The answer
/// is the same, and as quick, whatever the account: the work happens after it, in the
/// background. Limited per client address and per login as typed.
async fn forgot_password(
    State(state): State<AppState>,
    caller: Caller,
    Body(req): Body<ForgotPassword>,
) -> ApiResult<StatusCode> {
    let now = state.now();
    let login = req.login.trim().to_string();
    if login.is_empty() || login.chars().count() > 254 || login.chars().any(char::is_control) {
        return Err(crate::api::invalid_field(
            "login",
            "invalid_login",
            "Enter your username or email address.",
        ));
    }
    if !state.mail.is_on() {
        return Err(email_off());
    }
    let ip = caller.ip.as_deref().unwrap_or("-");
    if let Some(wait) = state
        .limiter
        .hit("forgot-ip", ip, 10, Duration::minutes(15), now)
    {
        return Err(AppError::rate_limited(
            "Too many reset requests from this address.",
            wait,
        ));
    }
    if let Some(wait) = state.limiter.hit(
        "forgot-login",
        &login.to_lowercase(),
        3,
        Duration::hours(1),
        now,
    ) {
        return Err(AppError::rate_limited(
            "Too many reset requests for this account.",
            wait,
        ));
    }
    let st = state.clone();
    tokio::spawn(async move {
        if let Err(e) = reset_by_email(&st, &caller, &login).await {
            tracing::warn!(error = %e.api().message, "a password reset request failed");
        }
    });
    Ok(StatusCode::ACCEPTED)
}

/// Why a reset link is not mailed to `user`, or `None` when it may be.
fn no_reset_because(state: &AppState, user: &UserRow) -> Option<&'static str> {
    if !user.is_active() {
        Some("the account is disabled")
    } else if user.password_hash.is_none() {
        Some("the account has no password yet, so an admin's invite sets the first one")
    } else if user.email.is_none() {
        Some("the account has no email address")
    } else if !user.email_confirmed {
        Some("its email address is not confirmed")
    } else if state
        .limiter
        .hit(
            "forgot-account",
            &user.id,
            3,
            Duration::hours(1),
            state.now(),
        )
        .is_some()
    {
        Some("three were sent in the last hour")
    } else {
        None
    }
}

async fn reset_by_email(state: &AppState, caller: &Caller, login: &str) -> ApiResult<()> {
    let actor = caller.actor();
    let Some(user) = state.store.user_by_login(login).await? else {
        state
            .audit(
                &actor,
                "auth.password_reset",
                None,
                AuditOutcome::Denied,
                "A password reset was asked for an account that does not exist; nothing was sent.",
            )
            .await;
        return Ok(());
    };
    if let Some(why) = no_reset_because(state, &user) {
        state
            .audit(
                &actor,
                "auth.password_reset",
                Some(&user.username),
                AuditOutcome::Denied,
                format!(
                    "A password reset for {} was not sent: {why}.",
                    user.username
                ),
            )
            .await;
        return Ok(());
    }
    let mut tx = state.store.begin().await?;
    let (_, link) =
        crate::api::users::new_invite(state, &mut tx, &user, &user.username, RESET_TTL).await?;
    tx.commit().await?;
    let letter = quark_mail::reset_letter(
        &crate::mail::site(state),
        &user.username,
        &link,
        RESET_TTL.num_minutes() as u64,
    );
    let to = user.email.clone().unwrap_or_default();
    let sent = crate::mail::send(state, &to, &letter, "password reset").await;
    let (outcome, summary) = match sent {
        Ok(()) => (
            AuditOutcome::Ok,
            format!("A password reset link was emailed to {}.", user.username),
        ),
        Err(_) => (
            AuditOutcome::Error,
            format!("A password reset link for {} did not send.", user.username),
        ),
    };
    state
        .audit(
            &actor,
            "auth.password_reset",
            Some(&user.username),
            outcome,
            summary,
        )
        .await;
    Ok(())
}

/// `POST /auth/email`: changes one's own address. Needs a browser session and the password, so
/// a stolen session or token cannot point the account's mail elsewhere. With email on, the new
/// address takes effect only when the link mailed to it is opened; with email off, at once, and
/// unconfirmed.
async fn change_email(
    State(state): State<AppState>,
    SessionOnly(auth): SessionOnly,
    Body(req): Body<ChangeEmail>,
) -> ApiResult<Response> {
    let now = state.now();
    let ip = auth.caller.ip.clone();
    if let Some(wait) = state
        .limiter
        .login_wait(ip.as_deref(), auth.username(), now)
    {
        return Err(too_many(wait));
    }
    let new = match check_email("email", Some(&req.email)) {
        Ok(Some(e)) => e,
        Ok(None) => {
            return Err(crate::api::invalid_field(
                "email",
                "required",
                "Enter an email address.",
            ));
        }
        Err(v) => return Err(ApiError::validation(vec![v]).into()),
    };
    if !state
        .passwords
        .verify(&req.password, auth.user.password_hash.as_deref())
        .await
    {
        state
            .limiter
            .login_failed(ip.as_deref(), auth.username(), now);
        state
            .audit(
                &auth.actor(),
                "auth.email",
                Some(auth.username()),
                AuditOutcome::Denied,
                format!(
                    "{} tried to change their email address with a wrong password.",
                    auth.username()
                ),
            )
            .await;
        return Err(crate::api::invalid_field(
            "password",
            "wrong_password",
            "The password is not right.",
        ));
    }
    state.limiter.login_succeeded(auth.username());
    // Before the answer can say whether someone else has the address, so that asking again and
    // again does not list who is here.
    if let Some(wait) = state
        .limiter
        .hit("email-change", &auth.user.id, 5, Duration::hours(1), now)
    {
        return Err(AppError::rate_limited(
            "Too many changes of address in the last hour.",
            wait,
        ));
    }
    let current = auth.user.email.as_deref();
    let same = current.is_some_and(|c| c.eq_ignore_ascii_case(&new));
    if same && (auth.user.email_confirmed || !state.mail.is_on()) {
        return Err(ApiError::conflict("That is already your email address.").into());
    }
    if !same
        && let Some(other) = state.store.user_by_login(&new).await?
        && other.id != auth.user.id
    {
        return Err(ApiError::conflict("Another user already has that email address.").into());
    }

    if !state.mail.is_on() {
        let changes = UserChanges {
            email: Some(Some(new.clone())),
            ..Default::default()
        };
        match state.store.update_user(&auth.user.id, &changes, now).await {
            Ok(_) => {}
            Err(e) if e.conflict_field() == Some("email") => {
                return Err(
                    ApiError::conflict("Another user already has that email address.").into(),
                );
            }
            Err(e) => return Err(e.into()),
        }
        state
            .audit(
                &auth.actor(),
                "auth.email",
                Some(auth.username()),
                AuditOutcome::Ok,
                format!("{} changed their email address.", auth.username()),
            )
            .await;
        state
            .hub
            .changed("users", Some(&auth.user.id), Some(auth.username()));
        return Ok(Json(EmailChange::Changed { email: new }).into_response());
    }

    let token = secrets::opaque();
    let expires_at = now + EMAIL_CHANGE_TTL;
    state
        .store
        .replace_email_change(&NewEmailChange {
            user_id: auth.user.id.clone(),
            hash: secrets::hash(&token),
            new_email: new.clone(),
            created_at: now,
            expires_at,
        })
        .await?;
    let link = state.config.link(&format!("/confirm-email/{token}"));
    let letter = quark_mail::email_confirm_letter(
        &crate::mail::site(&state),
        auth.username(),
        &new,
        &link,
        EMAIL_CHANGE_TTL.num_minutes() as u64,
    );
    if crate::mail::send(&state, &new, &letter, "email confirmation")
        .await
        .is_err()
    {
        state.store.cancel_email_change(&auth.user.id).await?;
        state
            .audit(
                &auth.actor(),
                "auth.email",
                Some(auth.username()),
                AuditOutcome::Error,
                format!(
                    "{} asked to change their email address; the confirmation did not send.",
                    auth.username()
                ),
            )
            .await;
        return Err(
            ApiError::unavailable("The confirmation email did not send.")
                .hint("Try again later, or ask an admin to check the email settings.")
                .into(),
        );
    }
    state
        .audit(
            &auth.actor(),
            "auth.email",
            Some(auth.username()),
            AuditOutcome::Ok,
            format!(
                "{} asked to change their email address; a link went to the new one.",
                auth.username()
            ),
        )
        .await;
    state
        .hub
        .changed("users", Some(&auth.user.id), Some(auth.username()));
    Ok((
        StatusCode::ACCEPTED,
        Json(EmailChange::Pending {
            email: new,
            expires_at,
        }),
    )
        .into_response())
}

/// `DELETE /auth/email`: drops one's waiting change of address.
async fn cancel_email_change(
    State(state): State<AppState>,
    SessionOnly(auth): SessionOnly,
) -> ApiResult<StatusCode> {
    if state.store.cancel_email_change(&auth.user.id).await? {
        state
            .audit(
                &auth.actor(),
                "auth.email",
                Some(auth.username()),
                AuditOutcome::Ok,
                format!(
                    "{} cancelled the change of their email address.",
                    auth.username()
                ),
            )
            .await;
        state
            .hub
            .changed("users", Some(&auth.user.id), Some(auth.username()));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn link_used() -> AppError {
    ApiError::conflict("This link has expired or was already used.")
        .hint("Ask for a new one from your account page.")
        .into()
}

/// `POST /auth/email/confirm`: the link mailed to a new address. No session is needed: the
/// token proves the address is theirs. The old address is told.
async fn confirm_email(
    State(state): State<AppState>,
    caller: Caller,
    Body(req): Body<ConfirmEmail>,
) -> ApiResult<Json<ConfirmedEmail>> {
    let now = state.now();
    if let Some(wait) = state.limiter.hit(
        "email-confirm",
        caller.ip.as_deref().unwrap_or("-"),
        30,
        Duration::minutes(10),
        now,
    ) {
        return Err(AppError::rate_limited("Too many confirmations.", wait));
    }
    let mut tx = state.store.begin().await?;
    let Some(change) = tx
        .take_email_change(&secrets::hash(&req.token), now)
        .await?
    else {
        return Err(link_used());
    };
    let Some(user) = tx
        .user_by_id(&change.user_id)
        .await?
        .filter(UserRow::is_active)
    else {
        return Err(link_used());
    };
    let changes = UserChanges {
        email: Some(Some(change.new_email.clone())),
        email_confirmed: Some(true),
        ..Default::default()
    };
    let updated = match tx.update_user(&user.id, &changes, now).await {
        Ok(u) => u,
        Err(e) if e.conflict_field() == Some("email") => {
            return Err(ApiError::conflict(
                "Another user has taken that email address since the link was sent.",
            )
            .into());
        }
        Err(e) => return Err(e.into()),
    };
    tx.commit().await?;
    let moved = !user
        .email
        .as_deref()
        .is_some_and(|old| old.eq_ignore_ascii_case(&change.new_email));
    state
        .audit(
            &caller.actor().as_user(&user.username),
            "auth.email_confirm",
            Some(&user.username),
            AuditOutcome::Ok,
            if moved {
                format!("{} confirmed a new email address.", user.username)
            } else {
                format!("{} confirmed their email address.", user.username)
            },
        )
        .await;
    if moved && let Some(old) = &user.email {
        let letter = quark_mail::email_changed_letter(
            &crate::mail::site(&state),
            &user.username,
            &change.new_email,
        );
        crate::mail::send_later(&state, old.clone(), letter, "email changed");
    }
    state
        .hub
        .changed("users", Some(&user.id), Some(&user.username));
    Ok(Json(ConfirmedEmail {
        username: updated.username,
        email: change.new_email,
    }))
}
