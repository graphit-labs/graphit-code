use super::*;
use serde_json::{Value, json};

fn limits() -> ProfileLimits {
    ProfileLimits {
        bytes: 128 * 1024,
        nodes: 8192,
        scalar_bytes: 4096,
        collection_entries: 64,
        providers: 16,
        profiles: 32,
    }
}
fn secret(v: &str) -> Secret {
    Secret::new(SecretString::from(v))
}
fn local() -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::Local {
            allow_aws_credential_chain: false,
            broker: None,
        },
        embedding: AiService::Local(LocalExecution {
            device: LocalDevice::Cpu,
            device_id: 0,
        }),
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
fn broker() -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::Broker(BrokerService {
            endpoint: "https://broker.example".into(),
            mcp_resource: Some("https://code.example/mcp".into()),
            allow_anonymous: false,
        }),
        embedding: AiService::Broker,
        rerank: AiService::Broker,
        s3: S3Location {
            bucket: Some("objects".into()),
            region: Some("region-1".into()),
            endpoint: Some("https://s3.example".into()),
            prefix: Some("graphit/".into()),
            source: S3Source::BrokerScope,
        },
    }
}

#[test]
fn broker_inference_policy_rejects_local_direct_on_create_update_and_decode() {
    let base = fixture();
    let bytes = base.encode().unwrap();
    for field in ["embedding", "rerank"] {
        for service in [
            AiService::Local(LocalExecution {
                device: LocalDevice::Cpu,
                device_id: 0,
            }),
            AiService::Direct {
                protocol: DirectProtocol::OpenAi,
                endpoint: "https://inference.example/embeddings".into(),
                model: "model".into(),
                model_revision: "revision".into(),
                recipe: "recipe".into(),
                dimensions: 3,
                request_dimensions: None,
                batch_endpoint: None,
            },
        ] {
            let raw_service = match &service {
                AiService::Local(_) => {
                    json!({"mode": "local", "execution": {"device": "cpu", "device_id": 0}})
                }
                _ => {
                    json!({"mode": "direct", "protocol": "openai", "endpoint": "https://inference.example/embeddings", "model": "model", "model_revision": "revision", "recipe": "recipe", "dimensions": 3})
                }
            };
            let mut config = broker();
            if field == "embedding" {
                config.embedding = service;
            } else {
                config.rerank = service;
            }
            let mut document = AuthDocument::decode(&bytes, limits()).unwrap();
            assert_eq!(
                document.add_provider("invalid".into(), config.clone(), 50,),
                Err(ProfileError::InvalidDocument)
            );
            assert_eq!(
                document.update_provider("company", config, 50,),
                Err(ProfileError::InvalidDocument)
            );
            assert_eq!(&*document.encode().unwrap(), &*bytes);
            let mut raw = value(&base);
            raw["providers"][0]["config"][field] = raw_service;
            assert_eq!(error(decode_value(&raw)), ProfileError::InvalidDocument);
        }
    }
    let mut config = broker();
    config.embedding = AiService::Disabled;
    config.rerank = AiService::Disabled;
    validate_config(&config).unwrap();
}
fn local_data(name: &str, provider: &str) -> ProfileData {
    ProfileData {
        name: name.into(),
        provider: provider.into(),
        username: "alice".into(),
        organization: Some("org".into()),
        teams: vec!["platform".into()],
        credentials: ProfileCredentials::Local(LocalCredentials {
            anonymous: false,
            mcp_key: Some(secret("mcp-sentinel")),
            broker_key: None,
            embedding_api_key: Some(secret("embedding-sentinel")),
            rerank_api_key: Some(secret("rerank-sentinel")),
            s3: Some(LocalS3 {
                access_key_id: Some(secret("access-sentinel")),
                secret_access_key: Some(secret("secret-sentinel")),
                session_token: Some(secret("session-sentinel")),
                expires_at: Some(100),
                aws_profile: Some("developer".into()),
            }),
        }),
    }
}
fn broker_data(name: &str) -> ProfileData {
    ProfileData {
        name: name.into(),
        provider: "company".into(),
        username: "alice".into(),
        organization: None,
        teams: vec!["engineering".into()],
        credentials: ProfileCredentials::Broker {
            issuer: "https://broker.example".into(),
            subject: "subject-1".into(),
            tokens: OidcTokens {
                access_token: secret("access-sentinel"),
                refresh_token: Some(secret("refresh-sentinel")),
                id_token: secret("id-sentinel"),
                expires_at: 100,
            },
            s3_disabled: true,
        },
    }
}
fn replace(d: &mut AuthDocument, data: ProfileData, now: i64) {
    d.replace_profile_data(data, now).unwrap();
}
fn fixture() -> AuthDocument {
    let mut d = AuthDocument::new(limits()).unwrap();
    d.add_provider("workstation".into(), local(), 10).unwrap();
    d.add_provider("company".into(), broker(), 20).unwrap();
    replace(&mut d, local_data("local-user", "workstation"), 30);
    replace(&mut d, broker_data("broker-user"), 40);
    d.activate("broker-user").unwrap();
    d
}
fn value(d: &AuthDocument) -> Value {
    serde_json::from_slice(&d.encode().unwrap()).unwrap()
}
fn decode_value(v: &Value) -> Result<AuthDocument, ProfileError> {
    AuthDocument::decode(&serde_json::to_vec(v).unwrap(), limits())
}
fn error<T>(r: Result<T, ProfileError>) -> ProfileError {
    match r {
        Ok(_) => panic!("unexpected auth data acceptance"),
        Err(e) => e,
    }
}

#[test]
fn lifecycle_fence_birth_provider_is_not_reused_after_remove_and_recreate() {
    let mut d = AuthDocument::new(limits()).unwrap();
    d.add_provider("local".into(), local(), 10).unwrap();
    let old_provider = d.provider("local").unwrap().revision();
    d.remove_provider("local", false).unwrap();
    d.add_provider("local".into(), local(), 10).unwrap();
    let born = d.provider("local").unwrap();
    assert!(
        born.revision() > old_provider,
        "provider birth must distinguish the old incarnation"
    );
    assert_eq!(born.revision(), d.revision());
    assert_eq!(born.created_at(), 10);
    assert_eq!(born.updated_at(), 10);
}

#[test]
fn lifecycle_fence_birth_profile_and_tokens_are_not_reused_after_logout() {
    let mut d = AuthDocument::new(limits()).unwrap();
    d.add_provider("local".into(), local(), 10).unwrap();
    replace(&mut d, local_data("alice", "local"), 20);
    let p = d.profile("alice").unwrap();
    let own_before = (p.provider_revision(), p.revision(), p.token_revision());
    d.logout(Some("alice")).unwrap();
    replace(&mut d, local_data("alice", "local"), 20);
    let p = d.profile("alice").unwrap();
    let own_after = (p.provider_revision(), p.revision(), p.token_revision());
    assert_ne!(
        own_after, own_before,
        "same key/identity/timestamps cannot reuse profile birth"
    );
    assert!(own_after.1 > own_before.1 && own_after.2 > own_before.2);
    assert_eq!(
        (p.revision(), p.token_revision()),
        (d.revision(), d.revision())
    );
    assert_eq!((p.created_at(), p.updated_at()), (20, 20));
    let ProfileCredentials::Local(creds) = &p.data().unwrap().credentials else {
        panic!()
    };
    assert_eq!(creds.mcp_key.as_ref().unwrap().expose(), "mcp-sentinel");
}

