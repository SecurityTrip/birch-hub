//! Blocking transfer primitives used only on background workers.
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use birch_feed::MAX_ENVELOPE_BYTES;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;

const CONVERSION_URL: &str = "https://api.birchpad.ru/v2/products/birch-hub/conversion";
const ACTIVITY_URL: &str = "https://api.birchpad.ru/v2/products/birch-hub/activity";
pub const CATALOG_URL: &str = "https://api.birchpad.ru/v2/catalog";
pub const UPDATE_URL: &str = "https://api.birchpad.ru/v2/products/birch-hub/updates";
pub const ALLOWED_HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

pub trait Fetch {
    fn open(&self, url: &str) -> Result<Box<dyn Read>>;
}

pub struct Http(ureq::Agent);

impl Http {
    pub fn post_activity(&self, body: &[u8]) -> Result<()> {
        self.post_statistics(ACTIVITY_URL, body)
    }

    pub fn post_conversion(&self, body: &[u8]) -> Result<()> {
        self.post_statistics(CONVERSION_URL, body)
    }

    /// Statistics never follow redirects or use a release mirror.
    fn post_statistics(&self, url: &'static str, body: &[u8]) -> Result<()> {
        let response = self
            .0
            .post(url)
            .config()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .header("Content-Type", "application/json")
            .send(body)?;
        ensure!(
            response.status().as_u16() == 204,
            "unexpected statistics response"
        );
        Ok(())
    }

    pub fn new() -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        Self(ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .tls_config(tls)
                .https_only(true)
                .max_redirects(0)
                .proxy(ureq::Proxy::try_from_env())
                .timeout_connect(Some(Duration::from_secs(6)))
                .timeout_recv_response(Some(Duration::from_secs(10)))
                .timeout_per_read(Some(Duration::from_secs(15)))
                .user_agent(concat!("BirchHub/", env!("CARGO_PKG_VERSION")))
                .build(),
        ))
    }
}

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url
            .host_str()
            .is_some_and(|host| ALLOWED_HOSTS.contains(&host))
}

impl Fetch for Http {
    fn open(&self, initial: &str) -> Result<Box<dyn Read>> {
        let mut url = Url::parse(initial)?;
        for hop in 0..=5 {
            let mirror = hop == 0 && matches!(initial, CATALOG_URL | UPDATE_URL);
            ensure!(mirror || allowed(&url), "unexpected download host");
            let response = self
                .0
                .get(url.as_str())
                .header("Accept-Encoding", "identity")
                .call()?;
            match response.status().as_u16() {
                200 => return Ok(Box::new(response.into_body().into_reader())),
                301 | 302 | 303 | 307 | 308 if !mirror => {
                    let location = response
                        .headers()
                        .get("Location")
                        .context("missing redirect target")?
                        .to_str()?;
                    url = url.join(location)?;
                }
                _ => bail!("unexpected response status"),
            }
        }
        bail!("too many redirects")
    }
}

pub fn envelope(url: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Http::new()
        .open(url)?
        .take(MAX_ENVELOPE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_ENVELOPE_BYTES, "oversized feed");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delivery_hosts_are_exact() {
        for good in [
            "https://github.com/SecurityTrip/Birchpad",
            "https://release-assets.githubusercontent.com/files?q=1",
        ] {
            assert!(allowed(&Url::parse(good).unwrap()));
        }
        for bad in [
            "https://github.com.example.org/",
            "http://github.com/",
            "https://user@github.com/",
            "https://github.com:9443/",
            "https://github.com/#frag",
            "https://api.birchpad.ru/v2/catalog",
        ] {
            assert!(!allowed(&Url::parse(bad).unwrap()));
        }
    }
}
