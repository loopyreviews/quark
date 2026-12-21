//! Profile pictures: who may set, remove and read them, what is accepted, how they are served,
//! and that every place that names a person carries the picture.

use hyper::Method;
use quark_model::AVATAR_MAX_BYTES;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{Server, Session};

/// The first bytes of each kind, then filler: the server reads the kind and never decodes.
fn png(fill: u8) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend(std::iter::repeat_n(fill, 64));
    b
}

fn jpeg(fill: u8) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F'];
    b.extend(std::iter::repeat_n(fill, 64));
    b
}

fn webp(fill: u8) -> Vec<u8> {
    let mut b = b"RIFF\x48\0\0\0WEBPVP8 ".to_vec();
    b.extend(std::iter::repeat_n(fill, 64));
    b
}

async fn put(s: &Server, who: &Session, username: &str, body: &[u8], claimed: &str) -> crate::Resp {
    s.req(Method::PUT, &format!("/api/v1/users/{username}/avatar"))
        .session(who)
        .raw(body, claimed)
        .send()
        .await
}

async fn del(s: &Server, who: &Session, username: &str) -> crate::Resp {
    s.req(Method::DELETE, &format!("/api/v1/users/{username}/avatar"))
        .session(who)
        .send()
        .await
}

fn url_of(v: &serde_json::Value) -> String {
    v["avatar_url"].as_str().expect("an avatar_url").to_string()
}

#[tokio::test]
async fn each_kind_is_accepted_by_its_first_bytes_and_served_as_itself() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let me = s.get("/api/v1/auth/me").session(&ada).send().await.json();
    assert!(me["user"].get("avatar_url").is_none(), "no picture yet");

    for (bytes, kind) in [
        (png(1), "image/png"),
        (jpeg(2), "image/jpeg"),
        (webp(3), "image/webp"),
    ] {
        // What the client claims is ignored: the bytes decide.
        let r = put(&s, &ada, "ada", &bytes, "application/octet-stream").await;
        assert_eq!(r.status, 200, "{}", r.text());
        let url = url_of(&r.json());
        assert!(url.starts_with("/api/v1/users/ada/avatar?v="), "{url}");
        let r = s.get(&url).session(&ada).send().await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert_eq!(r.header("content-type"), Some(kind));
        assert_eq!(r.body.as_ref(), bytes.as_slice());
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(
            r.header("content-security-policy"),
            Some("default-src 'none'; sandbox")
        );
        assert_eq!(
            r.header("cache-control"),
            Some("private, max-age=31536000, immutable")
        );
        assert_eq!(
            r.header("cross-origin-resource-policy"),
            Some("same-origin")
        );
    }
    let entry = s.last_audit("user.avatar_set").await;
    assert_eq!(entry.target.as_deref(), Some("ada"));
    assert_eq!(entry.summary, "ada changed their picture.");
    // The entry carries the actor's picture too.
    assert!(entry.actor_avatar_url.is_some());
}

#[tokio::test]
async fn anything_else_is_refused_whatever_it_claims() {
    let s = Server::start().await;
    let ada = s.setup().await;
    for (bytes, claimed) in [
        (&b"GIF89a\x01\0\x01\0"[..], "image/gif"),
        (
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>1</script></svg>",
            "image/png",
        ),
        (b"<html><body>hello</body></html>", "image/jpeg"),
        (b"RIFF\x10\0\0\0AVI LIST", "image/webp"),
        (b"\x89PNG", "image/png"),
    ] {
        let r = put(&s, &ada, "ada", bytes, claimed).await;
        assert_eq!(r.status, 415, "{claimed}: {}", r.text());
        assert_eq!(r.code(), "invalid_request");
        assert!(r.message().contains("PNG, JPEG or WebP"), "{}", r.message());
    }
    let r = put(&s, &ada, "ada", b"", "image/png").await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(r.code(), "invalid_request");

    let me = s.get("/api/v1/auth/me").session(&ada).send().await.json();
    assert!(me["user"].get("avatar_url").is_none(), "nothing was stored");
    let r = s.get("/api/v1/users/ada/avatar").session(&ada).send().await;
    assert_eq!(r.status, 404);
    assert_eq!(r.code(), "not_found");
}

#[tokio::test]
async fn the_size_limit_holds_before_the_body_is_read() {
    let s = Server::start().await;
    let ada = s.setup().await;

    // Exactly the limit is fine.
    let mut fits = png(0);
    fits.resize(AVATAR_MAX_BYTES, 7);
    let r = put(&s, &ada, "ada", &fits, "image/png").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let kept = url_of(&r.json());

    // One byte more is refused, and the sender hears why.
    let mut over = png(0);
    over.resize(AVATAR_MAX_BYTES + 1, 7);
    let r = put(&s, &ada, "ada", &over, "image/png").await;
    assert_eq!(r.status, 413, "{}", r.text());
    assert!(r.message().contains("512 KiB"), "{}", r.message());

    // Far more, too: refused by its declared length.
    let mut huge = png(0);
    huge.resize(6 * 1024 * 1024, 7);
    let r = put(&s, &ada, "ada", &huge, "image/png").await;
    assert_eq!(r.status, 413, "{}", r.text());

    // A chunked upload declares no length: it is cut off once it passes the limit.
    let status = chunked_put(&s, &ada, AVATAR_MAX_BYTES + 64 * 1024).await;
    assert_eq!(status, 413);

    let me = s.get("/api/v1/auth/me").session(&ada).send().await.json();
    assert_eq!(
        url_of(&me["user"]),
        kept,
        "the refused uploads changed nothing"
    );
}