#[test]
fn lifecycle_fence_activation_restoration_changes_only_selected_profile_revision() {
    let mut d = fixture();
    d.activate("local-user").unwrap();
    let a = d.profile("local-user").unwrap();
    let before = (
        a.revision(),
        a.token_revision(),
        a.provider_revision(),
        a.created_at(),
        a.updated_at(),
    );
    let data_before = value(&d)["profiles"][1]["data"].clone();
    d.activate("broker-user").unwrap();
    d.activate("local-user").unwrap();
    let a = d.profile("local-user").unwrap();
    assert_eq!(
        a.revision(),
        before.0 + 1,
        "A to B to A must not restore the old own binding"
    );
    assert_eq!(
        (
            a.token_revision(),
            a.provider_revision(),
            a.created_at(),
            a.updated_at()
        ),
        (before.1, before.2, before.3, before.4)
    );
    assert_eq!(value(&d)["profiles"][1]["data"], data_before);
    let current = a.revision();
    let old_document = d.revision();
    d.activate("local-user").unwrap();
    assert_eq!(d.profile("local-user").unwrap().revision(), current);
    assert_eq!(d.revision(), old_document + 1);
}
#[test]
fn local_and_broker_roundtrip_preserves_all_current_fields_without_sts_shape() {
    let d = fixture();
    let bytes = d.encode().unwrap();
    let result = AuthDocument::decode(&bytes, limits()).unwrap();
    assert_eq!(&*bytes, &*result.encode().unwrap());
    assert_eq!(result.providers().len(), 2);
    assert_eq!(result.profiles().len(), 2);
    assert_eq!(
        result
            .active()
            .unwrap()
            .1
            .data()
            .expect("Local/Code fixture")
            .username,
        "alice"
    );
    let p = result.profile("local-user").unwrap();
    assert_eq!(p.created_at(), 30);
    assert_eq!(p.updated_at(), 30);
    let ProfileCredentials::Local(l) = &p.data().expect("Local/Code fixture").credentials else {
        panic!()
    };
    assert_eq!(l.mcp_key.as_ref().unwrap().expose(), "mcp-sentinel");
    assert_eq!(
        l.embedding_api_key.as_ref().unwrap().expose(),
        "embedding-sentinel"
    );
    assert_eq!(
        l.rerank_api_key.as_ref().unwrap().expose(),
        "rerank-sentinel"
    );
    let s = l.s3.as_ref().unwrap();
    assert_eq!(
        s.access_key_id.as_ref().unwrap().expose(),
        "access-sentinel"
    );
    assert_eq!(
        s.secret_access_key.as_ref().unwrap().expose(),
        "secret-sentinel"
    );
    assert_eq!(
        s.session_token.as_ref().unwrap().expose(),
        "session-sentinel"
    );
    assert_eq!(s.expires_at, Some(100));
    assert_eq!(s.aws_profile.as_deref(), Some("developer"));
    let v = value(&d);
    let b = &v["profiles"][0]["data"]["credentials"];
    assert_eq!(b["kind"], "broker");
    assert!(b.get("s3").is_none());
    assert!(b.get("local").is_none());
    assert_eq!(b["tokens"]["token_type"], "Bearer");
    assert_eq!(b["s3_disabled"], true);
}
#[test]
fn local_execution_codec_is_canonical_and_defaults_to_cpu_without_legacy_aliases() {
    let mut document = AuthDocument::new(limits()).unwrap();
    document.ensure_default_local(1).unwrap();
    let encoded = value(&document);
    for purpose in ["embedding", "rerank"] {
        assert_eq!(
            encoded["providers"][0]["config"][purpose],
            json!({"mode":"local","execution":{"device":"cpu","device_id":0}})
        );
        let mut old_shape = encoded.clone();
        old_shape["providers"][0]["config"][purpose] =
            json!({"mode":"local","onnx":{"device":"cpu","device_id":0}});
        assert!(decode_value(&old_shape).is_err());
        let mut mixed = encoded.clone();
        mixed["providers"][0]["config"][purpose]["onnx"] = json!({"device":"cpu","device_id":0});
        assert!(decode_value(&mixed).is_err());
        for device in ["coreml", "onnx", "", "CPU"] {
            let mut invalid = encoded.clone();
            invalid["providers"][0]["config"][purpose]["execution"]["device"] = json!(device);
            assert!(decode_value(&invalid).is_err());
        }
    }
    assert_eq!(
        document.encode().unwrap().as_slice(),
        AuthDocument::decode(&document.encode().unwrap(), limits())
            .unwrap()
            .encode()
            .unwrap()
            .as_slice()
    );
    assert!(document.profiles().is_empty());
}

