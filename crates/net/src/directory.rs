//! Finds CM servers through Steam's public directory API.

use crate::{Error, Result};
use serde::Deserialize;

const DIRECTORY: &str =
    "https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/?cellid=0&format=json";

/// Fallback servers if the directory itself is unreachable.
const FALLBACK: &[&str] = &[
    "ext1-fra2.steamserver.net:443",
    "ext2-ams1.steamserver.net:443",
];

#[derive(Deserialize)]
struct Envelope {
    response: Body,
}
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    serverlist: Vec<Server>,
}
#[derive(Deserialize)]
struct Server {
    endpoint: String,
    #[serde(rename = "type")]
    kind: String,
}

/// Put `:443` endpoints first (preserving order) so restrictive networks
/// reach a working CM right away instead of failing on `:270xx`.
fn prioritize_443(servers: Vec<String>) -> Vec<String> {
    let (mut p443, other): (Vec<_>, Vec<_>) =
        servers.into_iter().partition(|s| s.ends_with(":443"));
    p443.extend(other);
    p443
}

/// WebSocket CM endpoints (`host:port`), best first.
pub async fn websocket_servers() -> Result<Vec<String>> {
    let fetched: Result<Vec<String>> = async {
        static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
            // Without a timeout a dead network can hang here for a long time.
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build()
                .unwrap_or_default()
        });
        let env: Envelope = HTTP
            .get(DIRECTORY)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(env
            .response
            .serverlist
            .into_iter()
            .filter(|s| s.kind == "websockets")
            .map(|s| s.endpoint)
            .collect())
    }
    .await;

    match fetched {
        Ok(list) if !list.is_empty() => Ok(prioritize_443(list)),
        Ok(_) => fallback(),
        Err(e) => {
            tracing::warn!("CM directory unavailable ({e}), using fallback servers");
            fallback()
        }
    }
}

fn fallback() -> Result<Vec<String>> {
    if FALLBACK.is_empty() {
        return Err(Error::NoServers);
    }
    Ok(FALLBACK.iter().map(|s| s.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::prioritize_443;

    #[test]
    fn prioritize_443_puts_443_first_preserving_order() {
        let input = vec![
            "ext1.steamserver.net:27018".to_string(),
            "ext2.steamserver.net:443".to_string(),
            "ext3.steamserver.net:27020".to_string(),
            "ext4.steamserver.net:443".to_string(),
        ];
        assert_eq!(
            prioritize_443(input),
            vec![
                "ext2.steamserver.net:443",
                "ext4.steamserver.net:443",
                "ext1.steamserver.net:27018",
                "ext3.steamserver.net:27020",
            ]
        );
    }
}
