use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{io::Read, time::Duration};

pub enum Status {
    Unpublished,
    Current,
    Available(String),
}

fn number(version: &str) -> Option<[u32; 3]> {
    let mut fields = version.split('.');
    let major = fields.next()?.parse().ok()?;
    let minor = fields.next()?.parse().ok()?;
    let patch = fields.next()?.parse().ok()?;
    fields.next().is_none().then_some([major, minor, patch])
}

fn compare(current: &str, feed: &[u8]) -> Result<Status> {
    let payload: Value = serde_json::from_slice(feed)?;
    match payload.get("version") {
        Some(Value::Null) => Ok(Status::Unpublished),
        Some(Value::String(latest)) => {
            let installed = number(current).context("当前版本号无效")?;
            let release = number(latest).context("官网版本号无效")?;
            Ok(if release > installed {
                Status::Available(latest.clone())
            } else {
                Status::Current
            })
        }
        _ => anyhow::bail!("官网版本信息无效"),
    }
}

pub fn check(current: &str, feed: &str) -> Result<Status> {
    let response = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(5))
        .build()
        .get(feed)
        .set("Accept", "application/json")
        .call();
    let response = match response {
        Err(ureq::Error::Status(404, _)) => return Ok(Status::Unpublished),
        other => other?,
    };
    // 官网在版本清单部署前会把不存在的路径交给首页。
    if response.status() == 200 && response.content_type() == "text/html" {
        return Ok(Status::Unpublished);
    }
    ensure!(
        response.status() == 200 && response.content_type() == "application/json",
        "官网版本信息格式无效"
    );
    let mut bytes = Vec::new();
    response.into_reader().take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "官网版本信息过大");
    compare(current, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_the_public_release_without_changing_local_version() {
        assert!(matches!(compare("0.2.18", br#"{"version":null}"#).unwrap(), Status::Unpublished));
        assert!(matches!(compare("0.2.18", br#"{"version":"0.2.18"}"#).unwrap(), Status::Current));
        assert!(matches!(compare("0.2.18", br#"{"version":"0.2.9"}"#).unwrap(), Status::Current));
        assert!(matches!(compare("0.2.18", br#"{"version":"0.2.100"}"#).unwrap(),
            Status::Available(version) if version == "0.2.100"));
        assert!(compare("0.2.18", br#"{"version":"0.2.18-dev"}"#).is_err());
        assert!(compare("0.2.18", b"{}").is_err());
    }
}