#[test]
fn fresh_format_unknown_null_duplicate_trailing_and_invalid_numeric_are_denied() {
    let d = fixture();
    let v = value(&d);
    for (field, bad) in [
        ("format", json!("go-auth-v4")),
        ("format", json!("rust-auth-v1 ")),
        ("epoch", json!(0)),
        ("epoch", json!(2)),
        ("document_revision", json!(0)),
        ("document_revision", json!(-1)),
        ("document_revision", json!(1.0)),
        ("providers", Value::Null),
        ("active_profile", Value::Null),
    ] {
        let mut n = v.clone();
        n[field] = bad;
        assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    }
    let mut n = v.clone();
    n["ignored"] = json!({"huge":"x"});
    assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    let text = String::from_utf8(d.encode().unwrap().to_vec()).unwrap();
    for bad in [
        format!("{text} {{}}"),
        text.replacen("{", "{\"format\":\"rust-auth-v1\",", 1),
        text.replacen(
            "\"access_token\":",
            "\"access_token\":\"duplicate\",\"access_token\":",
            1,
        ),
    ] {
        assert_eq!(
            error(AuthDocument::decode(bad.as_bytes(), limits())),
            ProfileError::InvalidDocument
        );
    }
    assert_eq!(
        error(AuthDocument::decode(
            br#"{"version":4,"providers":{},"profiles":{}}"#,
            limits(),
        )),
        ProfileError::InvalidDocument
    );
}
#[test]
fn duplicate_names_null_optional_and_broker_persisted_s3_or_static_keys_are_denied() {
    let d = fixture();
    let v = value(&d);
    let mut n = v.clone();
    let duplicate = n["providers"][0].clone();
    n["providers"].as_array_mut().unwrap().push(duplicate);
    assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    let mut n = v.clone();
    let duplicate = n["profiles"][0].clone();
    n["profiles"].as_array_mut().unwrap().push(duplicate);
    assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    for field in ["s3", "mcp_key", "broker_key", "local"] {
        let mut n = v.clone();
        n["profiles"][0]["data"]["credentials"][field] = json!({});
        assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    }
    let mut n = v.clone();
    n["profiles"][0]["data"]["credentials"]["tokens"]["refresh_token"] = Value::Null;
    assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
    let mut n = v.clone();
    n["profiles"][0]["data"]["credentials"]["tokens"]["token_type"] = json!("bearer");
    assert_eq!(error(decode_value(&n)), ProfileError::InvalidDocument);
}
fn nodes(v: &Value) -> usize {
    1 + match v {
        Value::Object(m) => m.len() + m.values().map(nodes).sum::<usize>(),
        Value::Array(a) => a.iter().map(nodes).sum(),
        _ => 0,
    }
}
fn max_scalar(v: &Value) -> usize {
    match v {
        Value::Object(m) => m
            .iter()
            .map(|(k, v)| k.len().max(max_scalar(v)))
            .max()
            .unwrap_or(0),
        Value::Array(a) => a.iter().map(max_scalar).max().unwrap_or(0),
        Value::String(s) => s.len(),
        _ => 0,
    }
}
#[test]
fn exact_byte_node_scalar_provider_profile_and_collection_boundaries() {
    let d = fixture();
    let bytes = d.encode().unwrap();
    let v = value(&d);
    let mut policy = limits();
    policy.bytes = bytes.len();
    policy.nodes = nodes(&v);
    policy.scalar_bytes = max_scalar(&v);
    policy.providers = 2;
    policy.profiles = 2;
    policy.collection_entries = 6;
    let loaded = AuthDocument::decode(&bytes, policy).unwrap();
    assert_eq!(&*loaded.encode().unwrap(), &*bytes);
    for change in 0..6 {
        let mut p = policy;
        match change {
            0 => p.bytes -= 1,
            1 => p.nodes -= 1,
            2 => p.scalar_bytes -= 1,
            3 => p.providers -= 1,
            4 => p.profiles -= 1,
            _ => p.collection_entries -= 1,
        }
        assert_eq!(error(AuthDocument::decode(&bytes, p)), ProfileError::Limit);
    }
    for change in 0..6 {
        let mut p = limits();
        match change {
            0 => p.bytes = 0,
            1 => p.nodes = 0,
            2 => p.scalar_bytes = 0,
            3 => p.providers = 0,
            4 => p.profiles = 0,
            _ => p.collection_entries = 0,
        }
        assert_eq!(
            error(AuthDocument::decode(&bytes, p)),
            ProfileError::InvalidPolicy
        );
    }
}
#[test]
fn escaped_scalar_is_bounded_before_owned_secret_copy() {
    let d = fixture();
    let mut v = value(&d);
    v["profiles"][0]["data"]["credentials"]["tokens"]["access_token"] = json!("x".repeat(4097));
    assert_eq!(error(decode_value(&v)), ProfileError::Limit);
    let mut raw = String::from_utf8(d.encode().unwrap().to_vec()).unwrap();
    raw = raw.replace("access-sentinel", &"\\u0078".repeat(4097));
    assert_eq!(
        error(AuthDocument::decode(raw.as_bytes(), limits())),
        ProfileError::Limit
    );
}
#[test]
fn ensure_default_materializes_only_provider_and_preserves_explicit_settings() {
    let mut d = AuthDocument::new(limits()).unwrap();
    assert!(d.ensure_default_local(10).unwrap());
    assert_eq!(d.profiles.len(), 0);
    assert!(d.active_name().is_none());
    assert_eq!(d.provider("local").unwrap().revision(), d.revision());
    assert!(!d.ensure_default_local(99).unwrap());
    assert_eq!(d.revision(), 2);
    let mut config = local();
    config.embedding = AiService::Disabled;
    d.update_provider("local", config.clone(), 20).unwrap();
    let r = d.revision();
    assert!(!d.ensure_default_local(30).unwrap());
    assert_eq!(d.provider("local").unwrap().config(), &config);
    assert_eq!(d.revision(), r);
    let mut d = AuthDocument::new(limits()).unwrap();
    d.add_provider("local".into(), broker(), 10).unwrap();
    assert_eq!(error(d.ensure_default_local(20)), ProfileError::Conflict);
}
#[test]
fn provider_update_stales_active_preserves_records_and_logout_can_remove_them() {
    let mut d = fixture();
    let created = d.provider("company").unwrap().created_at();
    let provider_revision = d.provider("company").unwrap().revision();
    d.update_provider("company", broker(), 50).unwrap();
    assert_eq!(d.provider("company").unwrap().created_at(), created);
    assert_eq!(
        d.profile("broker-user").unwrap().provider_revision(),
        provider_revision
    );
    assert_eq!(error(d.active()), ProfileError::Stale);
    assert_eq!(error(d.activate("broker-user")), ProfileError::Stale);
    let bytes = d.encode().unwrap();
    let mut loaded = AuthDocument::decode(&bytes, limits()).unwrap();
    assert_eq!(error(loaded.active()), ProfileError::Stale);
    loaded.logout(None).unwrap();
    assert!(loaded.profile("broker-user").is_none());
    assert!(loaded.active_name().is_none());
}
#[test]
fn missing_provider_and_profile_selectors_never_fallback_but_stale_data_survives() {
    let d = fixture();
    let mut v = value(&d);
    v["providers"].as_array_mut().unwrap().remove(0);
    let mut loaded = decode_value(&v).unwrap();
    assert_eq!(error(loaded.active()), ProfileError::Missing);
    loaded.logout(Some("broker-user")).unwrap();
    assert_eq!(loaded.profiles.len(), 1);
    let mut v = value(&d);
    v["active_profile"] = json!("missing");
    let loaded = decode_value(&v).unwrap();
    assert_eq!(error(loaded.active()), ProfileError::Missing);
}
#[test]
fn referenced_provider_removal_requires_explicit_cascade() {
    let mut d = fixture();
    let before = d.encode().unwrap();
    assert_eq!(
        error(d.remove_provider("company", false)),
        ProfileError::Conflict
    );
    assert_eq!(&*before, &*d.encode().unwrap());
    d.remove_provider("company", true).unwrap();
    assert!(d.provider("company").is_none());
    assert!(d.profile("broker-user").is_none());
    assert!(d.active_name().is_none());
    assert!(d.profile("local-user").is_some());
}
fn update() -> TokenUpdate {
    TokenUpdate {
        access_token: secret("access-rotated"),
        refresh_token: secret("refresh-rotated"),
        identity: ProfileIdentityUpdate::Preserve,
        expires_at: 200,
    }
}
fn identity_update(username: &str, organization: Option<&str>, teams: &[&str]) -> TokenUpdate {
    let mut tokens = update();
    tokens.identity = ProfileIdentityUpdate::Replace {
        id_token: secret("new-id-sentinel"),
        claims: ProfileClaimsUpdate {
            username: username.into(),
            organization: organization.map(str::to_owned),
            teams: teams.iter().map(|v| (*v).to_owned()).collect(),
        },
    };
    tokens
}
#[test]
fn refreshed_id_and_claims_change_together_without_changing_the_principal() {
    for (organization, teams) in [
        (None, vec![]),
        (Some("new-org"), vec!["new-team", "new-team"]),
    ] {
        let mut d = fixture();
        let ProfileBody::Named(data) = &mut d.profiles[0].data else {
            panic!("Code fixture must retain named identity")
        };
        data.organization = Some("old-org".into());
        let document_revision = d.revision();
        let profile = d.profile("broker-user").unwrap();
        let (profile_revision, token_revision, provider_revision) = (
            profile.revision(),
            profile.token_revision(),
            profile.provider_revision(),
        );
        d.rotate_tokens(
            "broker-user",
            identity_update("alice-renamed", organization, &teams),
            50,
        )
        .unwrap();
        let bytes = d.encode().unwrap();
        let roundtrip = AuthDocument::decode(&bytes, limits()).unwrap();
        assert_eq!(&*bytes, &*roundtrip.encode().unwrap());
        assert_eq!(roundtrip.revision(), document_revision + 1);
        assert_eq!(roundtrip.active_name(), Some("broker-user"));
        let p = roundtrip.profile("broker-user").unwrap();
        assert_eq!(p.revision(), profile_revision + 1);
        assert_eq!(p.token_revision(), token_revision + 1);
        assert_eq!(p.provider_revision(), provider_revision);
        assert_eq!(p.created_at(), 40);
        assert_eq!(p.updated_at(), 50);
        assert_eq!(p.data().expect("Local/Code fixture").name, "broker-user");
        assert_eq!(p.data().expect("Local/Code fixture").provider, "company");
        assert_eq!(
            p.data().expect("Local/Code fixture").username,
            "alice-renamed"
        );
        assert_eq!(
            p.data()
                .expect("Local/Code fixture")
                .organization
                .as_deref(),
            organization
        );
        assert_eq!(p.data().expect("Local/Code fixture").teams, teams);
        let ProfileCredentials::Broker {
            issuer,
            subject,
            tokens,
            s3_disabled,
        } = &p.data().expect("Local/Code fixture").credentials
        else {
            panic!()
        };
        assert_eq!(issuer, "https://broker.example");
        assert_eq!(subject, "subject-1");
        assert!(*s3_disabled);
        assert_eq!(tokens.id_token.expose(), "new-id-sentinel");
        assert_eq!(tokens.access_token.expose(), "access-rotated");
        assert_eq!(
            tokens.refresh_token.as_ref().unwrap().expose(),
            "refresh-rotated"
        );
        assert_eq!(tokens.expires_at, 200);
    }
}
#[test]
fn refreshed_identity_uses_the_prospective_document_byte_and_node_limits() {
    let original = fixture().encode().unwrap();
    let replacement = || {
        identity_update(
            "alice\\\"é-refreshed",
            Some("new-organization"),
            &["new-team", "second-team"],
        )
    };
    let mut accepted = AuthDocument::decode(&original, limits()).unwrap();
    accepted
        .rotate_tokens("broker-user", replacement(), 50)
        .unwrap();
    let output = accepted.encode().unwrap();
    let output_nodes = nodes(&serde_json::from_slice(&output).unwrap());
    assert!(output.len() > original.len());
    assert!(output_nodes > nodes(&serde_json::from_slice(&original).unwrap()));
    for boundary in 0..3 {
        let mut policy = limits();
        policy.bytes = output.len() - usize::from(boundary == 1);
        policy.nodes = output_nodes - usize::from(boundary == 2);
        let mut d = AuthDocument::decode(&original, policy).unwrap();
        let result = d.rotate_tokens("broker-user", replacement(), 50);
        if boundary == 0 {
            result.unwrap();
            assert_eq!(&*d.encode().unwrap(), &*output);
        } else {
            assert_eq!(error(result), ProfileError::Limit);
            assert_eq!(&*d.encode().unwrap(), &*original);
        }
    }
}
#[test]
fn identity_claim_scalars_and_teams_are_admitted_before_any_replacement() {
    let original = fixture().encode().unwrap();
    for scalar in ["username", "organization", "team", "id"] {
        for length in [4096, 4097] {
            let content = "x".repeat(length);
            let one_team = [content.as_str()];
            let mut u = identity_update(
                if scalar == "username" {
                    &content
                } else {
                    "valid"
                },
                (scalar == "organization").then_some(content.as_str()),
                if scalar == "team" { &one_team } else { &[] },
            );
            if scalar == "id"
                && let ProfileIdentityUpdate::Replace { id_token, .. } = &mut u.identity
            {
                *id_token = secret(&content);
            }
            let mut d = AuthDocument::decode(&original, limits()).unwrap();
            let result = d.rotate_tokens("broker-user", u, 50);
            if length == 4096 {
                result.unwrap();
            } else {
                assert_eq!(error(result), ProfileError::Limit);
                assert_eq!(&*d.encode().unwrap(), &*original);
            }
        }
    }
    for count in [64, 65] {
        let mut d = AuthDocument::decode(&original, limits()).unwrap();
        let teams = vec!["same-team"; count];
        let result = d.rotate_tokens("broker-user", identity_update("valid", None, &teams), 50);
        if count == 64 {
            result.unwrap();
            assert_eq!(
                d.profile("broker-user")
                    .unwrap()
                    .data()
                    .expect("Local/Code fixture")
                    .teams
                    .len(),
                count
            );
        } else {
            assert_eq!(error(result), ProfileError::Limit);
            assert_eq!(&*d.encode().unwrap(), &*original);
        }
    }
}
#[test]
fn replacement_denials_leave_identity_and_tokens_unchanged() {
    for scenario in 1..5 {
        let mut d = fixture();
        match scenario {
            1 => d.update_provider("company", broker(), 60).unwrap(),
            2 => d.revision = u64::MAX,
            3 => {
                d.revision = u64::MAX;
                d.profiles[0].revision = u64::MAX;
            }
            4 => {
                d.revision = u64::MAX;
                d.profiles[0].token_revision = u64::MAX;
            }
            _ => (),
        }
        let before = d.encode().unwrap();
        let expected_error = match scenario {
            1 => ProfileError::Stale,
            _ => ProfileError::Limit,
        };
        assert_eq!(
            error(d.rotate_tokens(
                "broker-user",
                identity_update("changed", Some("changed-org"), &["changed-team"]),
                70,
            )),
            expected_error,
        );
        assert_eq!(&*before, &*d.encode().unwrap());
    }
}
#[test]
fn revision_overflow_and_global_prospective_capacity_fail_before_mutation() {
    let mut d = fixture();
    let mut v = value(&d);
    v["document_revision"] = json!(u64::MAX);
    let mut loaded = decode_value(&v).unwrap();
    assert_eq!(error(loaded.logout(None)), ProfileError::Limit);
    assert_eq!(loaded.profiles.len(), 2);
    v["providers"][0]["revision"] = json!(u64::MAX);
    let mut loaded = decode_value(&v).unwrap();
    assert_eq!(
        error(loaded.update_provider("company", broker(), 99)),
        ProfileError::Limit
    );
    let bytes = d.encode().unwrap();
    let mut policy = limits();
    policy.bytes = bytes.len();
    let mut loaded = AuthDocument::decode(&bytes, policy).unwrap();
    let before = loaded.encode().unwrap();
    assert_eq!(
        error(loaded.add_provider("extra".into(), local(), 99)),
        ProfileError::Limit
    );
    assert_eq!(&*before, &*loaded.encode().unwrap());
    d.revision = u64::MAX;
    d.profiles[0].token_revision = u64::MAX;
    assert_eq!(
        error(d.rotate_tokens("broker-user", update(), 50)),
        ProfileError::Limit
    );
}
#[test]
fn ai_protocol_dimension_modes_and_local_platform_rules_preserved() {
    {
        let device = LocalDevice::Metal;
        assert!(
            LocalExecution {
                device,
                device_id: 0
            }
            .validate_platform(true)
            .is_ok()
        );
        assert!(
            LocalExecution {
                device,
                device_id: 0
            }
            .validate_platform(false)
            .is_err()
        );
        assert!(
            LocalExecution {
                device,
                device_id: 1
            }
            .validate_platform(true)
            .is_err()
        );
    }
    for device in [LocalDevice::Auto, LocalDevice::Cpu, LocalDevice::Cuda] {
        assert!(
            LocalExecution {
                device,
                device_id: 7
            }
            .validate_platform(false)
            .is_ok()
        );
    }
    assert!(
        LocalExecution {
            device: LocalDevice::Auto,
            device_id: 1
        }
        .validate_platform(true)
        .is_err()
    );
    for p in [
        DirectProtocol::OpenAi,
        DirectProtocol::OpenAiCompatible,
        DirectProtocol::Cohere,
        DirectProtocol::Voyage,
    ] {
        let mut cfg = local();
        cfg.embedding = AiService::Direct {
            protocol: p,
            endpoint: "https://ai.example/v1".into(),
            model: "model".into(),
            model_revision: "fixture-deployment-2026-10".into(),
            recipe: "fixture-vector-v1".into(),
            dimensions: 128,
            request_dimensions: None,
            batch_endpoint: None,
        };
        assert!(validate_config(&cfg).is_ok());
        if let AiService::Direct { dimensions, .. } = &mut cfg.embedding {
            *dimensions = 0;
        }
        assert!(validate_config(&cfg).is_err());
    }
    for p in [
        DirectProtocol::Cohere,
        DirectProtocol::CohereV2,
        DirectProtocol::Voyage,
        DirectProtocol::VoyageV1,
        DirectProtocol::Jina,
        DirectProtocol::JinaV1,
    ] {
        let mut cfg = local();
        cfg.rerank = AiService::Direct {
            protocol: p,
            endpoint: "https://ai.example".into(),
            model: "rerank".into(),
            model_revision: "fixture-deployment-2026-10".into(),
            recipe: "fixture-vector-v1".into(),
            dimensions: 0,
            request_dimensions: None,
            batch_endpoint: None,
        };
        assert!(validate_config(&cfg).is_ok());
        if let AiService::Direct { dimensions, .. } = &mut cfg.rerank {
            *dimensions = 1;
        }
        assert!(validate_config(&cfg).is_err());
    }
    let mut v = value(&fixture());
    v["providers"][1]["config"]["embedding"]["protocol"] = json!("openai");
    assert!(decode_value(&v).is_err());
}
#[test]
fn direct_rerank_rejects_embedding_protocols_before_create_update_and_decode() {
    let base = fixture();
    let bytes = base.encode().unwrap();
    for (protocol, name) in [
        (DirectProtocol::OpenAi, "openai"),
        (DirectProtocol::OpenAiCompatible, "openai-compatible"),
        (DirectProtocol::GoogleGemini1, "google-gemini-1"),
        (DirectProtocol::GoogleGemini2, "google-gemini-2"),
    ] {
        let google = matches!(
            protocol,
            DirectProtocol::GoogleGemini1 | DirectProtocol::GoogleGemini2
        );
        let model = if google {
            "models/retrieval"
        } else {
            "embedding-model"
        };
        let endpoint = if google {
            "https://ai.example/v1/models/retrieval:embedContent"
        } else {
            "https://ai.example/v1/embeddings"
        };
        let batch =
            google.then(|| "https://ai.example/v1/models/retrieval:batchEmbedContents".to_owned());
        let service = AiService::Direct {
            protocol,
            endpoint: endpoint.into(),
            model: model.into(),
            model_revision: "deployment-1".into(),
            recipe: "retrieval-v1".into(),
            dimensions: 128,
            request_dimensions: None,
            batch_endpoint: batch.clone(),
        };
        let mut cfg = local();
        cfg.embedding = service.clone();
        cfg.validate_ai_services().unwrap();
        cfg.embedding = local().embedding;
        cfg.rerank = service;
        assert_eq!(
            cfg.validate_ai_services(),
            Err(ProfileError::InvalidDocument)
        );
        let mut doc = AuthDocument::decode(&bytes, limits()).unwrap();
        assert_eq!(
            doc.add_provider("invalid".into(), cfg.clone(), 50),
            Err(ProfileError::InvalidDocument)
        );
        assert_eq!(
            doc.update_provider("workstation", cfg, 50,),
            Err(ProfileError::InvalidDocument)
        );
        assert_eq!(&*doc.encode().unwrap(), &*bytes);
        let mut raw = value(&base);
        let providers = raw["providers"].as_array_mut().unwrap();
        let provider = providers
            .iter_mut()
            .find(|p| p["name"] == "workstation")
            .unwrap();
        provider["config"]["rerank"] = json!({
            "mode": "direct", "protocol": name, "endpoint": endpoint,
            "model": model, "model_revision": "deployment-1", "recipe": "retrieval-v1",
            "dimensions": 128, "request_dimensions": null, "batch_endpoint": batch,
        });
        assert_eq!(error(decode_value(&raw)), ProfileError::InvalidDocument);
    }
}
#[test]
fn endpoints_mcp_resources_provider_boundaries_and_local_credentials_validation() {
    for url in [
        "https://example.org/v1",
        "http://localhost:8000",
        "http://127.0.0.1:8000",
        "http://[::1]:8000",
    ] {
        assert!(valid_url(url, false).is_ok(), "{url}");
    }
    for url in [
        "http://example.org",
        "https://user:pass@example.org",
        "ftp://example.org",
        " /relative",
        "https://example.org/#secret",
    ] {
        assert!(valid_url(url, false).is_err(), "{url}");
    }
    for url in [
        "https://example.org/mcp?x=1",
        "https://example.org/mcp#x",
        "https://example.org/mcp ",
    ] {
        assert!(valid_url(url, true).is_err());
    }
    let mut cfg = broker();
    let ProviderKind::Broker(b) = &mut cfg.kind else {
        panic!()
    };
    b.allow_anonymous = true;
    assert!(validate_config(&cfg).is_err());
    let mut cfg = local();
    cfg.s3.source = S3Source::BrokerScope;
    assert!(validate_config(&cfg).is_err());
    cfg.s3.source = S3Source::AwsChain;
    assert!(validate_config(&cfg).is_err());
    cfg.kind = ProviderKind::Local {
        allow_aws_credential_chain: true,
        broker: None,
    };
    assert!(validate_config(&cfg).is_ok());
    let mut cfg = local();
    cfg.kind = ProviderKind::Local {
        allow_aws_credential_chain: false,
        broker: Some(BrokerService {
            endpoint: "https://broker.example".into(),
            mcp_resource: None,
            allow_anonymous: false,
        }),
    };
    cfg.embedding = AiService::Broker;
    cfg.rerank = AiService::Broker;
    assert!(validate_data(&local_data("local-user", "workstation"), Some(&cfg)).is_err());
    if let ProviderKind::Local {
        broker: Some(b), ..
    } = &mut cfg.kind
    {
        b.allow_anonymous = true;
    }
    assert!(validate_data(&local_data("local-user", "workstation"), Some(&cfg)).is_ok());
    let mut data = local_data("local-user", "workstation");
    let ProfileCredentials::Local(l) = &mut data.credentials else {
        panic!()
    };
    l.s3.as_mut().unwrap().secret_access_key = None;
    assert!(validate_data(&data, None).is_err());
    assert!(validate_data(&broker_data("broker-user"), Some(&local())).is_err());
}
#[test]
fn stale_credentials_survive_provider_kind_changes_as_data_only() {
    let mut d = fixture();
    d.activate("local-user").unwrap();
    d.update_provider("workstation", broker(), 50).unwrap();
    let loaded = AuthDocument::decode(&d.encode().unwrap(), limits()).unwrap();
    assert!(matches!(
        loaded
            .profile("local-user")
            .unwrap()
            .data()
            .expect("Local/Code fixture")
            .credentials,
        ProfileCredentials::Local(_)
    ));
    assert_eq!(error(loaded.active()), ProfileError::Stale);
}
#[test]
fn failures_do_not_echo_sensitive_input() {
    assert!(
        !ProfileError::InvalidDocument
            .to_string()
            .contains("sentinel")
    );
    let mut v = value(&fixture());
    v["profiles"][0]["data"]["credentials"]["tokens"]["access_token"] =
        json!("secret-sentinel\ninvalid");
    assert_eq!(
        error(decode_value(&v)).to_string(),
        "invalid auth profile document"
    );
}

