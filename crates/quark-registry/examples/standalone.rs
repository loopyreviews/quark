//! Local interoperability harness. Set QUARK_USERS to comma-separated
//! username:token pairs. The first user administers the catalog.
use async_trait::async_trait;
use clap::Parser;
use quark_registry::{Authenticator, Config, Credentials, Identity, Policy, Registry, Result};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Parser)]
struct Args {
    #[arg(
        long,
        env = "QUARK_USERS",
        hide_env_values = true,
        value_delimiter = ','
    )]
    users: Vec<String>,
    #[arg(long, default_value = "localhost:5100")]
    listen: String,
    #[arg(long, default_value = "registry-data")]
    data: PathBuf,
    #[arg(long)]
    anonymous_pull: bool,
}
struct Users(HashMap<String, (String, bool)>);
#[async_trait]
impl Authenticator for Users {
    async fn authenticate(&self, c: Credentials) -> Result<Option<Identity>> {
        Ok(self.0.iter().find_map(|(name, (token, admin))| {
            let valid = match &c {
                Credentials::Basic { username, password } => username == name && password == token,
                Credentials::Bearer(value) => value == token,
            };
            valid.then(|| Identity {
                push: true,
                delete: true,
                token_name: None,
                username: name.clone(),
                admin: *admin,
            })
        }))
    }
}
#[async_trait]
impl Policy for Users {
    async fn quota(&self, _: &str) -> Result<Option<u64>> {
        Ok(None)
    }
    async fn in_use(&self, _: &str, _: &str) -> Result<u32> {
        Ok(0)
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    let mut users = HashMap::new();
    for pair in args.users {
        let Some((name, token)) = pair.split_once(':') else {
            anyhow::bail!("Supply username:token pairs in QUARK_USERS.")
        };
        anyhow::ensure!(
            !name.is_empty() && !token.is_empty() && !users.contains_key(name),
            "Supply distinct users with nonempty tokens."
        );
        users.insert(name.to_string(), (token.to_string(), users.is_empty()));
    }
    anyhow::ensure!(
        !users.is_empty(),
        "Set QUARK_USERS before starting the registry."
    );
    let users = Arc::new(Users(users));
    let registry = Registry::open(
        args.data,
        Config {
            anonymous_pull: args.anonymous_pull,
            ..Config::default()
        },
        users.clone(),
        users,
    )
    .await?;
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    println!("Listening on {}", listener.local_addr()?);
    axum::serve(listener, registry.router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
