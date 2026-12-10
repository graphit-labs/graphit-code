//! Resources a system connects to: database servers, caches, search engines, object stores and
//! message brokers, read from connection URLs in code and configuration, from configuration keys
//! naming a broker or search host, and from the images of Compose services.

use super::{FileExtract, line_of};
use crate::identity;
use crate::model::{Confidence, Item, Kind, Role};
use regex::Regex;
use std::sync::LazyLock;

static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:jdbc:)?(?:postgres(?:ql)?|mysql|mariadb|sqlserver|mssql|mongodb(?:\+srv)?|rediss?|valkey|memcached|amqps?|kafka|nats|clickhouse|neo4j|bolt|cassandra|couchdb|s3|gs)://[^\s"'`<>()\]\[,;]*(?:;[^\s"'`<>()]*)?"#,
    )
    .expect("valid resource URL rule")
});
static ORACLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)jdbc:oracle:thin:@(?://)?([A-Za-z0-9.\-_]+)(?::\d+)?[/:]([A-Za-z0-9_]+)")
        .expect("valid Oracle rule")
});
static ARN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\barn:aws:s3:::([a-z0-9][a-z0-9.\-]{1,61}[a-z0-9])").expect("valid ARN rule")
});
/// `key = value`, `key: value` or `"key": "value"` on one line.
static SETTING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*(?:export\s+|-\s+)?["']?([A-Za-z_][A-Za-z0-9_.\-]*)["']?\s*[:=]\s*["']?([^"'\s#,]+)"#)
        .expect("valid setting rule")
});

/// Whether a file name is configuration worth reading for resource settings.
pub(super) fn is_config(name: &str) -> bool {
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || name == "dockerfile"
        || name.ends_with(".dockerfile")
        || [
            ".properties",
            ".toml",
            ".ini",
            ".conf",
            ".cfg",
            ".yaml",
            ".yml",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || (name.ends_with(".json")
            && ["config", "settings", "appsettings", "env"]
                .iter()
                .any(|word| name.contains(word)))
}

fn compose(name: &str) -> bool {
    (name.starts_with("docker-compose") || name.starts_with("compose"))
        && (name.ends_with(".yml") || name.ends_with(".yaml"))
}

fn uses(
    out: &mut FileExtract,
    path: &str,
    identity: String,
    line: u32,
    confidence: Confidence,
    source: &str,
) {
    match out
        .items
        .iter_mut()
        .find(|i| i.kind == Kind::Resource && i.identity == identity && i.role == Role::Uses)
    {
        Some(item) => {
            if item.evidence.len() < crate::model::MAX_EVIDENCE {
                *item = item.clone().at(path, line, line);
            }
            item.confidence = item.confidence.min(confidence);
        }
        None => {
            let engine = identity::resource_parts(&identity)
                .map_or("", |(e, _, _)| e)
                .to_owned();
            out.items.push(
                Item::new(Kind::Resource, identity, Role::Uses)
                    .attribute("engine", engine)
                    .attribute("source", source)
                    .confidence(confidence)
                    .at(path, line, line),
            );
        }
    }
}

/// Tests, fixtures and examples name throwaway servers, not ones the system depends on.
fn is_sample(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(|segment| {
        matches!(
            segment,
            "test"
                | "tests"
                | "__tests__"
                | "spec"
                | "fixtures"
                | "fixture"
                | "testdata"
                | "examples"
                | "example"
                | "mocks"
                | "e2e"
        )
    }) || name.contains("_test.")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.starts_with("test_")
}

/// Reads one file; `config` is true for configuration files, where settings keys count too.
pub(super) fn extract(path: &str, name: &str, text: &str, config: bool, out: &mut FileExtract) {
    if is_sample(path) {
        return;
    }
    for found in URL.find_iter(text) {
        if let Some(identity) = identity::resource_url(found.as_str()) {
            let confidence = if identity.contains("://local") {
                Confidence::Medium
            } else {
                Confidence::High
            };
            uses(
                out,
                path,
                identity,
                line_of(text, found.start()),
                confidence,
                "url",
            );
        }
    }
    for found in ORACLE.captures_iter(text) {
        if let Some(identity) = identity::resource(
            "oracle",
            found.get(1).map(|m| m.as_str()),
            found.get(2).map(|m| m.as_str()),
        ) {
            let line = line_of(text, found.get(0).map_or(0, |m| m.start()));
            uses(out, path, identity, line, Confidence::High, "url");
        }
    }
    for found in ARN.captures_iter(text) {
        if let Some(identity) = identity::resource("s3", found.get(1).map(|m| m.as_str()), None) {
            let line = line_of(text, found.get(0).map_or(0, |m| m.start()));
            uses(out, path, identity, line, Confidence::High, "arn");
        }
    }
    if config {
        settings(path, text, out);
    }
    if compose(name) {
        compose_services(path, text, out);
    }
}

/// The engine a settings key names when its value is a bare host or an HTTP URL: Kafka
/// bootstrap servers, search engines and Redis hosts.
fn key_engine(key: &str) -> Option<&'static str> {
    let key = key.to_ascii_lowercase().replace(['-', '.'], "_");
    let has = |word: &str| key.contains(word);
    let address = ["url", "uri", "host", "endpoint", "addr", "server", "node"]
        .iter()
        .any(|word| has(word));
    if has("bootstrap_servers") || has("kafka_brokers") || has("kafka_bootstrap") {
        return Some("kafka");
    }
    if !address {
        return None;
    }
    [
        ("kafka", "kafka"),
        ("opensearch", "opensearch"),
        ("elasticsearch", "elasticsearch"),
        ("elastic_", "elasticsearch"),
        ("clickhouse", "clickhouse"),
        ("influx", "influxdb"),
        ("redis", "redis"),
        ("memcache", "memcached"),
        ("nats", "nats"),
        ("rabbit", "rabbitmq"),
        ("amqp", "rabbitmq"),
        ("postgres", "postgres"),
        ("pghost", "postgres"),
        ("pg_host", "postgres"),
        ("mysql", "mysql"),
        ("mariadb", "mariadb"),
        ("mongo", "mongodb"),
        ("cassandra", "cassandra"),
        ("neo4j", "neo4j"),
    ]
    .into_iter()
    .find_map(|(word, engine)| has(word).then_some(engine))
}