#[test]
fn owned_input_caps_and_prospective_node_and_token_byte_limits_leave_state_unchanged() {
    let d = fixture();
    let bytes = d.encode().unwrap();
    let mut policy = limits();
    policy.nodes = nodes(&value(&d));
    let mut loaded = AuthDocument::decode(&bytes, policy).unwrap();
    let mut data = broker_data("broker-user");
    data.teams.push("additional".into());
    assert_eq!(
        error(loaded.replace_profile_data(data, 50)),
        ProfileError::Limit
    );
    assert_eq!(&*loaded.encode().unwrap(), &*bytes);
    let mut policy = limits();
    policy.bytes = bytes.len();
    let mut loaded = AuthDocument::decode(&bytes, policy).unwrap();
    let mut update = update();
    update.access_token = secret(&"x".repeat(3000));
    assert_eq!(
        error(loaded.rotate_tokens("broker-user", update, 50)),
        ProfileError::Limit
    );
    assert_eq!(&*loaded.encode().unwrap(), &*bytes);
    let mut oversized = local();
    oversized.s3.endpoint = Some(format!("https://example.org/{}", "x".repeat(4096)));
    assert_eq!(
        error(loaded.add_provider("new".into(), oversized, 50)),
        ProfileError::Limit
    );
    assert_eq!(&*loaded.encode().unwrap(), &*bytes);
    let mut data = broker_data("broker-user");
    data.teams = (0..65).map(|n| format!("team-{n}")).collect();
    assert_eq!(
        error(loaded.replace_profile_data(data, 50)),
        ProfileError::Limit
    );
    assert_eq!(&*loaded.encode().unwrap(), &*bytes);
}

