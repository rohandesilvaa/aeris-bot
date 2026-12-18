//! Addresses the app may talk to, and reading a web page for models that
//! have no web access of their own.

use crate::toolkit;
use futures_util::StreamExt;
use reqwest::{header::CONTENT_TYPE, redirect, Client, Url};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

const MAX_PAGE_BYTES: usize = 3_000_000;
const MAX_REDIRECTS: usize = 5;

fn private_v4(address: Ipv4Addr) -> bool {
    let [a, b, ..] = address.octets();
    address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_unspecified()
        || address.is_broadcast()
        || address.is_multicast()
        || address.is_documentation()
        || a == 0
        // Carrier-grade NAT, and the range for benchmarks.
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn private_v6(address: Ipv6Addr) -> bool {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return private_v4(mapped);
    }
    let first = address.segments()[0];
    address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        // Addresses that carry an IPv4 one inside (NAT64 and 6to4).
        || (first == 0x64 && address.segments()[1] == 0xff9b)
        || first == 0x2002
}

/// An address on this machine or the local network, not the public internet.
pub fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => private_v4(address),
        IpAddr::V6(address) => private_v6(address),
    }
}

/// Checks an address the user typed for a server that gets a key or private
/// text. Plain http is fine on this Mac and the local network only.
pub fn server_url(value: &str) -> Result<Url, String> {
    let url = Url::parse(value.trim()).map_err(|_| "Enter a full address, such as https://example.com.".to_string())?;
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_lowercase();
    if host.is_empty() || !url.username().is_empty() || url.password().is_some() {
        return Err("Enter a full address, such as https://example.com, with no name or password in it.".into());
    }
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.parse::<IpAddr>().is_ok_and(is_private);
    match url.scheme() {
        "https" => Ok(url),
        "http" if local => Ok(url),
        "http" => Err("Use an https:// address. Plain http is only accepted on this Mac or your own network.".into()),
        _ => Err("The address must start with https://.".into()),
    }
}

/// A client that can only reach the addresses `url` has right now, all of
/// them public. Pinning them keeps the name from changing in between.
async fn public_client(url: &Url) -> Result<Client, String> {
    if !["http", "https"].contains(&url.scheme()) {
        return Err("Only http and https pages can be read.".into());
    }
    let host = url.host_str().ok_or("The address has no host.")?.trim_matches(['[', ']']).to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| format!("Could not find {host}."))?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|address| is_private(address.ip())) {
        return Err("That address is on this Mac or a private network, which teammates can't read.".into());
    }
    Client::builder()
        .resolve_to_addrs(&host, &addresses)
        .redirect(redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .user_agent("AerisBot")
        .build()
        .map_err(|error| error.to_string())
}

/// Reads a public web page as text.
pub async fn read_page(address: &str) -> Result<String, String> {
    let mut url = Url::parse(address.trim()).map_err(|_| "That is not a full web address.".to_string())?;
    for _ in 0..=MAX_REDIRECTS {
        let response = public_client(&url)
            .await?
            .get(url.clone())
            .send()
            .await
            .map_err(|error| format!("Could not read the page: {}", error.without_url()))?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| url.join(value).ok())
                .ok_or("The page moved without saying where.")?;
            url = next;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("The page answered {}.", response.status()));
        }
        let kind = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_lowercase();
        if !kind.is_empty() && !["text/", "json", "xml"].iter().any(|readable| kind.contains(readable)) {
            return Err(format!("The page is {kind}, not text."));
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(part) = stream.next().await {
            bytes.extend_from_slice(&part.map_err(|error| error.without_url().to_string())?);
            if bytes.len() > MAX_PAGE_BYTES {
                break;
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let text = if kind.contains("html") { toolkit::html_to_text(&text) } else { text.into_owned() };
        return Ok(text);
    }
    Err("The page kept redirecting.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_private_addresses_in_every_spelling() {
        for address in [
            "127.0.0.1", "10.1.2.3", "192.168.1.1", "172.16.0.1", "169.254.169.254", "0.0.0.0", "100.64.0.1", "::1",
            "fd00::1", "fe80::1", "::ffff:127.0.0.1", "64:ff9b::7f00:1",
        ] {
            assert!(is_private(address.parse().unwrap()), "{address}");
        }
        for address in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            assert!(!is_private(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn plain_http_is_only_for_this_mac_and_the_local_network() {
        for address in ["https://api.example.com/v1", "http://localhost:11434/v1", "http://192.168.1.20:4700", "http://nas.local", "http://[::1]:4700"] {
            assert!(server_url(address).is_ok(), "{address}");
        }
        for address in ["http://example.com", "ftp://localhost", "example.com", "https://me:secret@example.com", "http://8.8.8.8"] {
            assert!(server_url(address).is_err(), "{address}");
        }
    }

    #[tokio::test]
    async fn teammates_cannot_read_pages_on_this_mac() {
        for address in ["http://127.0.0.1:1", "http://localhost:4700/v1/me", "http://2130706433/", "http://[::1]/", "file:///etc/passwd"] {
            assert!(read_page(address).await.is_err(), "{address}");
        }
    }
}
