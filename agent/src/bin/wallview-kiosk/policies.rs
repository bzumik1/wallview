use serde_json::{json, Value};

use crate::url::DashboardUrl;

pub const STATIC_POLICIES: &str = "/usr/share/wallview/chromium/policies.json";
pub const STATIC_FILE: &str = "wallview.json";
pub const GENERATED_FILE: &str = "dashboard.json";
const MAX_STATIC: usize = 64 << 10;

pub fn files(static_policies: &[u8], url: &DashboardUrl) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    if static_policies.len() > MAX_STATIC {
        return Err(format!("static policies are larger than {MAX_STATIC} bytes"));
    }
    let parsed: Value = serde_json::from_slice(static_policies).map_err(|error| format!("static policies: {error}"))?;
    let Value::Object(policies) = parsed else {
        return Err("static policies are not a JSON object".into());
    };
    let generated = generated(url);
    if let Some(name) = generated.as_object().into_iter().flat_map(|object| object.keys()).find(|name| policies.contains_key(*name)) {
        return Err(format!("static policies set {name}, which is generated"));
    }
    let generated = serde_json::to_vec_pretty(&generated).map_err(|error| error.to_string())?;
    Ok(vec![(STATIC_FILE, static_policies.to_vec()), (GENERATED_FILE, generated)])
}

pub fn generated(url: &DashboardUrl) -> Value {
    let origin = url.origin();
    let mut policies = json!({
        "AutoplayAllowlist": [origin],
        "LocalNetworkAllowedForUrls": [origin],
        "LoopbackNetworkBlockedForUrls": [origin],
    });
    if url.is_http() {
        policies["HttpAllowlist"] = json!([url.host()]);
    }
    policies
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = include_str!("../../../../buildroot/board/wallview/rootfs-overlay/usr/share/wallview/chromium/policies.json");

    #[test]
    fn generates_the_origin_policies() {
        let https = DashboardUrl::parse("https://ha.example:8123/wallview/0?panel=1").unwrap();
        assert_eq!(
            generated(&https),
            json!({
                "AutoplayAllowlist": ["https://ha.example:8123"],
                "LocalNetworkAllowedForUrls": ["https://ha.example:8123"],
                "LoopbackNetworkBlockedForUrls": ["https://ha.example:8123"],
            })
        );
        let http = DashboardUrl::parse("http://ha.example.org:8123/lovelace").unwrap();
        assert_eq!(generated(&http)["HttpAllowlist"], json!(["ha.example.org"]));
    }

    #[test]
    fn the_shipped_policies_keep_the_kiosk_closed() {
        let url = DashboardUrl::parse("https://ha.example").unwrap();
        let files = files(SHIPPED.as_bytes(), &url).unwrap();
        assert_eq!(files.iter().map(|(name, _)| *name).collect::<Vec<_>>(), [STATIC_FILE, GENERATED_FILE]);
        let policies: Value = serde_json::from_str(SHIPPED).unwrap();
        for (name, value) in [
            ("SafeBrowsingProtectionLevel", json!(0)),
            ("IncognitoModeAvailability", json!(1)),
            ("DownloadRestrictions", json!(3)),
            ("ChromeVariations", json!(2)),
            ("SSLErrorOverrideAllowed", json!(false)),
            ("SavingBrowserHistoryDisabled", json!(true)),
            ("UserDataSnapshotRetentionLimit", json!(0)),
            ("ExtensionInstallBlocklist", json!(["*"])),
        ] {
            assert_eq!(policies[name], value, "{name}");
        }
        for scheme in ["file://*", "chrome://*", "devtools://*", "view-source:*"] {
            assert!(policies["URLBlocklist"].as_array().unwrap().contains(&json!(scheme)), "{scheme}");
        }
        assert!(policies.get("RemoteDebuggingAllowed").is_none());
    }

    #[test]
    fn refuses_static_policies_that_are_not_an_object_or_override_the_origin() {
        let url = DashboardUrl::parse("https://ha.example").unwrap();
        assert!(files(b"[]", &url).is_err());
        assert!(files(b"{", &url).is_err());
        assert!(files(br#"{"AutoplayAllowlist": ["*"]}"#, &url).is_err());
    }
}