#[test]
fn local_static_broker_key_is_explicit_and_roundtrips_in_broker_ai_mode() {
    let mut d = AuthDocument::new(limits()).unwrap();
    let mut config = local();
    config.kind = ProviderKind::Local {
        allow_aws_credential_chain: false,
        broker: Some(BrokerService {
            endpoint: "https://broker.example".into(),
            mcp_resource: None,
            allow_anonymous: false,
        }),
    };
    config.embedding = AiService::Broker;
    config.rerank = AiService::Broker;
    d.add_provider("automation".into(), config, 10).unwrap();
    let mut data = local_data("ci", "automation");
    let ProfileCredentials::Local(c) = &mut data.credentials else {
        panic!()
    };
    c.broker_key = Some(secret("static-broker-sentinel"));
    replace(&mut d, data, 20);
    assert_eq!(error(d.active()), ProfileError::NoActive);
    let loaded = AuthDocument::decode(&d.encode().unwrap(), limits()).unwrap();
    let ProfileCredentials::Local(c) = &loaded
        .profile("ci")
        .unwrap()
        .data()
        .expect("Local/Code fixture")
        .credentials
    else {
        panic!()
    };
    assert_eq!(
        c.broker_key.as_ref().unwrap().expose(),
        "static-broker-sentinel"
    );
}