fn settings(path: &str, text: &str, out: &mut FileExtract) {
    for found in SETTING.captures_iter(text) {
        let (Some(key), Some(value)) = (found.get(1), found.get(2)) else {
            continue;
        };
        let Some(engine) = key_engine(key.as_str()) else {
            continue;
        };
        let value = value.as_str();
        if value.contains("://") && identity::resource_url(value).is_some() {
            continue; // Already read as a URL.
        }
        let (host, _) = identity::split_url(value);
        let host = host.unwrap_or_else(|| {
            value
                .split(',')
                .next()
                .unwrap_or("")
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        });
        if host.is_empty()
            || host.chars().all(|c| c.is_ascii_digit() || c == '.') && !host.contains('.')
        {
            continue;
        }
        if let Some(identity) = identity::resource(engine, Some(&host), None) {
            uses(
                out,
                path,
                identity,
                line_of(text, key.start()),
                Confidence::Medium,
                "setting",
            );
        }
    }
}

/// The engine of a Compose service image (`postgres:16`, `bitnami/kafka`, `docker.elastic.co/...`).
fn image_engine(image: &str) -> Option<&'static str> {
    let image = image.to_ascii_lowercase();
    let name = image.split(['@']).next().unwrap_or(&image);
    let name = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .split(':')
        .next()
        .unwrap_or(name);
    Some(match name {
        "postgres" | "postgis" | "timescaledb" | "cockroach" => "postgres",
        "mysql" | "mysql-server" | "percona-server" => "mysql",
        "mariadb" => "mariadb",
        "mongo" | "mongodb" | "mongodb-community-server" => "mongodb",
        "redis" | "redis-stack" | "redis-stack-server" | "valkey" | "keydb" => "redis",
        "memcached" => "memcached",
        "rabbitmq" => "rabbitmq",
        "kafka" | "cp-kafka" | "cp-server" | "redpanda" => "kafka",
        "nats" => "nats",
        "elasticsearch" => "elasticsearch",
        "opensearch" => "opensearch",
        "clickhouse-server" | "clickhouse" => "clickhouse",
        "cassandra" | "scylla" => "cassandra",
        "neo4j" => "neo4j",
        "influxdb" => "influxdb",
        "couchdb" => "couchdb",
        "minio" => "s3",
        "mssql-server" | "azure-sql-edge" => "sqlserver",
        _ => return None,
    })
}

