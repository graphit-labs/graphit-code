use super::*;
use crate::{
    broker::{
        oauth::{
            NativeOAuth,
            tests::{Fixture as Broker, flow_limits},
        },
        tests::pair,
    },
    profile::{
        AiService, BrokerService, LocalCredentials, ProviderKind, S3Location, S3Source, Secret,
    },
};
use graphit_core::{file_lock::Cancellation, module_settings::Module};
use graphit_hub::native::ContentLimits;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn request(cancel: &Cancellation) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap()
}
fn local_config() -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::Local {
            allow_aws_credential_chain: false,
            broker: None,
        },
        embedding: AiService::Disabled,
        rerank: AiService::Disabled,
        s3: S3Location {
            bucket: None,
            region: None,
            endpoint: None,
            prefix: None,
            source: S3Source::LocalCredentials,
        },
    }
}
fn broker_config(broker: &Broker) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::Broker(BrokerService {
            endpoint: broker.origin.clone(),
            mcp_resource: Some(broker.resource().to_owned()),
            allow_anonymous: false,
        }),
        embedding: AiService::Disabled,
        rerank: AiService::Disabled,
        s3: S3Location {
            source: S3Source::BrokerScope,
            ..local_config().s3
        },
    }
}
fn local_input(name: &str) -> LocalProfileInput {
    LocalProfileInput {
        name: name.into(),
        provider: "local".into(),
        username: name.into(),
        organization: None,
        teams: vec![],
        credentials: LocalCredentials {
            anonymous: false,
            mcp_key: Some(Secret::new("key".to_owned().into())),
            broker_key: None,
            embedding_api_key: None,
            rerank_api_key: None,
            s3: None,
        },
    }
}

#[test]
fn managing_profiles_needs_manage_auth_profiles() {
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let f = crate::issuer::tests::fixture(&[Permission::Read(Module::Memory)]);
    let principal = f.issuer.installation_principal();
    assert_eq!(
        NativeProfileManager::new(&f.issuer, &principal, &request).err(),
        Some(AuthError::Denied)
    );
}

#[test]
fn one_provider_at_a_time_with_its_one_sign_in_active() {
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let f = crate::issuer::tests::fixture(&[Permission::ManageAuthProfiles]);
    let principal = f.issuer.installation_principal();
    let manager = NativeProfileManager::new(&f.issuer, &principal, &request).unwrap();
    // A fresh installation gets the local provider, active, without any login.
    assert_eq!(
        manager.activate_local(1).unwrap(),
        AuthPublicationEffect::Applied
    );
    assert_eq!(
        manager.activate_local(1).unwrap(),
        AuthPublicationEffect::Unchanged
    );
    let snapshot = manager.snapshot().unwrap();
    assert_eq!(snapshot.active_name(), Some("local"));
    assert_eq!(snapshot.providers().len(), 1);
    // A new sign-in replaces the previous one and is active; the same one is last-write-wins.
    manager.install_local(local_input("first"), 2).unwrap();
    manager.install_local(local_input("second"), 3).unwrap();
    manager.install_local(local_input("second"), 4).unwrap();
    let snapshot = manager.snapshot().unwrap();
    assert_eq!(snapshot.active_name(), Some("second"));
    assert_eq!(snapshot.profiles().len(), 1);
    // Signing out of the local provider leaves it active with a fresh profile.
    manager.logout(None, 5).unwrap();
    let snapshot = manager.snapshot().unwrap();
    assert_eq!(snapshot.active_name(), Some("local"));
    assert_eq!(snapshot.profiles().len(), 1);
    manager.update_provider("local", local_config(), 6).unwrap();
    assert_eq!(manager.snapshot().unwrap().active_name(), Some("local"));
    // Removing it brings the default local provider back, active.
    assert!(manager.remove_provider("missing", 7).is_err());
    manager.remove_provider("local", 7).unwrap();
    let snapshot = manager.snapshot().unwrap();
    assert_eq!(snapshot.active_name(), Some("local"));
    assert_eq!(snapshot.providers().len(), 1);
    assert_eq!(snapshot.profiles().len(), 1);
}