#[test]
fn maximum_document_revision_and_current_credential_mismatch_are_denied() {
    let d = fixture();
    let mut v = value(&d);
    v["document_revision"] = json!(u64::MAX);
    v["profiles"][0]["revision"] = json!(u64::MAX);
    let mut loaded = decode_value(&v).unwrap();
    assert_eq!(
        error(loaded.replace_profile_data(broker_data("broker-user"), 50)),
        ProfileError::Limit
    );
    assert_eq!(
        error(loaded.rotate_tokens("broker-user", update(), 50,)),
        ProfileError::Limit
    );
    let mut v = value(&d);
    v["profiles"][0]["data"]["provider"] = json!("workstation");
    v["profiles"][0]["provider_revision"] = json!(d.provider("workstation").unwrap().revision());
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
    let mut v = value(&d);
    v["profiles"][0]["provider_revision"] = json!(0);
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
}

#[test]
fn explicit_local_anonymous_assertion_roundtrips_and_cannot_claim_named_identity() {
    let mut d = AuthDocument::new(limits()).unwrap();
    let mut config = local();
    config.kind = ProviderKind::Local {
        allow_aws_credential_chain: false,
        broker: Some(BrokerService {
            endpoint: "https://broker.example".into(),
            mcp_resource: None,
            allow_anonymous: true,
        }),
    };
    config.embedding = AiService::Broker;
    config.rerank = AiService::Broker;
    d.add_provider("public".into(), config.clone(), 10).unwrap();
    let mut data = local_data("public-user", "public");
    data.username = "anonymous".into();
    data.organization = None;
    data.teams.clear();
    let ProfileCredentials::Local(c) = &mut data.credentials else {
        panic!()
    };
    c.anonymous = true;
    c.s3 = None;
    c.mcp_key = None;
    c.embedding_api_key = None;
    c.rerank_api_key = None;
    replace(&mut d, data, 20);
    let mut v = value(&d);
    assert_eq!(
        v["profiles"][0]["data"]["credentials"]["local"]["anonymous"],
        true
    );
    assert!(decode_value(&v).is_ok());
    v["profiles"][0]["data"]["username"] = json!("alice");
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
    let mut v = value(&d);
    v["profiles"][0]["data"]["teams"] = json!(["admin"]);
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
    let mut v = value(&d);
    v["providers"][0]["config"]["kind"]["broker"]["allow_anonymous"] = json!(false);
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
    let mut v = value(&d);
    v["profiles"][0]["data"]["credentials"]["local"]["broker_key"] = json!("static-key");
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
}