/// Sends a PNG of `len` bytes with `Transfer-Encoding: chunked` and returns the status.
async fn chunked_put(s: &Server, who: &Session, len: usize) -> u16 {
    let mut conn = tokio::net::TcpStream::connect(s.addr).await.unwrap();
    let head = format!(
        "PUT /api/v1/users/ada/avatar HTTP/1.1\r\nhost: localhost\r\n\
         cookie: quark_session={}; quark_csrf={}\r\nx-quark-csrf: {}\r\n\
         content-type: image/png\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n",
        who.cookie, who.csrf, who.csrf
    );
    conn.write_all(head.as_bytes()).await.unwrap();
    let mut body = png(0);
    body.resize(len, 7);
    for chunk in body.chunks(16 * 1024) {
        let frame = [format!("{:x}\r\n", chunk.len()).as_bytes(), chunk, b"\r\n"].concat();
        // The server may answer and stop reading before everything is sent.
        if conn.write_all(&frame).await.is_err() {
            break;
        }
    }
    let _ = conn.write_all(b"0\r\n\r\n").await;
    let mut answer = Vec::new();
    let _ = conn.read_to_end(&mut answer).await;
    let text = String::from_utf8_lossy(&answer);
    text.split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {text:?}"))
}

#[tokio::test]
async fn a_new_upload_is_a_new_url_and_old_urls_are_never_kept() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let first = url_of(&put(&s, &ada, "ada", &png(1), "image/png").await.json());
    let again = url_of(&put(&s, &ada, "ada", &png(1), "image/png").await.json());
    assert_eq!(first, again, "the same bytes keep their URL");
    let second = url_of(&put(&s, &ada, "ada", &png(2), "image/png").await.json());
    assert_ne!(first, second, "new bytes, new version");

    // The old URL answers with the current picture, but no browser may keep it under that URL.
    let r = s.get(&first).session(&ada).send().await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body.as_ref(), png(2).as_slice());
    assert_eq!(r.header("cache-control"), Some("private, no-cache"));
    // So does the bare URL, for scripts.
    let r = s.get("/api/v1/users/ada/avatar").session(&ada).send().await;
    assert_eq!(r.header("cache-control"), Some("private, no-cache"));
    let etag = r.header("etag").unwrap().to_string();
    assert_eq!(etag, format!("\"{}\"", second.rsplit('=').next().unwrap()));
    // A browser that has it hears that it has not changed.
    let r = s
        .get("/api/v1/users/ada/avatar")
        .session(&ada)
        .header("if-none-match", &etag)
        .send()
        .await;
    assert_eq!(r.status, 304);
    assert!(r.body.is_empty());
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
}

#[tokio::test]
async fn people_change_their_own_and_admins_anyones() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;

    // grace sets hers; linus cannot touch it, and the refusal is recorded.
    let r = put(&s, &grace, "grace", &jpeg(5), "image/jpeg").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = put(&s, &linus, "grace", &png(6), "image/png").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert_eq!(r.code(), "forbidden");
    let r = del(&s, &linus, "grace").await;
    assert_eq!(r.status, 403, "{}", r.text());
    let denied = s.last_audit("access.denied").await;
    assert_eq!(denied.actor, "linus");
    assert_eq!(
        denied.target.as_deref(),
        Some("DELETE /api/v1/users/{username}/avatar")
    );

    // Everyone signed in sees it.
    let r = s
        .get("/api/v1/users/grace/avatar")
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body.as_ref(), jpeg(5).as_slice());

    // An admin removes it.
    let r = del(&s, &ada, "grace").await;
    assert_eq!(r.status, 204, "{}", r.text());
    let entry = s.last_audit("user.avatar_delete").await;
    assert_eq!(entry.actor, "ada");
    assert_eq!(entry.target.as_deref(), Some("grace"));
    assert_eq!(entry.summary, "ada removed grace's picture.");
    let r = s
        .get("/api/v1/users/grace/avatar")
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.status, 404);
    let g = s
        .get("/api/v1/users/grace")
        .session(&ada)
        .send()
        .await
        .json();
    assert!(g.get("avatar_url").is_none());
    // Removing what is not there is fine and records nothing.
    let before = s.audit_log().await.len();
    assert_eq!(del(&s, &grace, "grace").await.status, 204);
    assert_eq!(s.audit_log().await.len(), before);

    // And sets one for someone.
    let r = put(&s, &ada, "linus", &webp(9), "image/webp").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["username"], "linus");
    assert_eq!(
        s.last_audit("user.avatar_set").await.summary,
        "ada changed linus's picture."
    );

    // Nobody can set a picture for someone who does not exist.
    assert_eq!(
        put(&s, &ada, "nobody", &png(1), "image/png").await.status,
        404
    );
    assert_eq!(
        s.get("/api/v1/users/nobody/avatar")
            .session(&ada)
            .send()
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn a_picture_goes_with_its_user() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    assert_eq!(
        put(&s, &grace, "grace", &png(4), "image/png").await.status,
        200
    );
    let r = s
        .req(Method::DELETE, "/api/v1/users/grace")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert!(s.state.store.avatar_versions().await.unwrap().is_empty());
    let r = s
        .get("/api/v1/users/grace/avatar")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404);
    // A new grace starts without one.
    let grace = s.user(&ada, "grace", "member").await;
    let me = s.get("/api/v1/auth/me").session(&grace).send().await.json();
    assert!(me["user"].get("avatar_url").is_none());
}