fn query(url: &str, key: &str) -> String {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(name, _)| name == key)
        .unwrap()
        .1
        .into_owned()
}

#[tokio::test]
async fn interactive_login_then_refresh_rotates_the_stored_tokens() {
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let key = pair();
    let broker = Broker::new(&key).await;
    let f = crate::issuer::tests::fixture(&[Permission::ManageAuthProfiles]);
    let principal = f.issuer.installation_principal();
    let manager = NativeProfileManager::new(&f.issuer, &principal, &request).unwrap();
    manager
        .add_provider("broker".into(), broker_config(&broker), 1)
        .unwrap();
    let revision = manager
        .snapshot()
        .unwrap()
        .providers()
        .next()
        .unwrap()
        .revision();
    let verifier = broker.verifier_at(revision);
    let oauth = NativeOAuth::new(&verifier, flow_limits()).unwrap();
    let mut login = manager
        .begin_interactive_broker_login(
            &oauth,
            BrokerLoginSelection {
                profile: "me",
                provider: "broker",
                s3_disabled: false,
            },
            InteractiveLoginConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                callback_path: "/callback",
                limits: InteractiveLoginLimits {
                    head_bytes: 8192,
                    header_entries: 32,
                    target_bytes: 4096,
                    callback_bytes: 8192,
                },
            },
        )
        .await
        .unwrap();
    let url = login.authorization_url().unwrap().to_owned();
    let redirect = url::Url::parse(&query(&url, "redirect_uri")).unwrap();
    let host = format!(
        "{}:{}",
        redirect.host_str().unwrap(),
        redirect.port().unwrap()
    );
    broker.respond(&key, Some(&query(&url, "nonce")), Some("first-refresh"));
    let state = query(&url, "state");
    let browser = tokio::spawn(async move {
        let send = |target: String| {
            let host = host.clone();
            async move {
                let mut stream = tokio::net::TcpStream::connect(&host).await.unwrap();
                let head = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n");
                stream.write_all(head.as_bytes()).await.unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).await.unwrap();
                response
            }
        };
        let wrong = send("/elsewhere?code=x".into()).await;
        assert!(wrong.starts_with("HTTP/1.1 400"), "{wrong}");
        let right = send(format!("/callback?code=granted&state={state}")).await;
        assert!(right.starts_with("HTTP/1.1 204"), "{right}");
    });
    let received = login.receive().await.unwrap();
    browser.await.unwrap();
    assert_eq!(
        received.publish(10).await.unwrap(),
        AuthPublicationEffect::Applied
    );
    assert_eq!(f.issuer.active_broker().as_deref(), Some("broker"));
    let stored = |field: fn(&crate::profile::OidcTokens) -> String| {
        let snapshot = f.issuer.store().load().unwrap();
        let (_, profile) = snapshot.document().active().unwrap();
        let ProfileCredentials::Broker { tokens, .. } = &profile.data().unwrap().credentials else {
            panic!("broker profile")
        };
        field(tokens)
    };
    let refresh = |tokens: &crate::profile::OidcTokens| {
        tokens.refresh_token.as_ref().unwrap().expose().to_owned()
    };
    assert_eq!(stored(refresh), "first-refresh");
    let token_revision = manager
        .snapshot()
        .unwrap()
        .profiles()
        .next()
        .unwrap()
        .token_revision();

    broker.respond(&key, None, Some("second-refresh"));
    assert_eq!(
        manager.refresh_broker(&oauth, 20).await.unwrap(),
        AuthPublicationEffect::Applied
    );
    assert_eq!(stored(refresh), "second-refresh");
    let profile = manager.snapshot().unwrap();
    let profile = profile.profiles().next().unwrap();
    assert_eq!(profile.token_revision(), token_revision + 1);
    // The native principal now verifies the stored access token.
    let native = f
        .issuer
        .authenticate_native(&principal, &verifier, &request)
        .await
        .unwrap();
    assert_eq!(native.identity().unwrap().subject, "native-subject");
    assert!(native.user().is_ok());
}