#[test]
fn lifecycle_fence_first_activation_and_unrelated_edits_preserve_own_bindings() {
    let mut d = fixture();
    d.active_profile = None;
    let original = d.profile("local-user").unwrap();
    let (revision, token, provider, created, updated) = (
        original.revision(),
        original.token_revision(),
        original.provider_revision(),
        original.created_at(),
        original.updated_at(),
    );
    d.activate("local-user").unwrap();
    let (_, p) = d.active().unwrap();
    assert_eq!(
        (
            p.revision(),
            p.token_revision(),
            p.provider_revision(),
            p.created_at(),
            p.updated_at()
        ),
        (revision + 1, token, provider, created, updated)
    );
    replace(&mut d, broker_data("broker-user"), 50);
    d.update_provider("company", broker(), 60).unwrap();
    let (_, p) = d.active().unwrap();
    assert_eq!(
        (p.revision(), p.token_revision(), p.provider_revision()),
        (revision + 1, token, provider)
    );
    d.replace_profile_data(local_data("local-user", "workstation"), 60)
        .unwrap();
    assert_eq!(d.profile("local-user").unwrap().revision(), revision + 2);
}

#[test]
fn lifecycle_fence_codec_rejects_future_own_revisions_and_accepts_exact_upper_bound() {
    let d = fixture();
    let original = value(&d);
    for field in ["revision", "token_revision", "provider_revision"] {
        let mut v = original.clone();
        v["profiles"][0][field] = json!(d.revision() + 1);
        assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
        v["profiles"][0][field] = json!(d.revision());
        let loaded = decode_value(&v).unwrap();
        loaded.encode().unwrap();
    }
    let mut v = original;
    v["providers"][0]["revision"] = json!(d.revision() + 1);
    assert_eq!(error(decode_value(&v)), ProfileError::InvalidDocument);
    v["providers"][0]["revision"] = json!(d.revision());
    decode_value(&v).unwrap().encode().unwrap();
    for field in 0..4 {
        let mut invalid = fixture();
        match field {
            0 => invalid.providers[0].revision = invalid.revision() + 1,
            1 => invalid.profiles[0].revision = invalid.revision() + 1,
            2 => invalid.profiles[0].token_revision = invalid.revision() + 1,
            _ => invalid.profiles[0].provider_revision = invalid.revision() + 1,
        }
        assert_eq!(error(invalid.encode()), ProfileError::InvalidDocument);
    }
}

#[test]
fn lifecycle_fence_valid_maximum_document_rejects_all_mutations_before_effects() {
    let mut v = value(&fixture());
    v["document_revision"] = json!(u64::MAX);
    for provider in v["providers"].as_array_mut().unwrap() {
        provider["revision"] = json!(u64::MAX);
    }
    for profile in v["profiles"].as_array_mut().unwrap() {
        for field in ["revision", "token_revision", "provider_revision"] {
            profile[field] = json!(u64::MAX);
        }
    }
    let mut d = decode_value(&v).unwrap();
    let before = d.encode().unwrap();
    assert_eq!(error(d.activate("local-user")), ProfileError::Limit);
    assert_eq!(error(d.logout(None)), ProfileError::Limit);
    assert_eq!(
        error(d.add_provider("new".into(), local(), 60)),
        ProfileError::Limit
    );
    assert_eq!(
        error(d.update_provider("company", broker(), 60)),
        ProfileError::Limit
    );
    assert_eq!(
        error(d.replace_profile_data(broker_data("broker-user"), 60,)),
        ProfileError::Limit
    );
    assert_eq!(
        error(d.rotate_tokens("broker-user", update(), 60)),
        ProfileError::Limit
    );
    assert_eq!(&*before, &*d.encode().unwrap());
}

#[test]
fn lifecycle_fence_activation_digit_growth_is_counted_before_mutation() {
    let mut v = value(&fixture());
    v["document_revision"] = json!(9);
    v["profiles"][1]["revision"] = json!(9);
    let mut future = decode_value(&v).unwrap();
    let original = future.encode().unwrap();
    future.activate("local-user").unwrap();
    let exact = future.encode().unwrap().len();
    assert!(exact > original.len());
    let token = future.profile("local-user").unwrap().token_revision();
    for cap in [exact - 1, exact] {
        let mut policy = limits();
        policy.bytes = cap;
        let mut d = AuthDocument::decode(&original, policy).unwrap();
        let result = d.activate("local-user");
        if cap == exact {
            result.unwrap();
            assert_eq!(d.profile("local-user").unwrap().revision(), 10);
            assert_eq!(d.profile("local-user").unwrap().token_revision(), token);
            assert_eq!(d.encode().unwrap().len(), exact);
        } else {
            assert_eq!(error(result), ProfileError::Limit);
            assert_eq!(&*d.encode().unwrap(), &*original);
        }
    }
}

#[test]
fn lifecycle_fence_first_selector_nodes_are_admitted_before_own_revision_changes() {
    let mut v = value(&fixture());
    v.as_object_mut().unwrap().remove("active_profile");
    let mut policy = limits();
    policy.nodes = nodes(&v);
    let bytes = serde_json::to_vec(&v).unwrap();
    let mut d = AuthDocument::decode(&bytes, policy).unwrap();
    let before = d.encode().unwrap();
    assert_eq!(error(d.activate("local-user")), ProfileError::Limit);
    assert_eq!(&*d.encode().unwrap(), &*before);
    assert_eq!(d.active_name(), None);
}