#[tokio::test]
async fn tokens_need_read_to_see_and_write_to_change() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    assert_eq!(
        put(&s, &grace, "grace", &png(1), "image/png").await.status,
        200
    );

    let read = s.token(&grace, "read", &["read"]).await;
    let write = s.token(&grace, "write", &["read", "write"]).await;
    let registry = s.token(&grace, "registry", &["registry"]).await;
    let ada_plain = s.token(&ada, "plain", &["read", "write"]).await;
    let ada_admin = s.token(&ada, "admin", &["read", "write", "admin"]).await;

    let get = |t: &str| s.get("/api/v1/users/grace/avatar").bearer(t).send();
    assert_eq!(get(&read).await.status, 200);
    assert_eq!(get(&ada_plain).await.status, 200);
    let r = get(&registry).await;
    assert_eq!(r.status, 403, "{}", r.text());

    let put_with = |t: &str, user: &str| {
        s.req(Method::PUT, &format!("/api/v1/users/{user}/avatar"))
            .bearer(t)
            .raw(&png(2), "image/png")
            .send()
    };
    let r = put_with(&read, "grace").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(r.message().contains("write scope"), "{}", r.message());
    assert_eq!(put_with(&write, "grace").await.status, 200);
    let del_with = |t: &str| {
        s.req(Method::DELETE, "/api/v1/users/grace/avatar")
            .bearer(t)
            .send()
    };
    // An admin's token without the admin scope is a person's token: not for someone else's.
    assert_eq!(del_with(&ada_plain).await.status, 403);
    assert_eq!(del_with(&ada_admin).await.status, 204);
    // Over a session, the CSRF header is needed as for every write.
    let r = s
        .req(Method::PUT, "/api/v1/users/grace/avatar")
        .cookie_only(&grace)
        .raw(&png(3), "image/png")
        .send()
        .await;
    assert_eq!(r.status, 403, "{}", r.text());
    // And no one signed out sees anything.
    let r = s.get("/api/v1/users/grace/avatar").send().await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn every_place_that_names_a_person_carries_the_picture() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let url = url_of(&put(&s, &grace, "grace", &png(8), "image/png").await.json());

    let me = s.get("/api/v1/auth/me").session(&grace).send().await.json();
    assert_eq!(url_of(&me["user"]), url);
    let dir = s.get("/api/v1/directory").session(&ada).send().await.json();
    let g = dir
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "grace")
        .unwrap();
    assert_eq!(url_of(g), url);
    let a = dir
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "ada")
        .unwrap();
    assert!(a.get("avatar_url").is_none(), "absent when there is none");
    let users = s.get("/api/v1/users").session(&ada).send().await.json();
    let g = users["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "grace")
        .unwrap();
    assert_eq!(url_of(g), url);

    // Work carries its owner's.
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(json!({"name": "train", "image": "registry.example.com/team/train:1", "resources": {"cpu": 1, "memory": "1Gi"}}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json()["owner_avatar_url"], url.as_str());
    let jobs = s
        .get("/api/v1/jobs?all=true")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(jobs["items"][0]["owner_avatar_url"], url.as_str());
    let queue = s.get("/api/v1/queue").session(&ada).send().await.json();
    let mut owners: Vec<_> = queue["running"].as_array().unwrap().iter().collect();
    owners.extend(
        queue["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| &e["job"]),
    );
    assert!(!owners.is_empty(), "{queue}");
    assert!(
        owners.iter().all(|j| j["owner_avatar_url"] == url.as_str()),
        "{queue}"
    );

    let r = s
        .post("/api/v1/services")
        .session(&grace)
        .json(json!({"name": "demo", "image": "registry.example.com/team/web:1", "port": 8080, "resources": {"cpu": "500m", "memory": "512Mi"}}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json()["owner_avatar_url"], url.as_str());

    // Usage and the audit log, for admins.
    let usage = s
        .get("/api/v1/usage/users")
        .session(&ada)
        .send()
        .await
        .json();
    let g = usage
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "grace")
        .unwrap();
    assert_eq!(url_of(g), url);
    let audit = s
        .get("/api/v1/audit?actor=grace")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(
        audit["items"][0]["actor_avatar_url"],
        url.as_str(),
        "{audit}"
    );
}
