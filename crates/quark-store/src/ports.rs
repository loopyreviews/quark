//! Port mode: the port of the range each private route holds. A route keeps its port for its
//! whole life and the port is free again when the route goes (the row cascades with it). Ports
//! are given in turn, so a freed one is the last to be given again.

use chrono::{DateTime, Utc};
use sqlx::sqlite::SqliteConnection;

use crate::Result;
use crate::macros::{reads, writes};
use crate::ms;

/// Every held port with the hostname of the route holding it, by port.
async fn all(c: &mut SqliteConnection) -> Result<Vec<(u16, String)>> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT port, hostname FROM gateway_ports ORDER BY port")
            .fetch_all(c)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(p, h)| u16::try_from(p).ok().map(|p| (p, h)))
        .collect())
}

/// Gives every private route without a port the next free port of `low..=high`, oldest route
/// first, after freeing ports outside the range (it may have changed since they were given).
/// Ports are given in turn, starting after the one given last and going round, so a port that
/// was just freed is reused only once every other free port has been. Returns the hostnames left
/// without a port because the range is full.
async fn assign(
    c: &mut SqliteConnection,
    low: u16,
    high: u16,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    sqlx::query("DELETE FROM gateway_ports WHERE port < ?1 OR port > ?2")
        .bind(i64::from(low))
        .bind(i64::from(high))
        .execute(&mut *c)
        .await?;
    let waiting: Vec<(String,)> = sqlx::query_as(
        "SELECT hostname FROM routes WHERE public = 0 \
         AND hostname NOT IN (SELECT hostname FROM gateway_ports) \
         ORDER BY created_at, hostname",
    )
    .fetch_all(&mut *c)
    .await?;
    if waiting.is_empty() {
        return Ok(Vec::new());
    }
    let held: std::collections::HashSet<u16> =
        all(&mut *c).await?.into_iter().map(|(p, _)| p).collect();
    let mut free = order(c, low, high)
        .await?
        .into_iter()
        .filter(|p| !held.contains(p));
    let mut left = Vec::new();
    let mut given = None;
    for (hostname,) in waiting {
        match free.next() {
            Some(port) => {
                sqlx::query(
                    "INSERT INTO gateway_ports (port, hostname, created_at) VALUES (?1, ?2, ?3)",
                )
                .bind(i64::from(port))
                .bind(&hostname)
                .bind(ms(now))
                .execute(&mut *c)
                .await?;
                given = Some(port);
            }
            None => left.push(hostname),
        }
    }
    if let Some(port) = given {
        sqlx::query(
            "INSERT INTO gateway_port_cursor (id, last) VALUES (1, ?1) \
             ON CONFLICT (id) DO UPDATE SET last = excluded.last",
        )
        .bind(i64::from(port))
        .execute(&mut *c)
        .await?;
    }
    Ok(left)
}

async fn order(c: &mut SqliteConnection, low: u16, high: u16) -> Result<Vec<u16>> {
    let last: Option<i64> = sqlx::query_scalar("SELECT last FROM gateway_port_cursor WHERE id = 1")
        .fetch_optional(&mut *c)
        .await?;
    // Where the turn is: after the port given last, or at the start when none was given yet,
    // the last one ended the range, or the range changed and left it outside.
    let start = match last.and_then(|l| u16::try_from(l).ok()) {
        Some(l) if (low..high).contains(&l) => l + 1,
        _ => low,
    };
    Ok((start..=high).chain(low..start).collect())
}

reads! {
    /// Port allocation order at the current cursor, including held ports.
    fn gateway_port_order(low: u16, high: u16) -> Vec<u16> = order;
    /// Every held port with the hostname of the route holding it, by port.
    fn gateway_ports() -> Vec<(u16, String)> = all;
}

writes! {
    /// Gives private routes without a port one from `low..=high`; returns those left without.
    fn assign_gateway_ports(low: u16, high: u16, now: DateTime<Utc>) -> Vec<String> = assign;
}

#[cfg(test)]
mod tests {
    use crate::RouteRow;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    fn route(host: &str, user_id: &str, public: bool, minute: i64) -> RouteRow {
        RouteRow {
            hostname: host.into(),
            kind: "service".into(),
            target_id: format!("s-{host}"),
            user_id: user_id.into(),
            public,
            integration_id: None,
            dns_record_id: None,
            created_at: at(minute),
        }
    }

    #[tokio::test]
    async fn ports_are_stable_reused_and_run_out() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        for (i, h) in ["a", "b", "c"].iter().enumerate() {
            s.insert_route(&route(h, &ada.id, false, i as i64))
                .await
                .unwrap();
        }
        s.insert_route(&route("public.example.com", &ada.id, true, 9))
            .await
            .unwrap();
        // Two ports for three private routes: the oldest two get them, the public one none.
        let left = s.assign_gateway_ports(31000, 31001, t0()).await.unwrap();
        assert_eq!(left, ["c"]);
        assert_eq!(
            s.gateway_ports().await.unwrap(),
            [(31000, "a".to_string()), (31001, "b".to_string())]
        );
        // Asking again changes nothing that holds a port.
        assert_eq!(
            s.assign_gateway_ports(31000, 31001, t0()).await.unwrap(),
            ["c"]
        );
        assert_eq!(s.gateway_ports().await.unwrap()[1], (31001, "b".into()));

        // A route that goes frees its port for the next one.
        s.delete_routes("s-a").await.unwrap();
        assert!(
            s.assign_gateway_ports(31000, 31001, t0())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            s.gateway_ports().await.unwrap(),
            [(31000, "c".to_string()), (31001, "b".to_string())]
        );

        // A new range frees what falls outside it and gives ports again.
        assert!(
            s.assign_gateway_ports(31001, 31010, t0())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            s.gateway_ports().await.unwrap(),
            [(31001, "b".to_string()), (31002, "c".to_string())]
        );
    }

    #[tokio::test]
    async fn a_freed_port_is_the_last_to_be_given_again() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        let add = |host: &'static str, minute: i64| {
            let (s, id) = (&s, ada.id.clone());
            async move {
                s.insert_route(&route(host, &id, false, minute))
                    .await
                    .unwrap();
                assert!(
                    s.assign_gateway_ports(31000, 31003, t0())
                        .await
                        .unwrap()
                        .is_empty()
                );
                s.gateway_ports()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|(_, h)| h == host)
                    .unwrap()
                    .0
            }
        };
        assert_eq!(add("a", 0).await, 31000);
        assert_eq!(add("b", 1).await, 31001);
        // a goes. Its port is free, and the next route does not get it: someone may still have
        // a's address open.
        s.delete_routes("s-a").await.unwrap();
        assert_eq!(add("c", 2).await, 31002);
        assert_eq!(add("d", 3).await, 31003);
        // Only when the range has gone round is it given again.
        assert_eq!(add("e", 4).await, 31000);
        // Round again, past the ports that are held.
        s.delete_routes("s-c").await.unwrap();
        s.delete_routes("s-b").await.unwrap();
        assert_eq!(add("f", 5).await, 31001);
        assert_eq!(add("g", 6).await, 31002);
    }
}