#[test]
fn direct_openai_dimensions_roundtrip_and_invalid_options_reject() {
    let mut config = local();
    config.embedding = AiService::Direct {
        protocol: DirectProtocol::OpenAi,
        endpoint: "https://ai.example/v1/embeddings".into(),
        model: "text-embedding-3-small".into(),
        model_revision: "fixture-deployment-2026-10".into(),
        recipe: "fixture-vector-v1".into(),
        dimensions: 512,
        request_dimensions: Some(512),
        batch_endpoint: None,
    };
    let mut document = AuthDocument::new(limits()).unwrap();
    document
        .add_provider("ai".into(), config.clone(), 1)
        .unwrap();
    let encoded = value(&document);
    assert_eq!(
        encoded["providers"][0]["config"]["embedding"]["model_revision"],
        "fixture-deployment-2026-10"
    );
    assert_eq!(
        encoded["providers"][0]["config"]["embedding"]["recipe"],
        "fixture-vector-v1"
    );
    for field in ["model_revision", "recipe"] {
        let mut missing = encoded.clone();
        missing["providers"][0]["config"]["embedding"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(decode_value(&missing).is_err());
        for invalid in [
            Value::Null,
            json!(""),
            json!(" revision "),
            json!("revision\n"),
            json!("x".repeat(limits().scalar_bytes + 1)),
        ] {
            let mut rejected = encoded.clone();
            rejected["providers"][0]["config"]["embedding"][field] = invalid;
            assert!(decode_value(&rejected).is_err());
        }
    }
    assert_eq!(
        encoded["providers"][0]["config"]["embedding"]["request_dimensions"],
        512
    );
    assert_eq!(
        decode_value(&encoded)
            .unwrap()
            .provider("ai")
            .unwrap()
            .config(),
        &config
    );
    for (field, invalid) in [
        ("request_dimensions", json!(0)),
        ("request_dimensions", json!(1536)),
        ("request_dimensions", json!(513)),
        ("request_dimensions", json!(-1)),
        ("request_dimensions", json!(4294967296u64)),
        ("protocol", json!("openai-compatible")),
        ("protocol", json!("openai-embeddings-v1")),
        ("model", json!("unsupported")),
        ("batch_endpoint", json!("https://ai.example/batch")),
    ] {
        let mut rejected = encoded.clone();
        rejected["providers"][0]["config"]["embedding"][field] = invalid;
        assert!(decode_value(&rejected).is_err());
    }
    let mut absent = encoded;
    absent["providers"][0]["config"]["embedding"]
        .as_object_mut()
        .unwrap()
        .remove("request_dimensions");
    absent["providers"][0]["config"]["embedding"]["protocol"] = json!("openai-compatible");
    let decoded = decode_value(&absent).unwrap();
    assert!(matches!(
        decoded.provider("ai").unwrap().config().embedding,
        AiService::Direct {
            request_dimensions: None,
            ..
        }
    ));
    assert!(
        value(&decoded)["providers"][0]["config"]["embedding"]
            .get("request_dimensions")
            .is_none()
    );
}

#[test]
fn direct_google_families_capture_two_literal_routes_and_reject_missing_or_derived_data() {
    for protocol in [DirectProtocol::GoogleGemini1, DirectProtocol::GoogleGemini2] {
        let mut config = local();
        config.embedding = AiService::Direct {
            protocol,
            endpoint: "https://ai.example/v1/models/retrieval:embedContent".into(),
            batch_endpoint: Some(
                "https://ai.example/v1/models/retrieval:batchEmbedContents".into(),
            ),
            model: "models/retrieval".into(),
            model_revision: "fixture-deployment-2026-10".into(),
            recipe: "fixture-vector-v1".into(),
            dimensions: 768,
            request_dimensions: None,
        };
        let mut document = AuthDocument::new(limits()).unwrap();
        document
            .add_provider("ai".into(), config.clone(), 1)
            .unwrap();
        let encoded = value(&document);
        assert_eq!(
            decode_value(&encoded)
                .unwrap()
                .provider("ai")
                .unwrap()
                .config(),
            &config
        );
        for field in ["batch_endpoint", "model", "endpoint", "protocol"] {
            let mut rejected = encoded.clone();
            rejected["providers"][0]["config"]["embedding"]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(decode_value(&rejected).is_err());
        }
        for (field, invalid) in [
            ("model", json!("retrieval")),
            ("model", json!("models/not/allowed")),
            ("model", json!("models/é")),
            ("model", json!("models/")),
            (
                "batch_endpoint",
                json!("https://foreign.example/v1/models/retrieval:batchEmbedContents"),
            ),
            (
                "batch_endpoint",
                json!("https://ai.example/v1/models/foreign:batchEmbedContents"),
            ),
            (
                "batch_endpoint",
                json!("https://ai.example/v1/models/retrieval:embedContent"),
            ),
            (
                "endpoint",
                json!("https://ai.example/v1/models/retrieval:embedContent?key=hidden"),
            ),
            ("protocol", json!("google")),
            ("request_dimensions", json!(768)),
            ("dimensions", json!(0)),
        ] {
            let mut rejected = encoded.clone();
            rejected["providers"][0]["config"]["embedding"][field] = invalid;
            assert!(decode_value(&rejected).is_err());
        }
    }
}

#[test]
fn device_codec_roundtrip_presence_and_closed_token_shape() {
    let mut document = AuthDocument::new(limits()).unwrap();
    let mut config = broker();
    let ProviderKind::Broker(service) = &mut config.kind else {
        unreachable!()
    };
    service.mcp_resource = None;
    document
        .add_provider("device-provider".into(), config, 1)
        .unwrap();
    document
        .replace_broker_device_profile(
            BrokerDeviceProfileData {
                name: "device".into(),
                provider: "device-provider".into(),
                issuer: "https://broker.example".into(),
                subject: "signed-subject".into(),
                tokens: BrokerDeviceTokens {
                    access_token: secret("access-only-canary"),
                    expires_at: 100,
                },
                s3_disabled: false,
                metadata: BrokerDeviceMetadata::default(),
            },
            2,
        )
        .unwrap();
    let bytes = document.encode().unwrap();
    let decoded = AuthDocument::decode(&bytes, limits()).unwrap();
    assert_eq!(&*bytes, &*decoded.encode().unwrap());
    assert!(decoded.profile("device").unwrap().data().is_none());
    let original: Value = serde_json::from_slice(&bytes).unwrap();
    let data = &original["profiles"][0]["data"];
    assert!(data.get("username").is_none());
    assert!(data.get("teams").is_none());
    assert!(data["credentials"]["tokens"].get("id_token").is_none());
    for variant in 0..9 {
        let mut value = original.clone();
        let data = &mut value["profiles"][0]["data"];
        match variant {
            0 => data["username"] = Value::Null,
            1 => data["teams"] = Value::Null,
            2 => data["credentials"]["tokens"]["id_token"] = "forbidden".into(),
            3 => data["credentials"]["tokens"]["refresh_token"] = "forbidden".into(),
            4 => data["credentials"]["tokens"]["token_type"] = "bearer".into(),
            5 => data["credentials"]["kind"] = "broker".into(),
            6 => data["credentials"]["extra"] = true.into(),
            7 => data["organization"] = "".into(),
            8 => data["teams"] = json!([""]),
            _ => unreachable!(),
        }
        assert!(
            AuthDocument::decode(value.to_string().as_bytes(), limits()).is_err(),
            "variant {variant}"
        );
    }
    let mut value = original;
    value["profiles"][0]["data"]["teams"] = json!([]);
    let decoded = AuthDocument::decode(value.to_string().as_bytes(), limits()).unwrap();
    assert_eq!(
        decoded
            .profile("device")
            .unwrap()
            .broker_device_data()
            .unwrap()
            .metadata
            .teams
            .as_ref()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn writer_errors_stop_at_the_byte_limit() {
    codec::writer_failure_case();
}