fn compose_services(path: &str, text: &str, out: &mut FileExtract) {
    let Ok(document) = serde_saphyr::from_str::<serde_json::Value>(text) else {
        return;
    };
    let Some(services) = document.get("services").and_then(|s| s.as_object()) else {
        return;
    };
    for (service, definition) in services {
        let Some(engine) = definition
            .get("image")
            .and_then(|i| i.as_str())
            .and_then(image_engine)
        else {
            continue;
        };
        if let Some(identity) = identity::resource(engine, Some(service), None) {
            let line = super::line_containing(text, &format!("{service}:"));
            uses(out, path, identity, line, Confidence::Low, "compose");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identities(path: &str, text: &str) -> Vec<String> {
        let out = super::super::extract(path, text);
        let mut found: Vec<String> = out
            .items
            .iter()
            .filter(|i| i.kind == Kind::Resource)
            .map(|i| i.identity.clone())
            .collect();
        found.sort();
        found
    }

    #[test]
    fn urls_in_code_and_configuration() {
        assert_eq!(
            identities(
                "src/db.rs",
                r#"let url = "postgres://app:secret@orders-db.internal:5432/orders?sslmode=require";
                   let cache = redis::Client::open("redis://localhost:6379/0");"#
            ),
            ["postgres://orders-db.internal/orders", "redis://local"]
        );
        assert_eq!(
            identities(
                "src/main/resources/application.properties",
                "spring.datasource.url=jdbc:postgresql://billing-db:5432/billing\n\
                 spring.kafka.bootstrap-servers=kafka-1.prod:9092,kafka-2.prod:9092\n\
                 spring.elasticsearch.uris=http://search.prod:9200\n\
                 spring.data.redis.host=sessions-cache\n"
            ),
            [
                "elasticsearch://search.prod",
                "kafka://kafka-1.prod",
                "postgres://billing-db/billing",
                "redis://sessions-cache",
            ]
        );
        assert_eq!(
            identities(
                ".env.example",
                "DATABASE_URL=mysql://root@${DB_HOST}/shop\nS3_BUCKET_ARN=arn:aws:s3:::shop-media\n"
            ),
            ["mysql://local/shop", "s3://shop-media"]
        );
        assert_eq!(
            identities(
                "config/db.yml",
                "url: jdbc:oracle:thin:@//erp-db:1521/ERP\n"
            ),
            ["oracle://erp-db/erp"]
        );
    }

    #[test]
    fn generic_hosts_are_local_and_compose_services_count() {
        assert_eq!(
            identities(
                "docker-compose.yml",
                "services:\n  db:\n    image: postgres:16\n  orders-cache:\n    image: bitnami/redis:7\n  api:\n    image: node:22\n    environment:\n      DATABASE_URL: postgres://db:5432/app\n"
            ),
            [
                "postgres://local",
                "postgres://local/app",
                "redis://orders-cache"
            ]
        );
        // Plain code is not read for settings keys, nor are tests.
        assert!(identities("src/app.py", "REDIS_HOST = 'sessions'\n").is_empty());
        assert!(identities("tests/db.rs", "\"postgres://orders-db/orders\"").is_empty());
    }
}
